//! Refresh the visible workspace against the store's authoritative worktree list.
use super::*;
pub(super) use crate::view::worktree_actions::WorkspaceAction;
use gitcomet_core::services::CancellationToken;
use gitcomet_state::model::LoadKind;
use std::time::Duration;

pub(super) struct Scan {
    repo_id: RepoId,
    lifetime: u64,
    list_revision: u64,
    read_sequence: u64,
    cancellation: CancellationToken,
    _task: gpui::Task<()>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

impl SidebarPaneView {
    #[cfg(test)]
    pub(in crate::view) fn worktree_workspace_counts_for_test(
        &self,
        path: &std::path::Path,
    ) -> Option<(usize, usize, usize)> {
        let status = self.worktree_workspace_status.get(path)?;
        let divergence = status.divergence?;
        Some((status.dirty?, divergence.behind, divergence.ahead))
    }

    pub(in crate::view) fn workspace_visible(&self, cx: &App) -> bool {
        let visible = match self.worktree_workspace_mount {
            WorktreeWorkspaceMount::Hidden => false,
            WorktreeWorkspaceMount::Main => true,
            WorktreeWorkspaceMount::Sidebar => {
                self.state.sidebar_mode == SidebarMode::Worktrees
                    && !self.file_history_shown(cx)
                    && self
                        .extension_tabs
                        .as_ref()
                        .and_then(SidebarExtensionTabs::showing)
                        .is_none()
            }
        };
        visible
            && self
                .active_repo()
                .is_some_and(|repo| matches!(repo.open, Loadable::Ready(())))
    }

    pub(in crate::view) fn set_worktree_workspace_mount(
        &mut self,
        mount: WorktreeWorkspaceMount,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.worktree_workspace_mount != mount {
            self.worktree_workspace_mount = mount;
            self.sync_worktree_workspace(cx);
            cx.notify();
        }
    }

    pub(in crate::view) fn set_parked_finish_plan(
        &mut self,
        sources: Option<usize>,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.parked_finish_plan != sources {
            self.parked_finish_plan = sources;
            cx.notify();
        }
    }

    pub(super) fn refresh_worktree_workspace(&mut self, cx: &mut gpui::Context<Self>) {
        if self.workspace_visible(cx)
            && let Some(repo) = self.active_repo()
            && !repo.loads_in_flight.is_in_flight(LoadKind::Worktrees)
        {
            // Even an unchanged list advances the read sequence, so a new scan
            // also picks up dirty files in a checkout whose HEAD hasn't moved.
            self.store.dispatch(Msg::LoadWorktrees { repo_id: repo.id });
        }
    }

    pub(super) fn sync_worktree_workspace(&mut self, cx: &mut gpui::Context<Self>) {
        if self.worktree_workspace_mount != WorktreeWorkspaceMount::Main
            || !self.workspace_visible(cx)
        {
            self.save_overview(cx);
        }
        if self.worktree_overview.is_some() {
            return;
        }
        if !self.workspace_visible(cx) {
            self.worktree_sync = None;
            self.worktree_workspace_scan = None;
            self.worktree_workspace_tick = None;
            self.worktree_workspace_loading = false;
            self.worktree_workspace_status.clear();
            return;
        }
        self.reconcile_worktree_sync(cx);

        if self.worktree_workspace_tick.is_none()
            && crate::ui_runtime::current().uses_live_store_poller()
        {
            self.worktree_workspace_tick = Some(cx.spawn(async move |pane, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    if pane
                        .update(cx, |pane, cx| {
                            if !pane.worktree_workspace_loading {
                                pane.refresh_worktree_workspace(cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }

        let Some(repo) = self.active_repo() else {
            return;
        };
        let repo_id = repo.id;
        let lifetime = repo.lifetime();
        let revision = repo.worktrees_rev;
        let read_sequence = repo.worktrees_read_sequence();
        let Loadable::Ready(worktrees) = &repo.worktrees else {
            self.worktree_workspace_scan = None;
            self.worktree_workspace_status.clear();
            self.worktree_workspace_loading = false;
            return;
        };
        let previous = self.worktree_workspace_scan.as_ref();
        let same_checkout =
            previous.is_some_and(|scan| scan.repo_id == repo_id && scan.lifetime == lifetime);
        if same_checkout
            && previous.is_some_and(|scan| {
                scan.list_revision == revision
                    && (scan.read_sequence == read_sequence || self.worktree_workspace_loading)
            })
        {
            return;
        }
        let worktrees = Arc::clone(worktrees);
        let current = repo.spec.workdir.clone();
        let common_dir = repo.common_dir.clone();
        if self.workspace_owner != common_dir {
            self.workspace_owner.clone_from(&common_dir);
            self.workspace_filter = 0;
            self.workspace_scroll.set_offset(gpui::Point::default());
            self.workspace_search
                .update(cx, |input, cx| input.set_text("", cx));
        }
        if !same_checkout || previous.is_some_and(|scan| scan.list_revision != revision) {
            self.worktree_workspace_status.clear();
        }
        let cancellation = CancellationToken::new();
        let operation = cancellation.clone();
        let read = cx.background_spawn(async move {
            worktree_workspace_status::read(common_dir.as_deref(), &worktrees, &current, &operation)
        });
        let guard = cancellation.clone();
        let task = cx.spawn(async move |pane, cx| {
            let status = read.await;
            let _ = pane.update(cx, |pane, cx| {
                if !guard.is_cancelled() {
                    pane.worktree_workspace_status = status;
                    pane.worktree_workspace_loading = false;
                    cx.notify();
                }
            });
        });
        self.worktree_workspace_loading = true;
        self.worktree_workspace_scan = Some(Scan {
            repo_id,
            lifetime,
            list_revision: revision,
            read_sequence,
            cancellation,
            _task: task,
        });
        cx.notify();
    }

    pub(super) fn request_workspace_action(
        &mut self,
        repo_id: RepoId,
        path: PathBuf,
        action: WorkspaceAction,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let root = self.root_view.clone();
        cx.defer(move |app| {
            let _ = root.update(app, |root, cx| {
                root.open_worktree_with_action(repo_id, path, Some(action), cx);
            });
        });
    }

    pub(super) fn switch_worktree_workspace(
        &mut self,
        repo_id: RepoId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        crate::app::open_worktree_from_view(cx, window.window_handle().window_id(), repo_id, path);
    }
}
