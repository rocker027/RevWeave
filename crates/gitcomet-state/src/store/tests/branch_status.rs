use super::*;
use crate::model::BranchStatusState;
use crate::store::repository_runtime::RepositoryRuntimes;
use gitcomet_core::branch_status::BranchBaseStatus;

fn open_repo(repo_id: RepoId) -> (RepositoryRuntimes, AppState) {
    let mut repos: RepositoryRuntimes = Default::default();
    repos.attach_repository_for_test(repo_id, Arc::new(DummyRepo::new("/tmp/branch-status")));
    let mut state = AppState::test_default();
    state.repos.push(RepoState::new_opening(
        repo_id,
        RepoSpec {
            workdir: PathBuf::from("/tmp/branch-status"),
        },
    ));
    state.active_repo = Some(repo_id);
    (repos, state)
}

fn commit(fill: char) -> CommitId {
    CommitId(fill.to_string().repeat(40).into())
}

fn load(repo_id: RepoId, base_tip: CommitId, cancellation: CancellationToken) -> Msg {
    Msg::LoadBranchStatus {
        repo_id,
        base_ref: "refs/heads/main".into(),
        base_tip,
        branches: vec![("topic".into(), commit('b'))],
        cancellation,
    }
}

fn loaded(repo_id: RepoId, generation: u64) -> Msg {
    Msg::Internal(crate::msg::InternalMsg::BranchStatusLoaded {
        repo_id,
        generation,
        result: Ok(vec![BranchBaseStatus {
            name: "topic".into(),
            tip: commit('b'),
            ahead: 0,
            behind: 2,
            likely_squashed: false,
            local_activity: None,
        }]),
    })
}

fn slot(state: &AppState) -> &BranchStatusState {
    state.repos[0]
        .branch_status
        .as_ref()
        .expect("branch status")
}

#[test]
fn a_newer_request_cancels_the_older_one_and_ignores_its_late_result() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);
    let ids = AtomicU64::new(1);
    let old_token = CancellationToken::new();

    let effects = reduce(
        &mut repos,
        &ids,
        &mut state,
        load(repo_id, commit('a'), old_token.clone()),
    );
    let [
        Effect::LoadBranchStatus {
            generation: old_generation,
            base_tip,
            branches,
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("expected a load effect: {effects:?}");
    };
    assert_eq!(*base_tip, commit('a'));
    assert_eq!(branches, &vec![("topic".to_owned(), commit('b'))]);
    let old_generation = *old_generation;

    reduce(
        &mut repos,
        &ids,
        &mut state,
        load(repo_id, commit('c'), CancellationToken::new()),
    );
    assert!(old_token.is_cancelled());
    reduce(
        &mut repos,
        &ids,
        &mut state,
        loaded(repo_id, old_generation),
    );

    assert!(slot(&state).result.is_loading());
    assert_eq!(slot(&state).base_tip, commit('c'));

    let generation = slot(&state).generation;
    reduce(&mut repos, &ids, &mut state, loaded(repo_id, generation));
    let Loadable::Ready(statuses) = &slot(&state).result else {
        panic!("expected the current result to land");
    };
    assert_eq!(statuses[0].behind, 2);
}

#[test]
fn a_result_for_a_cancelled_request_is_dropped() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);
    let ids = AtomicU64::new(1);
    let token = CancellationToken::new();
    reduce(
        &mut repos,
        &ids,
        &mut state,
        load(repo_id, commit('a'), token.clone()),
    );
    let generation = slot(&state).generation;

    token.cancel();
    reduce(&mut repos, &ids, &mut state, loaded(repo_id, generation));

    assert!(slot(&state).result.is_loading());
}

#[test]
fn an_empty_delete_request_does_nothing() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);

    let effects = reduce(
        &mut repos,
        &AtomicU64::new(1),
        &mut state,
        Msg::DeleteBranchesContainedIn {
            repo_id,
            base_ref: "refs/heads/main".into(),
            branches: Vec::new(),
        },
    );

    assert!(effects.is_empty());
}

#[test]
fn deletion_forwards_the_measured_tips_and_base_unchanged() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);
    let measured = |name: &str, tip, allow_unmerged, worktree: Option<&str>| {
        gitcomet_core::branch_status::MeasuredBranchDeletion {
            name: name.to_owned(),
            tip,
            allow_unmerged,
            worktree: worktree.map(std::path::PathBuf::from),
        }
    };
    let branches = vec![
        measured("topic", commit('b'), false, None),
        measured("old", commit('d'), true, Some("/w/old")),
    ];

    let effects = reduce(
        &mut repos,
        &AtomicU64::new(1),
        &mut state,
        Msg::DeleteBranchesContainedIn {
            repo_id,
            base_ref: "refs/remotes/origin/main".into(),
            branches: branches.clone(),
        },
    );

    let [
        Effect::DeleteBranchesContainedIn {
            base_ref,
            branches: sent,
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("expected a delete effect: {effects:?}");
    };
    assert_eq!(base_ref, "refs/remotes/origin/main");
    assert_eq!(sent, &branches);
}

#[test]
fn refresh_retries_failed_remote_tracking_refs_without_fetching() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);
    state.repos[0].open = Loadable::Ready(());
    state.repos[0].set_remote_branches(Loadable::Error("read failed".into()));
    let effects = reduce(
        &mut repos,
        &AtomicU64::new(1),
        &mut state,
        Msg::RefreshRemoteBranches { repo_id },
    );
    assert!(matches!(
        effects.as_slice(),
        [Effect::References(
            crate::msg::ReferenceEffect::LoadRemoteBranches { .. }
        )]
    ));
    assert!(state.repos[0].remote_branches.is_loading());
}

fn load_commits(repo_id: RepoId, tip: CommitId, cancellation: CancellationToken) -> Msg {
    Msg::LoadBranchCommits {
        repo_id,
        base_tip: commit('a'),
        tip,
        cancellation,
    }
}

fn commits_loaded(repo_id: RepoId, generation: u64) -> Msg {
    Msg::Internal(crate::msg::InternalMsg::BranchCommitsLoaded {
        repo_id,
        generation,
        result: Ok(gitcomet_core::branch_status::BranchUniqueCommits {
            merge_base: Some(commit('a')),
            commits: Vec::new(),
        }),
    })
}

#[test]
fn selecting_another_branch_cancels_the_previous_commit_listing() {
    let repo_id = RepoId(1);
    let (mut repos, mut state) = open_repo(repo_id);
    let ids = AtomicU64::new(1);
    let old_token = CancellationToken::new();

    let first = reduce(
        &mut repos,
        &ids,
        &mut state,
        load_commits(repo_id, commit('b'), old_token.clone()),
    );
    reduce(
        &mut repos,
        &ids,
        &mut state,
        load_commits(repo_id, commit('c'), CancellationToken::new()),
    );

    assert!(matches!(
        first.as_slice(),
        [Effect::LoadBranchCommits { generation: 1, .. }]
    ));
    assert!(old_token.is_cancelled());
    reduce(&mut repos, &ids, &mut state, commits_loaded(repo_id, 1));
    let slot = state.repos[0].branch_commits.as_ref().unwrap();
    assert_eq!(slot.tip, commit('c'));
    assert!(slot.result.is_loading());

    reduce(&mut repos, &ids, &mut state, commits_loaded(repo_id, 2));
    let slot = state.repos[0].branch_commits.as_ref().unwrap();
    assert!(slot.result.ready().is_some());
}
