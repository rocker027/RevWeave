//! A main-window file selection and its acknowledgement in the same snapshot.
//! The chosen file alone cannot tell a round trip (A → B → A) from no input.

use super::{AppState, AppStore, Msg, RepoId};
use crate::model::{RepoLifetime, RepoState};
use gitcomet_core::domain::{DiffArea, DiffTarget};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Only main-view file navigation travels with a selection receipt. Mutations
/// and hosted sessions keep their existing dispatch paths.
pub enum ReviewFile {
    Diff(DiffTarget),
    Conflict(PathBuf),
    Inline(usize),
    Clear,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FileRequestId {
    repo: RepoId,
    lifetime: RepoLifetime,
    sequence: u64,
}

impl FileRequestId {
    fn new(repo: &RepoState) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            repo: repo.id,
            lifetime: repo.lifetime_id(),
            sequence: NEXT
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .expect("file selection identity space exhausted"),
        }
    }

    fn matches(self, repo: &RepoState) -> bool {
        self.repo == repo.id && self.lifetime == repo.lifetime_id()
    }

    /// Called under the reducer's existing write guard, including for a
    /// request the reducer will decline. A tab switch can leave it inactive.
    pub(super) fn acknowledge(self, state: &mut AppState) -> bool {
        let Some(repo) = state.repos.iter_mut().find(|repo| self.matches(repo)) else {
            return false;
        };
        repo.navigation.review_file_request = self.sequence;
        state.active_repo == Some(self.repo)
    }
}

/// The last selection issued by the window. Only use its target for further
/// navigation, never to act on a file the user has not yet seen.
pub struct ReviewFileRequest {
    id: FileRequestId,
    target: Option<DiffTarget>,
    inline_index: Option<usize>,
}

impl ReviewFileRequest {
    pub fn pending_in(&self, repo: &RepoState) -> bool {
        self.id.matches(repo) && repo.navigation.review_file_request < self.id.sequence
    }

    pub fn target(&self) -> Option<&DiffTarget> {
        self.target.as_ref()
    }

    pub fn inline_index(&self) -> Option<usize> {
        self.inline_index
    }
}

