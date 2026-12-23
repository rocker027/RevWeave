//! Resolve tab navigation in the same order as opens, closes and reorders.
//! A window can receive more than one input before it draws the next snapshot.

use super::{AppState, AppStore, RepoId};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoTabTarget {
    /// A numbered shortcut or a pointer hit identifies the displayed tab.
    Id(RepoId),
    Previous,
    Next,
}

impl RepoTabTarget {
    pub(super) fn resolve(self, state: &AppState) -> Option<RepoId> {
        let tabs = &state.repos;
        let target = match self {
            Self::Id(id) => tabs.iter().find(|repo| repo.id == id)?.id,
            Self::Previous | Self::Next => {
                let active = tabs
                    .iter()
                    .position(|repo| Some(repo.id) == state.active_repo);
                let index = match active {
                    None => 0,
                    Some(i) if self == Self::Previous => i.checked_sub(1).unwrap_or(tabs.len() - 1),
                    Some(i) => (i + 1) % tabs.len(),
                };
                tabs.get(index)?.id
            }
        };
        // A real re-selection must not cause a refresh. SetActiveRepo is also
        // used for focus refreshes, so only suppress it for tab navigation.
        (Some(target) != state.active_repo).then_some(target)
    }
}

/// Only the worker knows whether an input will change the active tab.
/// A no-op waits for any earlier step without forcing another publication.
#[derive(Clone)]
pub struct RepoTabRequest(Arc<OnceLock<u64>>);

impl RepoTabRequest {
    pub(super) fn resolve(&self, revision: u64) {
        let _ = self.0.set(revision);
    }

    pub fn pending_in(&self, state: &AppState) -> bool {
        self.0
            .get()
            .is_none_or(|revision| state.repo_tab_revision < *revision)
    }
}

impl AppStore {
    /// Queue a user's tab selection without synchronously reading the store.
    pub fn select_repo_tab(&self, target: RepoTabTarget) -> RepoTabRequest {
        let request = RepoTabRequest(Arc::default());
        if !self.msg_tx.select_repo_tab(target, request.clone()) {
            request.resolve(0);
        }
        request
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepoState;
    use gitcomet_core::domain::RepoSpec;

    fn tabs(ids: &[u64], active: Option<u64>) -> AppState {
        let mut state = AppState {
            active_repo: active.map(RepoId),
            ..AppState::test_default()
        };
        for &id in ids {
            state.repos.push(RepoState::new_opening(
                RepoId(id),
                RepoSpec {
                    workdir: format!("tab-{id}").into(),
                },
            ));
        }
        state
    }

    #[test]
    fn adjacent_repo_tab_id_wraps_left_from_first_repo() {
        let state = tabs(&[1, 2, 3], Some(1));
        assert_eq!(RepoTabTarget::Previous.resolve(&state), Some(RepoId(3)));
    }

    #[test]
    fn adjacent_repo_tab_id_wraps_right_from_last_repo() {
        let state = tabs(&[1, 2, 3], Some(3));
        assert_eq!(RepoTabTarget::Next.resolve(&state), Some(RepoId(1)));
    }

    #[test]
    fn adjacent_repo_tab_id_defaults_to_first_when_no_repo_is_active() {
        let state = tabs(&[4, 5], None);
        assert_eq!(RepoTabTarget::Next.resolve(&state), Some(RepoId(4)));
        assert_eq!(RepoTabTarget::Previous.resolve(&state), Some(RepoId(4)));
        assert_eq!(RepoTabTarget::Next.resolve(&tabs(&[], None)), None);
    }

    #[test]
    fn adjacent_repo_tab_id_noops_for_single_active_repo() {
        let state = tabs(&[9], Some(9));
        assert_eq!(RepoTabTarget::Next.resolve(&state), None);
        assert_eq!(RepoTabTarget::Previous.resolve(&state), None);
    }

    #[test]
    fn repo_tab_click_ignores_the_active_repo_and_closed_tabs() {
        let state = tabs(&[5, 8], Some(5));
        assert_eq!(RepoTabTarget::Id(RepoId(5)).resolve(&state), None);
        assert_eq!(RepoTabTarget::Id(RepoId(6)).resolve(&state), None);
    }

    #[test]
    fn repo_tab_click_activates_the_displayed_id_even_after_a_reorder() {
        let state = tabs(&[6, 7, 5], Some(5));
        assert_eq!(
            RepoTabTarget::Id(RepoId(6)).resolve(&state),
            Some(RepoId(6))
        );
        assert_eq!(RepoTabTarget::Previous.resolve(&state), Some(RepoId(7)));
    }

    #[test]
    fn worker_reselection_and_closed_targets_do_not_publish_or_reload() {
        use std::sync::Arc;
        use std::time::Duration;
        let (store, _events) = AppStore::new_test(Arc::new(crate::store::tests::FailingBackend));
        let original = Arc::new(tabs(&[1, 2], Some(1)));
        store.replace_snapshot_for_test(Arc::clone(&original));
        let before = store.snapshot_with_publication().1;
        let same = store.select_repo_tab(RepoTabTarget::Id(RepoId(1)));
        let missing = store.select_repo_tab(RepoTabTarget::Id(RepoId(3)));
        let after = store
            .barrier_for_test()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(before, after);
        assert!(Arc::ptr_eq(&original, &store.snapshot()));
        assert!(!same.pending_in(&original));
        assert!(!missing.pending_in(&original));
    }

    #[test]
    fn tab_receipt_distinguishes_a_round_trip_and_trailing_noop_from_the_initial_tab() {
        let (store, _events) = AppStore::new_test(Arc::new(crate::store::tests::FailingBackend));
        let original = Arc::new(tabs(&[1, 2], Some(1)));
        store.replace_snapshot_for_test(Arc::clone(&original));
        let first = store.select_repo_tab(RepoTabTarget::Next);
        store
            .barrier_for_test()
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        let middle = store.snapshot();
        let last = store.select_repo_tab(RepoTabTarget::Previous);
        let same = store.select_repo_tab(RepoTabTarget::Id(RepoId(1)));
        store
            .barrier_for_test()
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        let current = store.snapshot();
        assert_eq!(original.active_repo, current.active_repo);
        assert!(first.pending_in(&original));
        assert!(!first.pending_in(&middle));
        for request in [last, same] {
            assert!(request.pending_in(&original));
            assert!(request.pending_in(&middle));
            assert!(!request.pending_in(&current));
        }
    }

    #[test]
    fn worker_resolves_steps_after_older_reorders_and_closes() {
        use crate::msg::Msg;
        use std::sync::Arc;
        use std::time::Duration;
        let (store, _events) = AppStore::new_test(Arc::new(crate::store::tests::FailingBackend));
        store.replace_snapshot_for_test(Arc::new(tabs(&[1, 2, 3], Some(1))));
        store.dispatch(Msg::ReorderRepoTabs {
            repo_id: RepoId(3),
            insert_before: Some(RepoId(2)),
        });
        store.select_repo_tab(RepoTabTarget::Next);
        store
            .barrier_for_test()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(store.snapshot().active_repo, Some(RepoId(3)));

        store.dispatch(Msg::CloseRepo { repo_id: RepoId(2) });
        store.select_repo_tab(RepoTabTarget::Id(RepoId(2)));
        store.select_repo_tab(RepoTabTarget::Next);
        store
            .barrier_for_test()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        let snapshot = store.snapshot();
        assert_eq!(snapshot.active_repo, Some(RepoId(1)));
        assert_eq!(snapshot.repos.len(), 2);
        assert!(snapshot.repos.iter().all(|repo| repo.id != RepoId(2)));
    }
}
