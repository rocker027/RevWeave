use super::*;
use crate::store::finish_temporary::RetainedTarget;

pub(super) fn read(store: &AppStore, path: &Path) -> RetainedTarget {
    candidate(store, path).expect("recognized temporary checkout")
}

fn candidate(store: &AppStore, path: &Path) -> Option<RetainedTarget> {
    let state = store.snapshot();
    let repo = &state.repos[0];
    let tree = store
        .repository(repo.id, repo.lifetime())
        .unwrap()
        .list_worktrees(&CancellationToken::new())
        .unwrap()
        .into_iter()
        .find(|tree| tree.path == path)
        .expect("registered worktree");
    store.retained_finish_target(repo.id, repo.lifetime(), &tree)
}

fn open(
    path: &Path,
    dispatcher: Arc<FakeAgentDispatcher>,
) -> (AppStore, smol::channel::Receiver<StoreEvent>) {
    let (store, rx) = AppStore::new_test_with_agent_dispatcher(
        Arc::new(gitcomet_git_gix::GixBackend),
        dispatcher,
    );
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::OpenRepo(path.to_owned()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !store
        .snapshot()
        .repos
        .first()
        .is_some_and(|r| r.open.ready().is_some() && r.common_dir.is_some())
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    (store, rx)
}

fn retained(main: &Path, src: &Path) -> PathBuf {
    let target = format!("kept-{}", uuid::Uuid::new_v4());
    run_git(main, &["branch", &target]);
    let (store, _rx, run) = open_real_store_and_preview_onto(
        main,
        src,
        &target,
        FinishMode::MergeInto,
        false,
        false,
        Arc::new(FakeAgentDispatcher::unavailable()),
    );
    let path = run.target.host.path().unwrap().to_owned();
    let (peer, _rx2) =
        AppStore::new_test_sharing_preferences(Arc::new(gitcomet_git_gix::GixBackend), &store);
    peer.set_running_terminal_paths(vec![path.clone()]);
    confirm_finish_preview(&store, &run);
    let done = wait_real_run(&store, |r| !r.is_active());
    assert!(
        done.temp_worktree_kept_note
            .as_ref()
            .is_some_and(|note| note.contains("terminal")),
        "{done:?}"
    );
    peer.set_running_terminal_paths(vec![]);
    path
}

#[test]
fn finish_temp_survives_restart_and_checks_hidden_files_sessions_and_registration() {
    let (_dir, main, src) = setup_real_finish_fixture(false);
    let path = retained(&main, &src);
    let dispatcher = Arc::new(FakeAgentDispatcher::unavailable());
    let (store, _rx) = open(&main, dispatcher.clone());
    let saved = read(&store, &path);
    assert!(!saved.changed());
    let clean = || store.remove_retained_finish_target(&saved, &CancellationToken::new());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(
        store
            .remove_retained_finish_target(&saved, &cancelled)
            .is_err()
    );

    let (peer, _rx2) = open(&main, dispatcher.clone());
    assert!(
        peer.remove_retained_finish_target(&saved, &CancellationToken::new())
            .is_err()
    );
    peer.set_running_terminal_paths(vec![path.join("child")]);
    assert!(clean().unwrap_err().contains("terminal"));
    peer.set_running_terminal_paths(vec![]);
    *dispatcher.availability.lock().unwrap() =
        Some(AgentDispatchAvailability::Failed("offline".into()));
    let unverified = clean().unwrap_err();
    assert!(
        unverified.contains("Could not verify whether Orca"),
        "{unverified}"
    );
    assert!(unverified.contains("try again") && !unverified.contains("offline"));
    assert!(path.is_dir());
    *dispatcher.availability.lock().unwrap() = Some(AgentDispatchAvailability::Available {
        executable: "fake".into(),
    });
    for (state, active) in [
        (AgentSessionState::Working, true),
        (AgentSessionState::Waiting, true),
        (AgentSessionState::Blocked, true),
        (AgentSessionState::Unknown("unexpected".into()), false),
    ] {
        *dispatcher.sessions.lock().unwrap() = vec![AgentSession {
            session_id: "running".into(),
            agent_id: "test".into(),
            state,
            worktree_id: None,
            updated_at: None,
            last_assistant_message: None,
        }];
        let reason = clean().unwrap_err();
        if active {
            assert!(
                reason.contains("An Orca session is still using"),
                "{reason}"
            );
            assert!(reason.contains("try again") && !reason.contains("verify"));
        } else {
            assert_eq!(reason, unverified);
        }
        assert!(path.is_dir());
        assert!(path.with_extension("revweave.json").is_file());
    }
    dispatcher.sessions.lock().unwrap().clear();
    for name in ["scratch.ignored", "untracked"] {
        let file = path.join(name);
        std::fs::write(&file, "do not delete").unwrap();
        assert!(clean().is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "do not delete");
        std::fs::remove_file(file).unwrap();
    }
    run_git(&main, &["worktree", "lock", path.to_str().unwrap()]);
    assert!(clean().is_err());
    run_git(&main, &["worktree", "unlock", path.to_str().unwrap()]);
    for flag in ["assume-unchanged", "skip-worktree"] {
        run_git(&path, &["update-index", &format!("--{flag}"), "base.txt"]);
        std::fs::write(path.join("base.txt"), "private edit").unwrap();
        assert!(clean().is_err(), "{flag}");
        assert_eq!(
            std::fs::read_to_string(path.join("base.txt")).unwrap(),
            "private edit"
        );
        std::fs::write(path.join("base.txt"), "base\n").unwrap();
        run_git(
            &path,
            &["update-index", &format!("--no-{flag}"), "base.txt"],
        );
    }
    let admin = PathBuf::from(git_stdout(&path, &["rev-parse", "--absolute-git-dir"]));
    let marker = admin.join("revweave-finish-id");
    let previous = std::fs::read(&marker).unwrap();
    std::fs::write(&marker, "new registration").unwrap();
    assert!(clean().is_err());
    std::fs::write(&marker, previous).unwrap();
    let (other, rx) = open(&path, dispatcher.clone());
    assert!(clean().unwrap_err().contains("tab"));
    drop(other);
    drop(rx);
    let timeout = Instant::now() + Duration::from_secs(3);
    while crate::store::finish_windows::check_temporary_occupancy(&path).is_err() {
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(10));
    }
    clean().unwrap();
    assert!(!path.exists());
    assert!(!path.with_extension("revweave.json").exists());
    assert!(clean().is_err());
    assert_eq!(
        git_stdout(&main, &["rev-parse", saved.branch()]),
        saved.head()
    );
}