impl AppStore {
    /// The window issues these in input order on its UI thread. The worker
    /// preserves that order and may publish more than one before the next draw.
    pub fn select_review_file(
        &self,
        repo: &RepoState,
        file: ReviewFile,
    ) -> Option<ReviewFileRequest> {
        let repo_id = repo.id;
        let (msg, target, inline_index) = match file {
            ReviewFile::Diff(target) => (
                Msg::SelectDiff {
                    repo_id,
                    target: target.clone(),
                },
                Some(target),
                None,
            ),
            ReviewFile::Conflict(path) => (
                Msg::SelectConflictDiff {
                    repo_id,
                    path: path.clone(),
                },
                Some(DiffTarget::working_tree(path, DiffArea::Unstaged)),
                None,
            ),
            ReviewFile::Inline(selected_ix) => {
                let inline = repo.diff_state.inline_submodule_diff.as_ref()?;
                let target = inline.entries.get(selected_ix)?.target.clone();
                (
                    Msg::SelectInlineSubmoduleDiff {
                        repo_id,
                        selected_ix,
                    },
                    Some(target),
                    Some(selected_ix),
                )
            }
            ReviewFile::Clear => (Msg::ClearDiffSelection { repo_id }, None, None),
        };
        let id = FileRequestId::new(repo);
        self.msg_tx
            .select_review_file(msg, id)
            .then_some(ReviewFileRequest {
                id,
                target,
                inline_index,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::FailingBackend;
    use gitcomet_core::domain::RepoSpec;
    use std::sync::Arc;
    use std::time::Duration;

    fn scene() -> AppState {
        let id = RepoId(27);
        AppState {
            active_repo: Some(id),
            repos: vec![RepoState::new_opening(
                id,
                RepoSpec {
                    workdir: "review-fixture".into(),
                },
            )],
            ..AppState::test_default()
        }
    }

    fn worker(state: AppState) -> (AppStore, smol::channel::Receiver<crate::msg::StoreEvent>) {
        let (store, events) = AppStore::new_test(Arc::new(FailingBackend));
        store.disable_repo_monitors_for_test();
        store.replace_snapshot_for_test(Arc::new(state));
        (store, events)
    }

    fn processed(store: &AppStore) -> Arc<AppState> {
        store
            .barrier_for_test()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        store.snapshot()
    }

    fn diff(name: &str) -> DiffTarget {
        DiffTarget::working_tree(name.into(), DiffArea::Unstaged)
    }

    #[test]
    fn review_request_distinguishes_two_selections_even_when_the_target_repeats() {
        let (store, _events) = worker(scene());
        let shown = store.snapshot();
        let repo = &shown.repos[0];
        let first = store
            .select_review_file(repo, ReviewFile::Diff(diff("b")))
            .unwrap();
        let intermediate = processed(&store);
        assert_eq!(
            intermediate.repos[0].diff_state.diff_target.as_ref(),
            first.target()
        );
        let last = store
            .select_review_file(repo, ReviewFile::Diff(diff("b")))
            .unwrap();
        let final_state = processed(&store);
        assert!(first.pending_in(repo));
        assert!(!first.pending_in(&intermediate.repos[0]));
        assert!(last.pending_in(&intermediate.repos[0]));
        assert!(!last.pending_in(&final_state.repos[0]));
        assert!(!first.pending_in(&final_state.repos[0]));
        assert_eq!(final_state.repos[0].diff_state.diff_target, Some(diff("b")));
    }

    #[test]
    fn review_request_acknowledges_a_refusal_without_changing_the_preview() {
        let mut state = scene();
        state.git_runtime.availability =
            gitcomet_core::process::GitExecutableAvailability::Unavailable {
                detail: "fixture".into(),
            };
        let (store, _events) = worker(state);
        let shown = store.snapshot();
        let request = store
            .select_review_file(&shown.repos[0], ReviewFile::Diff(diff("b")))
            .unwrap();
        let current = processed(&store);
        assert!(!request.pending_in(&current.repos[0]));
        assert!(current.repos[0].diff_state.diff_target.is_none());
    }

    #[test]
    fn review_request_does_not_navigate_an_inactive_or_reopened_tab() {
        for reopened in [false, true] {
            let shown = scene();
            let mut state = shown.clone();
            if reopened {
                state = scene();
            } else {
                state.active_repo = None;
            }
            let (store, _events) = worker(state);
            let request = store
                .select_review_file(&shown.repos[0], ReviewFile::Diff(diff("b")))
                .unwrap();
            let current = processed(&store);
            assert!(!request.pending_in(&current.repos[0]));
            assert!(current.repos[0].diff_state.diff_target.is_none());
            assert_eq!(current.repos[0].navigation.canvas_requests, 0);
            assert_eq!(
                current.repos[0].navigation.review_file_request == 0,
                reopened
            );
        }
    }

    #[test]
    fn review_request_is_ordered_with_plain_file_and_clear_messages() {
        let (store, _events) = worker(scene());
        let shown = store.snapshot();
        let repo = &shown.repos[0];
        let first = store
            .select_review_file(repo, ReviewFile::Diff(diff("a")))
            .unwrap();
        store.dispatch(Msg::SelectDiff {
            repo_id: repo.id,
            target: diff("b"),
        });
        let middle = processed(&store);
        assert!(!first.pending_in(&middle.repos[0]));
        assert_eq!(middle.repos[0].diff_state.diff_target, Some(diff("b")));
        let clear = store.select_review_file(repo, ReviewFile::Clear).unwrap();
        let current = processed(&store);
        assert!(clear.pending_in(&middle.repos[0]));
        assert!(!clear.pending_in(&current.repos[0]));
        assert!(current.repos[0].diff_state.diff_target.is_none());
    }
}
