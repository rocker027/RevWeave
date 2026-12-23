//! One main-window file cursor shared by the file list and the diff pane.
//! Each pane checks the receipt against its own snapshot. The faster pane
//! must not acknowledge a change on the slower pane's behalf.

use super::*;
use gitcomet_state::store::{RepoTabRequest, RepoTabTarget, ReviewFile, ReviewFileRequest};
use std::cell::{Ref, RefCell};
use std::rc::Rc;

#[derive(Default)]
struct Requests {
    file: Option<ReviewFileRequest>,
    tab: Option<RepoTabRequest>,
}

#[derive(Clone, Default)]
pub(super) struct FileNavigation(Rc<RefCell<Requests>>);

impl FileNavigation {
    pub(super) fn pending(&self, repo: &RepoState) -> Option<Ref<'_, ReviewFileRequest>> {
        Ref::filter_map(self.0.borrow(), |requests| {
            requests
                .file
                .as_ref()
                .filter(|request| request.pending_in(repo))
        })
        .ok()
    }

    pub(super) fn select_tab(&self, store: &AppStore, target: RepoTabTarget) {
        self.0.borrow_mut().tab = Some(store.select_repo_tab(target));
    }

    pub(super) fn switching_tabs(&self, state: &AppState) -> bool {
        self.0
            .borrow()
            .tab
            .as_ref()
            .is_some_and(|request| request.pending_in(state))
    }

    pub(super) fn warning(
        &self,
        state: &AppState,
        repo: &RepoState,
        cx: &App,
    ) -> Option<&'static str> {
        if self.switching_tabs(state) {
            return Some(crate::localization::text(
                cx,
                "Switching repositories. This action was skipped. Check the active tab and try again.",
                "正在切換儲存庫，這次未執行。請確認目前分頁後再試。",
            ));
        }
        self.pending(repo)?;
        Some(crate::localization::text(
            cx,
            "Switching files. This action was skipped. Try again when the file opens.",
            "正在切換檔案，這次未執行。檔案開啟後請再試。",
        ))
    }

    fn track(&self, request: Option<ReviewFileRequest>) {
        if let Some(request) = request {
            self.0.borrow_mut().file = Some(request);
        }
    }
}

impl DetailsPaneView {
    pub(in crate::view) fn select_review_file(&self, repo_id: RepoId, file: ReviewFile) {
        if let Some(repo) = self.active_repo().filter(|repo| repo.id == repo_id) {
            // Clicking the already displayed row still establishes an
            // explicit selection. It need not block the selection's commands.
            // A → B → A, on the other hand, still has B in flight.
            if let ReviewFile::Diff(target) = &file
                && repo.diff_state.diff_target.as_ref() == Some(target)
                && repo.diff_state.inline_submodule_diff.is_none()
                && !repo.diff_state.content_preview
                && self.file_navigation.pending(repo).is_none()
            {
                self.store.dispatch(Msg::SelectDiff {
                    repo_id,
                    target: target.clone(),
                });
                return;
            }
            self.file_navigation
                .track(self.store.select_review_file(repo, file));
        }
    }

    /// Use only for navigation. Commands still require a displayed target.
    pub(in crate::view) fn review_file_selected(
        &self,
        repo_id: RepoId,
        target: &DiffTarget,
    ) -> bool {
        self.active_repo().is_some_and(|repo| {
            repo.id == repo_id
                && match self.file_navigation.pending(repo) {
                    Some(request) => request.target() == Some(target),
                    None => repo.diff_state.diff_target.as_ref() == Some(target),
                }
        })
    }
}

impl DiffRenderer {
    pub(in crate::view) fn select_review_file(&self, repo_id: RepoId, file: ReviewFile) {
        if let Some(repo) = self.active_repo().filter(|repo| repo.id == repo_id) {
            self.file_navigation
                .track(self.store.select_review_file(repo, file));
        }
    }
}
