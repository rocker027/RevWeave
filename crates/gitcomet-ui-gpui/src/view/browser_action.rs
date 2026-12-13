//! One pending, read-only destination per window. The broker acknowledges
//! enqueueing, not Git success. Resolution errors belong to this window only.
use super::*;
use crate::localization::text;
use gitcomet_state::browser_action::BrowserAction;
use std::path::PathBuf;

pub(super) struct Pending {
    path: PathBuf,
    action: Arc<BrowserAction>,
    source: Option<RepoId>,
    expected: Option<(RepoId, u64)>,
    previous_error: Option<gitcomet_core::filesystem::OperationId>,
    resolving: bool,
}

pub(super) struct PendingFilter {
    id: RepoId,
    lifetime: u64,
    navigation: u64,
    from: CommitId,
    to: CommitId,
    filter: incremental_review::Filter,
}

impl DetailsPaneView {
    // A new range replaces its file controller, including when its base
    // finishes resolving. Apply the flag only to the resulting loaded list.
    pub(super) fn apply_browser_filter(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(request) = self.pending_review_filter.take() else {
            return;
        };
        let Some(repo) = self
            .active_repo()
            .filter(|r| r.id == request.id && r.lifetime() == request.lifetime)
        else {
            return;
        };
        if repo.navigation.canvas_requests == request.navigation {
            self.pending_review_filter = Some(request);
            return;
        }
        if repo.navigation.canvas_requests != request.navigation.wrapping_add(1)
            || !repo
                .history_state
                .range_selection
                .as_ref()
                .is_some_and(|range| {
                    range.from == request.from && range.to.as_ref() == Some(&request.to)
                })
        {
            return;
        }
        match repo.history_state.range_files {
            Loadable::Ready(_) => self.set_review_filter(request.id, request.filter, cx),
            Loadable::NotLoaded | Loadable::Loading => self.pending_review_filter = Some(request),
            Loadable::Error(_) => {}
        }
    }
}

enum Destination {
    Commit(CommitId),
    Compare { from: CommitId, to: CommitId },
    Worktrees,
}

impl GitCometView {
    #[cfg(test)]
    pub(crate) fn browser_request_for_test(&self) -> Option<(PathBuf, BrowserAction)> {
        self.browser_action
            .as_ref()
            .map(|p| (p.path.clone(), (*p.action).clone()))
    }

    pub(crate) fn prepare_browser_action(
        &mut self,
        path: &std::path::Path,
        action: Option<BrowserAction>,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.browser_action = None;
        self.details_pane
            .update(cx, |pane, _| pane.pending_review_filter = None);
        let Some(action) = action else { return true };
        if self.window_gated || self.finish_workspace_is_open(cx) || action.validate(path).is_err()
        {
            self.push_toast(
                components::ToastKind::Warning,
                text(
                    cx,
                    "Cannot navigate now. Check the request and close any active Finish page.",
                    "目前無法導覽，請確認要求並先關閉收尾頁面。",
                )
                .into(),
                cx,
            );
            return false;
        }
        let snapshot = self.store.snapshot();
        self.worktree_action = None;
        self.browser_action = Some(Pending {
            path: path.to_owned(),
            action: Arc::new(action),
            source: self.active_repo_id(),
            expected: snapshot
                .repos
                .iter()
                .find(|r| r.spec.workdir == path)
                .map(|r| (r.id, r.lifetime())),
            previous_error: snapshot
                .repository_open_failures
                .get(path)
                .map(|(id, _)| *id),
            resolving: false,
        });
        cx.notify();
        true
    }

    pub(super) fn observe_browser_action(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(request) = &self.browser_action else {
            return;
        };
        if self.window_gated
            || self.finish_workspace_is_open(cx)
            || self
                .state
                .repository_open_failures
                .get(&request.path)
                .is_some_and(|(id, _)| Some(*id) != request.previous_error)
        {
            self.browser_action = None;
            return;
        }
        let Some(repo) = self
            .active_repo()
            .filter(|repo| repo.spec.workdir == request.path)
        else {
            // An already active tab may still be showing during OpenRepo.
            if request.resolving
                || (self.active_repo_id() != request.source
                    && self.pending_repo_open_active.as_deref() != Some(request.path.as_path()))
            {
                self.browser_action = None;
            }
            return;
        };
        let (id, lifetime, navigation) =
            (repo.id, repo.lifetime(), repo.navigation.canvas_requests);
        if request.expected.is_some_and(|key| key != (id, lifetime))
            || matches!(repo.open, Loadable::Error(_))
        {
            self.browser_action = None;
            return;
        }
        if request.resolving || !matches!(repo.open, Loadable::Ready(())) {
            return;
        }
        let action = request.action.clone();
        let path = request.path.clone();
        self.browser_action.as_mut().unwrap().resolving = true;
        let store = self.store.clone();
        let input = action.clone();
        let read = cx.background_spawn(async move {
            let repo = store.repository(id, lifetime)?;
            let resolve = |name: &str| repo.resolve_ref_commit(name).ok().flatten();
            Some(match &*input {
                BrowserAction::Compare { from, to, .. } => Destination::Compare {
                    from: resolve(from)?,
                    to: resolve(to)?,
                },
                BrowserAction::Commit { reference } => Destination::Commit(resolve(reference)?),
                BrowserAction::Worktrees => Destination::Worktrees,
            })
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = read.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this
                    .browser_action
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.action, &action))
                {
                    return;
                }
                this.browser_action = None;
                let current = |r: &RepoState| {
                    r.spec.workdir == path
                        && r.id == id
                        && r.lifetime() == lifetime
                        && r.navigation.canvas_requests == navigation
                        && matches!(r.open, Loadable::Ready(()))
                };
                let snapshot = this.store.snapshot();
                if this.window_gated
                    || this.finish_workspace_is_open(cx)
                    || !this.active_repo().is_some_and(current)
                    || snapshot.active_repo != Some(id)
                    || !snapshot.repos.iter().any(current)
                {
                    return;
                }
                match (result, &*action) {
                    (Some(Destination::Worktrees), _) => this.open_worktree_page(window, cx),
                    (Some(Destination::Commit(commit)), _) => {
                        this.leave_worktree_page(window, cx);
                        this.review_local_changes(id, window, cx);
                        this.reveal_commit_in_history(id, commit, cx);
                    }
                    (
                        Some(Destination::Compare { from, to }),
                        BrowserAction::Compare {
                            from: left,
                            to: right,
                            pending,
                        },
                    ) => {
                        this.leave_worktree_page(window, cx);
                        this.review_local_changes(id, window, cx);
                        this.details_pane.update(cx, |pane, _| {
                            pane.pending_review_filter = Some(PendingFilter {
                                id,
                                lifetime,
                                navigation,
                                from: from.clone(),
                                to: to.clone(),
                                filter: if *pending {
                                    incremental_review::Filter::Pending
                                } else {
                                    incremental_review::Filter::All
                                },
                            });
                        });
                        this.store.dispatch(Msg::CompareWithOptions {
                            repo_id: id,
                            from,
                            to: Some(to),
                            options: gitcomet_core::services::ComparisonOptions::direct(),
                            from_label: left.clone(),
                            to_label: right.clone(),
                        });
                    }
                    _ => this.push_toast(
                        components::ToastKind::Error,
                        text(
                            cx,
                            "Cannot resolve the requested commit in this repository.",
                            "此儲存庫無法解析指定的提交，請確認參照或提交 ID。",
                        )
                        .into(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
