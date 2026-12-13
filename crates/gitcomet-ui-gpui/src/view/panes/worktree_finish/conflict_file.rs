//! Open the checkout in the background and only present the file while the same
//! finish queue and conflict stop are still on screen.
use super::*;
use gitcomet_core::filesystem::OperationId;
use gitcomet_state::model::{ItemPhase, RunPhase, WorktreeFinishRun};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::view) struct ConflictFile {
    pub(super) run: WorktreeFinishRunId,
    pub(super) item: usize,
    pub(super) stop: u32,
    pub(super) path: PathBuf,
    pub(super) review: Option<crate::view::repair_report::Inspect>,
}

impl gpui::EventEmitter<ConflictFile> for WorktreeFinishView {}

pub(in crate::view) struct PendingFile {
    request: ConflictFile,
    site: PathBuf,
    previous_error: Option<OperationId>,
}

impl ConflictFile {
    fn location<'a>(&self, run: &'a WorktreeFinishRun) -> Option<(&'a std::path::Path, bool)> {
        if run.id != self.run || run.phase != (RunPhase::Paused { current: self.item }) {
            return None;
        }
        if let Some(open) = &self.review {
            let source = run.sources.get(self.item)?;
            let (site, stops) = match &source.phase {
                ItemPhase::PausedConflict { site, stops, .. }
                | ItemPhase::AwaitingReview { site, stops, .. } => (site, stops),
                _ => return None,
            };
            let current = source.agent_review.as_ref()?.report.as_ref()?;
            let file = open.file()?;
            return (run.pending_recheck_id.is_none()
                && *stops == self.stop
                && Arc::ptr_eq(current, &open.report)
                && file.path == self.path)
                .then_some((site.as_path(), file.unmerged));
        }
        let ItemPhase::PausedConflict {
            site,
            stops,
            snapshot,
            ..
        } = &run.sources.get(self.item)?.phase
        else {
            return None;
        };
        let unmerged = snapshot.unmerged.contains(&self.path);
        (*stops == self.stop && (unmerged || snapshot.conflict_marker_paths.contains(&self.path)))
            .then_some((site.as_path(), unmerged))
    }
}

impl GitCometView {
    fn current_finish_file(
        &self,
        file: &ConflictFile,
        cx: &App,
    ) -> Option<(&WorktreeFinishRun, PathBuf, bool)> {
        let finish = self.main_pane.read(cx).worktree_finish.read(cx);
        let (repo_id, WorktreePopoverKind::FinishQueue { run_id }) = finish.route.as_ref()? else {
            return None;
        };
        if self.window_gated || *run_id != file.run || Some(*repo_id) != self.active_repo_id() {
            return None;
        }
        let run = self
            .state
            .worktree_finish_runs
            .iter()
            .find(|run| run.id == *run_id)?;
        if super::queue::selected_source(run, finish.selected_path.as_deref()) != Some(file.item) {
            return None;
        }
        let (site, unmerged) = file.location(run)?;
        if file.review.is_some() {
            // A newer recheck may have reached the worker but not the view.
            let state = self.store.snapshot();
            let latest = state
                .worktree_finish_runs
                .iter()
                .find(|r| r.id == file.run)?;
            if state.active_repo != Some(*repo_id)
                || file.location(latest) != Some((site, unmerged))
            {
                return None;
            }
        }
        Some((run, site.to_owned(), unmerged))
    }

    pub(in crate::view) fn open_finish_file(
        &mut self,
        file: ConflictFile,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some((_, site, _)) = self.current_finish_file(&file, cx) else {
            return;
        };
        if let gitcomet_extension_api::GateDecision::Deny { reason } =
            crate::view::extension_host::entry_decision(
                &site,
                gitcomet_extension_api::EntryOrigin::Chooser,
                cx,
            )
        {
            self.show_repository_entry_denial(reason, cx);
            return;
        }
        self.pending_finish_file = Some(PendingFile {
            request: file,
            previous_error: self
                .state
                .repository_open_failures
                .get(&site)
                .map(|(id, _)| *id),
            site: site.clone(),
        });
        // Reading an already open checkout does not switch tabs. A failed open
        // leaves the queue visible so the user can recheck the operation.
        self.store.dispatch(Msg::OpenDocumentRepository {
            path: site,
            activate: false,
        });
        self.observe_finish_file(cx);
    }

    pub(in crate::view) fn observe_finish_file(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(pending) = &self.pending_finish_file else {
            return;
        };
        let Some((run, site, _)) = self.current_finish_file(&pending.request, cx) else {
            self.pending_finish_file = None;
            return;
        };
        if site != pending.site {
            self.pending_finish_file = None;
            return;
        }
        let target = self.state.repos.iter().find(|r| r.spec.workdir == site);
        let error = self
            .state
            .repository_open_failures
            .get(&site)
            .filter(|(id, _)| Some(*id) != pending.previous_error)
            .map(|(_, error)| error.to_owned());
        // The reducer retries a parked backend even if its previous open failed.
        // Only an error from this attempt, or a tab that cannot retry, is final.
        let tab_error = target.and_then(|repo| match &repo.open {
            Loadable::Error(message) if !repo.is_backend_parked() => Some(message.clone()),
            _ => None,
        });
        let error = error.or(tab_error);
        if error.is_none() && !target.is_some_and(|repo| matches!(repo.open, Loadable::Ready(()))) {
            return;
        }
        let Some(repo) = target.filter(|repo| {
            error.is_none() && repo.common_dir.as_deref() == Some(run.common_dir.as_path())
        }) else {
            self.pending_finish_file = None;
            let message = error.unwrap_or_else(|| {
                crate::localization::text(
                    cx,
                    "Could not open the conflict checkout. Recheck the finish queue.",
                    "無法開啟發生衝突的工作樹。請在收尾佇列重新檢查。",
                )
                .to_owned()
            });
            self.push_toast(components::ToastKind::Warning, message, cx);
            return;
        };
        let target_id = repo.id;
        let lifetime = repo.lifetime();
        let request = pending.request.clone();
        let root = cx.weak_entity();
        let handle = self.window_handle;
        cx.defer(move |app| {
            let _ = handle.update(app, |_, window, app| {
                let _ = root.update(app, |root, cx| {
                    if root.pending_finish_file.as_ref().map(|p| &p.request) != Some(&request) {
                        return;
                    }
                    root.pending_finish_file = None;
                    let Some((run, site, unmerged)) = root.current_finish_file(&request, cx) else {
                        return;
                    };
                    if !root.state.repos.iter().any(|r| {
                        r.id == target_id
                            && r.lifetime() == lifetime
                            && r.spec.workdir == site
                            && r.common_dir.as_deref() == Some(run.common_dir.as_path())
                    }) {
                        return;
                    }
                    let pane = root.main_pane.read(cx).worktree_finish.clone();
                    pane.update(cx, |finish, cx| {
                        finish.focus_return = None;
                        finish.close(cx)
                    });
                    // Uncover the source window before selecting the operation's checkout.
                    root.leave_worktree_page(window, cx);
                    root.review_local_changes(target_id, window, cx);
                    let path = request.path;
                    if let Some(review) = request.review {
                        if let Some(msg) = review.selection(target_id) {
                            root.store.dispatch(msg);
                        }
                    } else if unmerged {
                        root.store.dispatch(Msg::SelectConflictDiff {
                            repo_id: target_id,
                            path,
                        });
                    } else {
                        root.store.dispatch(Msg::OpenFileContent {
                            repo_id: target_id,
                            source: gitcomet_core::domain::FileSource::WorkingDirectory,
                            path,
                        });
                    }
                });
            });
        });
    }
}
