use super::*;
use crate::msg::InternalMsg;
use crate::store::mutation_gate;
use crate::store::tests::worktree_finish::git_stdout;
use crate::store::tests::worktree_redirect::{repo_with_linked_worktree, wait_until};
use gitcomet_core::worktree_sync::{WorktreeSyncBase, WorktreeSyncStrategy};

#[test]
fn worktree_sync_worker_waits_for_the_primary_checkout_writer_and_advances_once() {
    let (_dir, primary, linked) = repo_with_linked_worktree();
    let backend: Arc<dyn GitBackend> = Arc::new(gitcomet_git_gix::GixBackend);
    let primary_repo = backend.open(&primary).unwrap();
    let linked_repo = backend.open(&linked).unwrap();
    let preview = Arc::new(
        linked_repo
            .preview_worktree_sync(WorktreeSyncBase::Primary)
            .unwrap(),
    );
    let reflog_count = || {
        git_stdout(&linked, &["reflog", "show", "--format=%H", "feature"])
            .lines()
            .count()
    };
    let before = reflog_count();
    let repo_id = RepoId(1);
    let mut repo_state = RepoState::new_opening(repo_id, linked_repo.spec().clone());
    repo_state.open = Loadable::Ready(());
    let mut repos = RepositoryRuntimes::default();
    repos.opened(repo_id, repo_state.lifetime_id(), linked_repo);
    let mut state = AppState {
        active_repo: Some(repo_id),
        repos: vec![repo_state],
        ..AppState::test_default()
    };
    let [effect]: [Effect; 1] = reduce(
        &mut repos,
        &AtomicU64::new(2),
        &mut state,
        Msg::SyncWorktree {
            repo_id,
            preview: Arc::clone(&preview),
            strategy: WorktreeSyncStrategy::FastForward,
        },
    )
    .try_into()
    .expect("one worktree sync effect");

    let executor = crate::store::executor::TaskExecutor::new(1);
    let (send, receive) = std::sync::mpsc::channel();
    let gate = mutation_gate::for_repo(primary_repo.as_ref());
    // Ordinary repository commands hold the shared side while writing. A
    // second shared acquisition would let the linked checkout change here.
    let primary_writer = gate.read().unwrap();
    schedule_effect_with_state_for_test(
        &executor, &executor, &backend, &mut repos, state, send, effect,
    );
    assert!(matches!(
        receive.recv_timeout(Duration::from_secs(5)).unwrap(),
        Msg::Internal(InternalMsg::GitOperationStarted { .. })
    ));
    // The registry holds weak references. A second strong owner confirms that
    // the linked worker reached this specific gate, independent of queue timing.
    wait_until(
        "linked sync worker at the primary checkout's mutation gate",
        || Arc::strong_count(&gate) > 1,
    );
    assert!(matches!(
        recv_effect_message(&receive, Duration::from_millis(200)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "HEAD"]),
        preview.head.as_ref()
    );
    assert_eq!(reflog_count(), before);
    drop(primary_writer);

    let Msg::Internal(InternalMsg::RepoCommandFinished {
        repo_id: finished,
        command: RepoCommandKind::SyncWorktree(command),
        result,
    }) = recv_effect_message(&receive, Duration::from_secs(15)).unwrap()
    else {
        panic!("expected the linked checkout's sync completion");
    };
    assert_eq!(finished, repo_id);
    assert!(Arc::ptr_eq(&command.preview, &preview));
    result.expect("sync after the other writer finished");
    executor.join();
    assert!(matches!(
        receive.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "HEAD"]),
        preview.base_head.as_ref()
    );
    assert_eq!(reflog_count(), before + 1);
    assert_eq!(fs::read(linked.join("b.txt")).unwrap(), b"two\n");
}
