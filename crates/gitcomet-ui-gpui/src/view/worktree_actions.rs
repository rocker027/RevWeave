//! Continue a row action after the registered checkout becomes active. No
//! action below writes to Git. Sync always opens the normal confirmation UI.
use super::*;
use std::path::{Path, PathBuf};

/// Preserve the distinguishing suffix in compact worktree controls. Always keep
/// the original name for tooltips, filtering, and the actual Git operation.
pub(super) fn compact_name(name: &str) -> String {
    const KEEP: usize = 10;
    let count = name.chars().count();
    if count <= KEEP * 2 + 1 {
        return name.to_owned();
    }
    let start: String = name.chars().take(KEEP).collect();
    let end: String = name.chars().skip(count - KEEP).collect();
    format!("{start}…{end}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceAction {
    Changes,
    Conflicts,
    Compare,
    Sync,
}

pub(super) struct PendingAction {
    source: RepoId,
    path: PathBuf,
    common: Arc<Path>,
    action: WorkspaceAction,
    previous_error: Option<gitcomet_core::filesystem::OperationId>,
}

impl GitCometView {
    pub(super) fn can_open_workspace_action(&self, cx: &App) -> bool {
        !self.window_gated
            && self.main_slot() == repository_views::MainSlot::Worktrees
            && !self.finish_workspace_is_open(cx)
            && self.sidebar_pane.read(cx).workspace_visible(cx)
    }

    pub(super) fn queue_worktree_action(
        &mut self,
        source: RepoId,
        path: PathBuf,
        common: Arc<Path>,
        action: WorkspaceAction,
        cx: &mut gpui::Context<Self>,
    ) {
        self.worktree_action = Some(Arc::new(PendingAction {
            source,
            previous_error: self
                .state
                .repository_open_failures
                .get(&path)
                .map(|(id, _)| *id),
            path,
            common,
            action,
        }));
        cx.notify();
    }

    pub(super) fn observe_worktree_action(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(pending) = &self.worktree_action else {
            return;
        };
        let Some(repo) = self.active_repo() else {
            self.worktree_action = None;
            return;
        };
        if self
            .state
            .repository_open_failures
            .get(&pending.path)
            .is_some_and(|(id, _)| Some(*id) != pending.previous_error)
            || matches!(repo.open, Loadable::Error(_))
        {
            self.worktree_action = None;
            return;
        }
        if repo.spec.workdir != pending.path {
            if repo.id != pending.source {
                self.worktree_action = None;
            }
            return;
        }
        if !matches!(repo.open, Loadable::Ready(())) {
            return;
        }
        if repo.common_dir.as_ref() != Some(&pending.common) {
            self.worktree_action = None;
            return;
        }
        if match pending.action {
            WorkspaceAction::Sync | WorkspaceAction::Compare => {
                matches!(repo.worktrees, Loadable::NotLoaded | Loadable::Loading)
            }
            WorkspaceAction::Conflicts => matches!(
                repo.worktree_status,
                Loadable::NotLoaded | Loadable::Loading
            ),
            WorkspaceAction::Changes => false,
        } {
            return;
        }
        if !self.can_open_workspace_action(cx) {
            self.worktree_action = None;
            return;
        }
        let target = (repo.id, repo.lifetime(), repo.navigation.canvas_requests);
        let pending = Arc::clone(pending);
        let root = cx.weak_entity();
        let handle = self.window_handle;
        // Let the panes consume the same store snapshot before opening a preview.
        cx.defer(move |app| {
            let _ = handle.update(app, |_, window, app| {
                let _ = root.update(app, |root, cx| {
                    if !root
                        .worktree_action
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(p, &pending))
                    {
                        return;
                    }
                    root.worktree_action = None;
                    if root.can_open_workspace_action(cx)
                        && root.active_repo().is_some_and(|repo| {
                            (repo.id, repo.lifetime(), repo.navigation.canvas_requests) == target
                                && repo.spec.workdir == pending.path
                                && repo.common_dir.as_ref() == Some(&pending.common)
                        })
                    {
                        root.present_worktree_action(pending.action, window, cx);
                    }
                });
            });
        });
    }

    fn present_worktree_action(
        &mut self,
        action: WorkspaceAction,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self.active_repo() else {
            return;
        };
        let repo_id = repo.id;
        let trees = repo.worktrees.ready();
        let linked = trees.and_then(|rows| {
            rows.iter()
                .skip(1)
                .find(|row| row.path == repo.spec.workdir)
        });
        match action {
            WorkspaceAction::Changes | WorkspaceAction::Conflicts => {
                let conflict = repo
                    .worktree_status_entries()
                    .unwrap_or_default()
                    .iter()
                    .find(|file| file.kind == FileStatusKind::Conflicted)
                    .map(|file| file.path.clone());
                self.leave_worktree_page(window, cx);
                self.review_local_changes(repo_id, window, cx);
                if action == WorkspaceAction::Conflicts
                    && let Some(path) = conflict
                {
                    self.store
                        .dispatch(Msg::SelectConflictDiff { repo_id, path });
                }
                return;
            }
            WorkspaceAction::Sync => {
                if !repo.git_operation_in_flight()
                    && linked.is_some_and(|row| !row.bare && !row.detached && row.branch.is_some())
                {
                    self.sidebar_pane
                        .update(cx, |pane, cx| pane.preview_primary_sync(window, cx));
                    return;
                }
            }
            WorkspaceAction::Compare => {
                if let Some(primary) = trees.and_then(|rows| rows.first())
                    && let Some(linked) = linked
                    && let (Some(from), Some(to)) = (&primary.head, &linked.head)
                {
                    let comparison = Msg::CompareWithOptions {
                        repo_id,
                        from: from.clone(),
                        to: Some(to.clone()),
                        options: gitcomet_core::services::ComparisonOptions::direct(),
                        from_label: primary
                            .branch
                            .clone()
                            .unwrap_or_else(|| primary.path.display().to_string()),
                        to_label: linked
                            .branch
                            .clone()
                            .unwrap_or_else(|| linked.path.display().to_string()),
                    };
                    self.leave_worktree_page(window, cx);
                    self.review_local_changes(repo_id, window, cx);
                    self.store.dispatch(comparison);
                    return;
                }
            }
        }
        self.push_toast(
            components::ToastKind::Warning,
            crate::localization::text(
                cx,
                "Worktree action unavailable. Refresh and try again.",
                "目前無法執行此操作，請重新整理工作樹後再試。",
            )
            .to_owned(),
            cx,
        );
    }
}