#[test]
fn finish_temp_changed_tip_and_recreated_worktree_never_use_old_confirmation() {
    let (_dir, main, src) = setup_real_finish_fixture(false);
    let path = retained(&main, &src);
    let (store, _rx) = open(&main, Arc::new(FakeAgentDispatcher::unavailable()));
    let saved = read(&store, &path);
    run_git(&path, &["commit", "--allow-empty", "-m", "new work"]);
    let moved = read(&store, &path);
    assert!(moved.changed());
    for candidate in [&saved, &moved] {
        assert!(
            store
                .remove_retained_finish_target(candidate, &CancellationToken::new())
                .is_err()
        );
    }
    let tip = git_stdout(&path, &["rev-parse", "HEAD"]);
    assert_ne!(tip, saved.head());
    run_git(&main, &["worktree", "remove", path.to_str().unwrap()]);
    run_git(
        &main,
        &["worktree", "add", path.to_str().unwrap(), saved.branch()],
    );
    assert!(
        store
            .remove_retained_finish_target(&saved, &CancellationToken::new())
            .is_err()
    );
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), tip);
    run_git(&main, &["worktree", "remove", path.to_str().unwrap()]);
    std::fs::remove_file(path.with_extension("revweave.json")).unwrap();
}

#[test]
fn finish_temp_requires_original_records_and_branch_even_at_the_same_tip() {
    let (_dir, main, src) = setup_real_finish_fixture(false);
    let path = retained(&main, &src);
    let (store, _rx) = open(&main, Arc::new(FakeAgentDispatcher::unavailable()));
    let saved = read(&store, &path);
    let clean = || store.remove_retained_finish_target(&saved, &CancellationToken::new());
    let admin = PathBuf::from(git_stdout(&path, &["rev-parse", "--absolute-git-dir"]));
    for record in [
        path.with_extension("revweave.json"),
        admin.join("revweave-finish-id"),
    ] {
        let original = record.with_extension("test-backup");
        std::fs::rename(&record, &original).unwrap();
        // A valid directory name and a registered Git checkout do not prove ownership.
        assert!(candidate(&store, &path).is_none());
        assert!(clean().is_err());
        #[cfg(unix)]
        {
            // The bytes are identical, but neither record may be a symlink.
            std::os::unix::fs::symlink(&original, &record).unwrap();
            assert!(candidate(&store, &path).is_none());
            assert!(clean().is_err());
            std::fs::remove_file(&record).unwrap();
        }
        std::fs::rename(&original, &record).unwrap();
        assert!(path.join("base.txt").is_file());
    }
    run_git(&path, &["switch", "-c", "other-at-same-tip"]);
    assert_eq!(git_stdout(&path, &["rev-parse", "HEAD"]), saved.head());
    assert!(read(&store, &path).changed());
    assert!(clean().is_err());
    run_git(&path, &["switch", saved.branch()]);
    let refreshed = read(&store, &path);
    store
        .remove_retained_finish_target(&refreshed, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        git_stdout(&main, &["rev-parse", "other-at-same-tip"]),
        saved.head()
    );
    assert_eq!(
        git_stdout(&main, &["rev-parse", saved.branch()]),
        saved.head()
    );
}
