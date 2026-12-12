//! Route a sync conflict back to the checkout and view that requested the sync.
use super::*;
use gitcomet_core::worktree_sync::{WorktreeSyncPreview, WorktreeSyncStrategy};
use gitcomet_state::model::RepoLifetime;

pub(super) struct PendingHandoff {
    repo_id: RepoId,
    lifetime: RepoLifetime,
    canvas_requests: u64,
    preview: Arc<WorktreeSyncPreview>,
}

impl GitCometView {
    pub(in crate::view) fn start_worktree_sync(
        &mut self,
        repo_id: RepoId,
        preview: Arc<WorktreeSyncPreview>,
        strategy: WorktreeSyncStrategy,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self.active_repo() else {
            return;
        };
        if repo.id != repo_id || repo.spec.workdir != preview.worktree {
            return;
        }
        self.worktree_sync_handoff = Some(PendingHandoff {
            repo_id,
            lifetime: repo.lifetime_id(),
            canvas_requests: repo.navigation.canvas_requests,
            preview: Arc::clone(&preview),
        });
        self.store.dispatch(Msg::SyncWorktree {
            repo_id,
            preview,
            strategy,
        });
        cx.notify();
    }

    fn still_showing_sync_source(&self, pending: &PendingHandoff, cx: &App) -> bool {
        !self.documents_active
            && !self.canvas_overlay_shown()
            && self.sidebar_pane.read(cx).workspace_visible(cx)
            && self.active_repo().is_some_and(|repo| {
                repo.id == pending.repo_id
                    && repo.lifetime_id() == pending.lifetime
                    && repo.navigation.canvas_requests == pending.canvas_requests
            })
    }

    pub(super) fn observe_worktree_sync_handoff(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(pending) = &self.worktree_sync_handoff else {
            return;
        };
        if !self.still_showing_sync_source(pending, cx) {
            self.worktree_sync_handoff = None;
            return;
        }
        let conflict = self
            .active_repo()
            .and_then(|repo| repo.worktree_sync_conflict.as_ref());
        let Some(conflict) = conflict.filter(|event| Arc::ptr_eq(&event.preview, &pending.preview))
        else {
            return;
        };
        let path = conflict.path.clone();
        let preview = Arc::clone(&pending.preview);
        let root = cx.weak_entity();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, |_, window, app| {
                let _ = root.update(app, |root, cx| {
                    let Some(pending) = &root.worktree_sync_handoff else {
                        return;
                    };
                    if !Arc::ptr_eq(&preview, &pending.preview)
                        || !root.still_showing_sync_source(pending, cx)
                    {
                        return;
                    }
                    let repo_id = pending.repo_id;
                    root.worktree_sync_handoff = None;
                    root.review_local_changes(repo_id, window, cx);
                    root.store
                        .dispatch(Msg::SelectConflictDiff { repo_id, path });
                });
            });
        });
    }
}
