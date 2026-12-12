use super::*;
use crate::msg::WorktreeSyncCommand;
use gitcomet_core::worktree_sync::{WorktreeSyncBase, WorktreeSyncPreview, WorktreeSyncStrategy};

const LINKED: RepoId = RepoId(1);
const OTHER: RepoId = RepoId(2);

fn setup() -> (AppState, Arc<WorktreeSyncPreview>) {
    let mut state = AppState::test_default();
    for (id, workdir) in [(LINKED, "/repo/feature"), (OTHER, "/repo/primary")] {
        state.repos.push(RepoState::new_opening(
            id,
            RepoSpec {
                workdir: workdir.into(),
            },
        ));
    }
    state.active_repo = Some(LINKED);
    let preview = WorktreeSyncPreview {
        base: WorktreeSyncBase::Primary,
        worktree: state.repos[0].spec.workdir.clone(),
        branch: "feature".into(),
        head: CommitId("feature-id".into()),
        base_ref: "refs/heads/main".into(),
        base_head: CommitId("base-id".into()),
        primary_branch: "main".into(),
        upstream_ref: None,
        ahead: 1,
        behind: 1,
        dirty: false,
        operation: Default::default(),
        available: vec![WorktreeSyncStrategy::Merge, WorktreeSyncStrategy::Rebase],
        recommended: Some(WorktreeSyncStrategy::Merge),
        blocked_reason: None,
        common_dir: "/repo/primary/.git".into(),
        git_dir: "/repo/primary/.git/worktrees/feature".into(),
        primary_head: CommitId("base-id".into()),
        status_fingerprint: "clean".into(),
    };
    (state, Arc::new(preview))
}

fn dispatch(state: &mut AppState, msg: Msg) -> Vec<Effect> {
    reduce(
        &mut RepositoryRuntimes::default(),
        &AtomicU64::new(3),
        state,
        msg,
    )
}

fn sync(preview: &Arc<WorktreeSyncPreview>, strategy: WorktreeSyncStrategy) -> Msg {
    Msg::SyncWorktree {
        repo_id: LINKED,
        preview: Arc::clone(preview),
        strategy,
    }
}

fn start(state: &mut AppState, preview: &Arc<WorktreeSyncPreview>) -> WorktreeSyncCommand {
    match dispatch(state, sync(preview, WorktreeSyncStrategy::Merge)).as_slice() {
        [
            Effect::RepoCommand(RepoCommandEffect::SyncWorktree {
                repo_id: LINKED,
                command,
            }),
        ] => command.clone(),
        effects => panic!("expected a sync command, got {effects:?}"),
    }
}

fn failed(command: WorktreeSyncCommand) -> Msg {
    Msg::Internal(RepoCommandKind::SyncWorktree(command).finished(
        LINKED,
        Err(Error::new(ErrorKind::Backend("sync stopped".into()))),
    ))
}

#[test]
fn worktree_sync_rejects_wrong_checkout_unavailable_strategy_and_repeat_submit() {
    let (mut state, preview) = setup();
    let mut other_checkout = preview.as_ref().clone();
    other_checkout.worktree = state.repos[1].spec.workdir.clone();
    assert!(
        dispatch(
            &mut state,
            sync(&Arc::new(other_checkout), WorktreeSyncStrategy::Merge)
        )
        .is_empty()
    );
    assert!(
        dispatch(
            &mut state,
            sync(&preview, WorktreeSyncStrategy::FastForward)
        )
        .is_empty()
    );
    state.active_repo = Some(OTHER);
    assert!(dispatch(&mut state, sync(&preview, WorktreeSyncStrategy::Merge)).is_empty());
    state.active_repo = Some(LINKED);
    let command = start(&mut state, &preview);
    assert!(state.repos[0].git_operation_in_flight());
    assert!(dispatch(&mut state, sync(&preview, WorktreeSyncStrategy::Merge)).is_empty());
    assert_eq!(state.repos[0].local_actions_in_flight, 1);
    assert_eq!(state.repos[0].sequencer_actions_in_flight, 1);
    dispatch(&mut state, failed(command));
    assert!(!state.repos[0].git_operation_in_flight());
    assert!(state.repos[0].worktree_sync_conflict.is_none());
    assert_eq!(state.repos[0].local_actions_in_flight, 0);
}

#[test]
fn worktree_sync_conflict_refreshes_only_the_origin_and_preserves_git_output() {
    let (mut state, preview) = setup();
    let mut command = start(&mut state, &preview);
    let path = PathBuf::from("src/merge.txt");
    let result = command.record_outcome(
        gitcomet_core::worktree_sync::WorktreeSyncOutcome::Conflicted {
            output: CommandOutput {
                command: "git merge base-id".into(),
                stdout: "Auto-merging src/merge.txt".into(),
                stderr: "Merge stopped".into(),
                exit_code: Some(1),
            },
            first_unmerged_path: path.clone(),
        },
    );
    state.active_repo = Some(OTHER);
    let effects = dispatch(
        &mut state,
        Msg::Internal(RepoCommandKind::SyncWorktree(command).finished(LINKED, result)),
    );
    assert_eq!(state.active_repo, Some(OTHER));
    let repo = &state.repos[0];
    let stopped = repo.worktree_sync_conflict.as_ref().unwrap();
    assert_eq!(stopped.lifetime, repo.lifetime_id());
    assert!(Arc::ptr_eq(&stopped.preview, &preview));
    assert_eq!(stopped.path, path);
    let entry = repo.feedback.command_log.last().unwrap();
    assert!(!entry.ok);
    assert_eq!(
        entry.failure_id,
        Some(gitcomet_core::error::GitFailureId::StoppedAtConflicts)
    );
    assert_eq!(entry.stdout.as_ref(), "Auto-merging src/merge.txt");
    assert_eq!(entry.stderr.as_ref(), "Merge stopped");
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Status(StatusEffect::LoadStatus { repo_id: LINKED })
    )));
    assert!(state.repos[1].worktree_sync_conflict.is_none());
    assert!(state.repos[1].feedback.command_log.is_empty());
}

#[test]
fn worktree_sync_drops_retired_or_replayed_completions_without_releasing_new_request() {
    let (mut state, preview) = setup();
    let first = start(&mut state, &preview);
    state.repos[0].retire_repository_lifetime();
    let second = start(&mut state, &preview);
    assert!(dispatch(&mut state, failed(first)).is_empty());
    assert_eq!(state.repos[0].worktree_sync_request, Some(second.seq));
    assert!(state.repos[0].git_operation_in_flight());
    let old = second.clone();
    dispatch(&mut state, failed(second));
    let third = start(&mut state, &preview);
    assert!(dispatch(&mut state, failed(old)).is_empty());
    assert_eq!(state.repos[0].worktree_sync_request, Some(third.seq));
    assert_eq!(state.repos[0].feedback.command_log.len(), 1);
    let effects = dispatch(
        &mut state,
        Msg::Internal(RepoCommandKind::SyncWorktree(third).finished(
            LINKED,
            Ok(CommandOutput::empty_success("git merge base-id")),
        )),
    );
    assert!(!effects.is_empty());
    assert!(state.repos[0].feedback.command_log.last().unwrap().ok);
    assert!(!state.repos[0].git_operation_in_flight());
}
