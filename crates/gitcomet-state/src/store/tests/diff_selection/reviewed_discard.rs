use super::*;
use gitcomet_core::domain::{DiffArea, DiscardTarget};

fn fixture() -> (AppState, Msg) {
    let mut state =
        status_action_state(DiffTarget::working_tree("a.txt".into(), DiffArea::Unstaged));
    let entry = FileStatus {
        path: "a.txt".into(),
        kind: FileStatusKind::Modified,
        conflict: None,
    };
    let repo = &mut state.repos[0];
    repo.submodules = Loadable::Ready(Arc::new(vec![]));
    repo.worktree_status = Loadable::Ready(Arc::new(vec![entry.clone()]));
    let message = Msg::DiscardReviewed {
        repo_id: repo.id,
        lifetime: repo.lifetime_id(),
        targets: Arc::from([DiscardTarget {
            entry,
            area: DiffArea::Unstaged,
            submodule: None,
        }]),
    };
    (state, message)
}

fn submit(state: &mut AppState, msg: Msg) -> Vec<Effect> {
    reduce(&mut Default::default(), &AtomicU64::new(3), state, msg)
}

#[test]
fn reviewed_discard_does_not_follow_a_reused_repository_id() {
    let (_, obsolete) = fixture();
    let (mut reopened, _) = fixture();
    let before = reopened.repos[0].ops_rev;
    assert!(submit(&mut reopened, obsolete).is_empty());
    assert_eq!(reopened.repos[0].local_actions_in_flight, 0);
    assert_eq!(reopened.repos[0].ops_rev, before);
    assert!(reopened.repos[0].feedback.last_error.is_none());
    assert!(reopened.repos[0].feedback.diagnostics.is_empty());
}

#[test]
fn reviewed_discard_rechecks_activity_before_scheduling() {
    let (mut state, msg) = fixture();
    state.active_repo = None;
    assert!(submit(&mut state, msg).is_empty());
    assert_eq!(state.repos[0].local_actions_in_flight, 0);

    for mark_busy in [
        (|repo: &mut RepoState| repo.local_actions_in_flight = 1) as fn(&mut RepoState),
        |repo| repo.sequencer_actions_in_flight = 1,
        |repo| repo.worktree_pull_in_flight = 1,
        |repo| repo.commit_in_flight = 1,
        |repo| repo.bisect_actions_in_flight = 1,
    ] {
        let (mut state, msg) = fixture();
        mark_busy(&mut state.repos[0]);
        let repo = &state.repos[0];
        let target = repo.diff_state.diff_target.clone();
        let local = repo.local_actions_in_flight;
        let rev = repo.ops_rev;
        assert!(submit(&mut state, msg).is_empty());
        let repo = &state.repos[0];
        assert_eq!(repo.local_actions_in_flight, local);
        assert_eq!(repo.diff_state.diff_target, target);
        assert_ne!(repo.ops_rev, rev);
        // A refusal reports a diagnostic without overwriting the result of
        // the ongoing command, which owns last_error.
        assert!(repo.feedback.last_error.is_none());
        assert!(matches!(repo.feedback.diagnostics.as_slice(), [entry]
            if entry.kind == crate::model::DiagnosticKind::Error
                && entry.message.contains("Git is busy")));
    }
}

#[test]
fn reviewed_discard_rejects_an_empty_selection_and_a_reopening_repo() {
    let (mut state, mut msg) = fixture();
    if let Msg::DiscardReviewed { targets, .. } = &mut msg {
        *targets = Arc::from([]);
    }
    assert!(submit(&mut state, msg).is_empty());
    assert_eq!(state.repos[0].local_actions_in_flight, 0);
    assert!(
        state.repos[0].feedback.diagnostics[0]
            .message
            .contains("No files")
    );

    let (mut state, msg) = fixture();
    state.repos[0].open = Loadable::Loading;
    assert!(submit(&mut state, msg).is_empty());
    assert_eq!(state.repos[0].local_actions_in_flight, 0);
    assert!(state.repos[0].feedback.diagnostics.is_empty());
}

#[test]
fn reviewed_discard_preserves_the_review_and_settles_a_failed_action() {
    let (mut state, msg) = fixture();
    let target = state.repos[0].diff_state.diff_target.clone();
    let expected = match &msg {
        Msg::DiscardReviewed { targets, .. } => Arc::clone(targets),
        _ => unreachable!(),
    };
    let effects = submit(&mut state, msg);
    assert!(matches!(
        effects.as_slice(),
        [Effect::DiscardReviewed {repo_id: RepoId(1), targets}] if Arc::ptr_eq(&expected, targets)
    ));
    assert_eq!(state.repos[0].local_actions_in_flight, 1);
    finish_status_action(
        &mut state,
        RepoId(1),
        RepoActionKind::DiscardWorktreeChangesPaths,
        vec!["a.txt".into()],
        false,
    );
    assert_eq!(state.repos[0].local_actions_in_flight, 0);
    assert_eq!(state.repos[0].diff_state.diff_target, target);
    assert!(state.repos[0].feedback.last_error.is_some());
}
