use super::*;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;

#[test]
fn recheck_refuses_a_replacement_merge_even_with_identical_conflict_files() {
    for switch_branch in [false, true] {
        let (_dir, main, source) = setup_real_finish_fixture(true);
        let agent = Arc::new(FakeAgentDispatcher::default());
        *agent.availability.lock().unwrap() = Some(AgentDispatchAvailability::Available {
            executable: "fixture".into(),
        });
        let (store, _events, run) = open_real_store_and_preview(
            &main,
            &source,
            FinishMode::MergeInto,
            false,
            false,
            agent.clone(),
        );
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            panic!("expected preview")
        };
        let send = |message| store.dispatch(Msg::WorktreeFinish(message));
        send(WorktreeFinishMsg::Confirm {
            run_id: run.id,
            fingerprint,
            running_terminal_paths: vec![],
        });
        let paused = wait_real_run(&store, |r| {
            matches!(r.sources[0].phase, ItemPhase::PausedConflict { .. })
        });
        let ItemPhase::PausedConflict {
            site,
            stops,
            before_head,
            ..
        } = &paused.sources[0].phase
        else {
            unreachable!()
        };
        let conflict = std::fs::read(main.join("base.txt")).unwrap();
        let expected_head = git_stdout(&main, &["rev-parse", "HEAD"]);
        let original_merge = git_stdout(&main, &["rev-parse", "MERGE_HEAD"]);
        run_git(&main, &["merge", "--abort"]);
        if switch_branch {
            run_git(&main, &["switch", "-c", "different-target"]);
        }
        // Use a different commit with the same tree, so every conflict stage
        // and the working file can match even though this is someone else's merge.
        let replacement = git_stdout(
            &main,
            &[
                "commit-tree",
                "feat^{tree}",
                "-p",
                "feat",
                "-m",
                "replacement",
            ],
        );
        assert_ne!(original_merge, replacement);
        let merge = gitcomet_core::test_support::git_fixture::git_command()
            .arg("-C")
            .arg(&main)
            .args(["merge", "--no-edit", &replacement])
            .output()
            .unwrap();
        assert_eq!(merge.status.code(), Some(1));
        std::fs::write(main.join("base.txt"), &conflict).unwrap();
        send(WorktreeFinishMsg::Recheck { run_id: run.id });
        let drift = wait_real_run(&store, |r| {
            matches!(
                r.sources[0].phase,
                ItemPhase::NeedsDecision {
                    drift: DriftKind::Unexpected { .. },
                    ..
                }
            )
        });
        assert!(matches!(drift.phase, RunPhase::Paused { .. }));
        let mut state = (*store.snapshot()).clone();
        let effects = step_reduce(
            &mut state,
            &mut RepositoryRuntimes::default(),
            &AtomicU64::new(100),
            Msg::WorktreeFinish(WorktreeFinishMsg::ResolveWithAi {
                run_id: run.id,
                item: 0,
                site: site.clone(),
                stops: *stops,
                before_head: before_head.clone(),
            }),
        );
        assert!(effects.is_empty());
        assert!(agent.launched_workspaces.lock().unwrap().is_empty());
        assert_eq!(git_stdout(&main, &["rev-parse", "HEAD"]), expected_head);
        assert_eq!(git_stdout(&main, &["rev-parse", "MERGE_HEAD"]), replacement);
        assert_eq!(std::fs::read(main.join("base.txt")).unwrap(), conflict);
    }
}

#[test]
fn resolve_with_ai_refuses_non_utf8_worktree_and_conflict_paths_before_agent_lookup() {
    let bad = PathBuf::from(OsString::from_vec(b"invalid-\xff".to_vec()));
    for bad_site in [false, true] {
        let (mut state, mut repos, ids, repo_id) =
            setup_state_with_repo(Path::new("/tmp/repo-main"));
        let (run_id, _) = preview_and_confirm_single(
            &mut state,
            &mut repos,
            &ids,
            repo_id,
            FinishMode::MergeInto,
            false,
            false,
        );
        let run = &mut state.worktree_finish_runs[0];
        run.phase = RunPhase::Paused { current: 0 };
        let mut snapshot = clean_snap("main", "target_0");
        snapshot.operation = FinishOperation::Merge;
        snapshot.unmerged.push(if bad_site {
            PathBuf::from("base.txt")
        } else {
            bad.clone()
        });
        let site = if bad_site {
            Path::new("/tmp").join(&bad)
        } else {
            PathBuf::from("/tmp/repo-main")
        };
        let before_head = cid("target_0");
        run.sources[0].phase = ItemPhase::PausedConflict {
            site: site.clone(),
            stops: 1,
            before_head: before_head.clone(),
            snapshot,
        };
        let effects = step_reduce(
            &mut state,
            &mut repos,
            &ids,
            Msg::WorktreeFinish(WorktreeFinishMsg::ResolveWithAi {
                run_id,
                item: 0,
                site,
                stops: 1,
                before_head,
            }),
        );
        assert!(effects.is_empty());
        let run = &state.worktree_finish_runs[0];
        assert!(matches!(
            run.sources[0].phase,
            ItemPhase::PausedConflict { .. }
        ));
        assert!(
            run.agent_dispatch
                .last_error
                .as_deref()
                .is_some_and(|msg| msg.contains("UTF-8"))
        );
    }
}
