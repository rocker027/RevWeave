use super::*;

#[cfg(unix)]
#[test]
fn resolve_with_ai_launches_preferred_chat_at_conflict_site_and_git_verifies_resolution() {
    use crate::store::orca_dispatcher::OrcaCliDispatcher;
    use std::os::unix::fs::PermissionsExt as _;

    for (mode, squash) in [
        (FinishMode::MergeInto, false),
        (FinishMode::RebaseOnto, false),
        (FinishMode::MergeInto, true),
    ] {
        let (dir, main, src) = setup_real_finish_fixture(true);
        let cli = dir.path().join("orca-fixture");
        std::fs::write(&cli, r#"#!/bin/sh
case " $* " in *" --environment local "*) ;; *) exit 2;; esac
case "$2" in
  list) test ! -f "$0.launched" && echo '{"ok":true,"result":[]}' || echo '{"ok":true,"result":[{"sessionId":"selected","state":"done"}]}';;
  installed) cat "$0.installed";;
  launch) printf '%s\n' "$@" >> "$0.launched"; echo '{"ok":true,"result":{"sessionId":"selected"}}';;
  *) exit 1;;
esac
"#).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let agent = OrcaCliDispatcher::with_executable(cli.clone());
        let (store, _events, run) =
            open_real_store_and_preview(&main, &src, mode, squash, false, Arc::new(agent));
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            panic!("expected preview")
        };
        let dispatch = |message| store.dispatch(Msg::WorktreeFinish(message));
        dispatch(WorktreeFinishMsg::Confirm {
            run_id: run.id,
            fingerprint,
            running_terminal_paths: Vec::new(),
        });
        let conflict = wait_real_run(&store, |r| {
            matches!(r.sources[0].phase, ItemPhase::PausedConflict { .. })
        });
        let site = conflict.sources[0].phase.conflict_site().unwrap();
        let ItemPhase::PausedConflict {
            before_head, stops, ..
        } = &conflict.sources[0].phase
        else {
            unreachable!()
        };
        let start = || {
            dispatch(WorktreeFinishMsg::ResolveWithAi {
                run_id: run.id,
                item: 0,
                site: site.to_owned(),
                stops: *stops,
                before_head: before_head.clone(),
            })
        };
        let installed = cli.with_extension("installed");
        let launched = cli.with_extension("launched");

        std::fs::write(&installed, r#"{"ok":true,"result":[]}"#).unwrap();
        start();
        let empty = wait_real_run(&store, |r| {
            r.agent_dispatch
                .last_error
                .as_deref()
                .is_some_and(|s| s.contains("No Orca agent"))
        });
        assert!(!empty.sources[0].agent_receipt_unknown);
        assert!(!launched.exists());

        std::fs::write(
            &installed,
            r#"{"ok":true,"result":[{"id":"first"},{"id":"preferred","default":true}]}"#,
        )
        .unwrap();
        let conflict_path = site.join("base.txt");
        let initial = std::fs::read(&conflict_path).unwrap();
        std::fs::write(&conflict_path, b"edited since pause\n").unwrap();
        start();
        let stale = wait_real_run(&store, |r| {
            r.agent_dispatch
                .last_error
                .as_deref()
                .is_some_and(|s| s.contains("Recheck Git"))
        });
        assert!(!stale.sources[0].agent_receipt_unknown);
        assert!(!launched.exists());
        std::fs::write(&conflict_path, initial).unwrap();

        start();
        start();
        let launched_run = wait_real_run(&store, |r| {
            matches!(r.sources[0].phase, ItemPhase::AgentDispatched { .. })
        });
        assert!(
            matches!(&launched_run.sources[0].phase, ItemPhase::AgentDispatched { agent_id, session_id:Some(id), .. } if agent_id == "preferred" && id == "selected")
        );
        let args = std::fs::read_to_string(launched).unwrap();
        assert_eq!(args.lines().filter(|arg| *arg == "launch").count(), 1);
        assert!(args.contains("--surface\nchat\n"));
        assert!(args.contains("--environment\nlocal\n"));
        assert!(args.contains("--agent\npreferred\n"));
        assert!(args.contains(&format!("--worktree\npath:{}\n", site.display())));
        assert!(args.contains("- \"base.txt\"\n"));
        assert!(args.contains("git --literal-pathspecs add --"));

        if mode == FinishMode::RebaseOnto {
            dispatch(WorktreeFinishMsg::PollAgent { run_id: run.id });
            let unresolved = wait_real_run(&store, |r| {
                matches!(r.sources[0].phase, ItemPhase::PausedConflict { .. })
            });
            assert_eq!(unresolved.phase, RunPhase::Paused { current: 0 });
        }
        std::fs::write(&conflict_path, b"resolved\n").unwrap();
        run_git(site, &["add", "--", "base.txt"]);
        dispatch(if mode == FinishMode::MergeInto {
            WorktreeFinishMsg::PollAgent { run_id: run.id }
        } else {
            WorktreeFinishMsg::Recheck { run_id: run.id }
        });
        let reviewed = wait_real_run(&store, |r| {
            matches!(r.sources[0].phase, ItemPhase::AwaitingReview { .. })
        });
        assert_eq!(reviewed.phase, RunPhase::Paused { current: 0 });
    }
}

#[test]
fn recheck_requires_the_original_rebase_stop_and_squash_message() {
    for (mode, squash) in [
        (FinishMode::MergeInto, true),
        (FinishMode::RebaseOnto, false),
    ] {
        let (_dir, main, src) = setup_real_finish_fixture(true);
        let (store, _events, run) = open_real_store_and_preview(
            &main,
            &src,
            mode,
            squash,
            false,
            Arc::new(FakeAgentDispatcher::unavailable()),
        );
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            panic!("expected preview")
        };
        store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Confirm {
            run_id: run.id,
            fingerprint,
            running_terminal_paths: Vec::new(),
        }));
        let paused = wait_real_run(&store, |r| {
            matches!(r.sources[0].phase, ItemPhase::PausedConflict { .. })
        });
        let site = paused.sources[0].phase.conflict_site().unwrap();
        let git_dir = PathBuf::from(git_stdout(site, &["rev-parse", "--absolute-git-dir"]));
        let ancestor = git_stdout(site, &["rev-parse", "HEAD^"]);
        let metadata = if squash {
            vec![("SQUASH_MSG", "A different squash".to_owned())]
        } else {
            vec![
                ("rebase-merge/head-name", "refs/heads/unrelated".to_owned()),
                ("rebase-merge/orig-head", ancestor.clone()),
                ("rebase-merge/onto", ancestor.clone()),
                ("rebase-merge/stopped-sha", ancestor.clone()),
            ]
        };
        for (path, changed) in metadata {
            let path = git_dir.join(path);
            let original = std::fs::read(&path).unwrap();
            std::fs::write(&path, changed.as_bytes()).unwrap();
            store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck {
                run_id: run.id,
            }));
            let drift = wait_real_run(&store, |r| {
                matches!(
                    r.sources[0].phase,
                    ItemPhase::NeedsDecision {
                        drift: DriftKind::Unexpected { .. },
                        ..
                    }
                )
            });
            assert_eq!(
                drift.sources[0].conflict_stop,
                paused.sources[0].conflict_stop
            );
            std::fs::write(&path, original).unwrap();
            store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck {
                run_id: run.id,
            }));
            wait_real_run(&store, |r| {
                matches!(r.sources[0].phase, ItemPhase::PausedConflict { .. })
            });
        }
    }
}

#[test]
fn resolve_with_ai_ignores_a_stale_selection_and_unknown_launch_receipt() {
    let (mut state, mut repos, ids, repo_id) = setup_state_with_repo(Path::new("/tmp/repo-main"));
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
    snapshot.has_merge_head = true;
    snapshot.conflict_stop = Some(gitcomet_core::worktree_finish::FinishConflictStop {
        head: cid("target_0"),
        operation: gitcomet_core::worktree_finish::ConflictOperation::Merge {
            source: cid("src_a_1"),
        },
    });
    run.sources[0].conflict_stop = snapshot.conflict_stop.clone();
    snapshot.unmerged.push("file".into());
    let paused = ItemPhase::PausedConflict {
        site: "/tmp/repo-main".into(),
        stops: 1,
        before_head: cid("target_0"),
        snapshot,
    };
    run.sources[0].phase = paused.clone();
    let mut reduce = |state: &mut AppState, msg| step_reduce(state, &mut repos, &ids, msg);
    let click = |item, stops| {
        Msg::WorktreeFinish(WorktreeFinishMsg::ResolveWithAi {
            run_id,
            item,
            site: "/tmp/repo-main".into(),
            stops,
            before_head: cid("target_0"),
        })
    };
    let start = || click(0, 1);
    assert!(reduce(&mut state, click(1, 1)).is_empty());
    assert!(reduce(&mut state, click(0, 2)).is_empty());
    if let ItemPhase::PausedConflict { snapshot, .. } =
        &mut state.worktree_finish_runs[0].sources[0].phase
    {
        snapshot.dirty_entries = None;
    }
    assert!(reduce(&mut state, start()).is_empty());
    assert!(
        state.worktree_finish_runs[0]
            .agent_dispatch
            .last_error
            .as_deref()
            .unwrap()
            .contains("Cannot verify")
    );
    state.worktree_finish_runs[0].sources[0].phase = paused.clone();
    let requests = reduce(&mut state, start());
    let [
        Effect::WorktreeFinish(WorktreeFinishEffect::LoadAgents {
            select_for: Some(key),
            ..
        }),
    ] = requests.as_slice()
    else {
        panic!("expected correlated lookup")
    };
    assert!(reduce(&mut state, start()).is_empty());
    let loaded = |key| {
        Msg::Internal(InternalMsg::WorktreeFinish(Box::new(
            WorktreeFinishInternalMsg::AgentsLoaded {
                run_id,
                select_for: Some(key),
                availability: AgentDispatchAvailability::Available {
                    executable: "fixture".into(),
                },
                agents: Ok(vec![InstalledAgent {
                    id: "first".into(),
                    name: "First".into(),
                    is_default: false,
                }]),
            },
        )))
    };
    assert!(reduce(&mut state, loaded((0, key.1 + 1))).is_empty());
    assert!(
        matches!(reduce(&mut state, loaded(*key)).as_slice(), [Effect::WorktreeFinish(WorktreeFinishEffect::LaunchAgent { agent_id, chat_guard:Some(_), .. })] if agent_id == "first")
    );
    assert!(reduce(&mut state, loaded(*key)).is_empty());
    state.worktree_finish_runs[0].sources[0].phase = paused;
    state.worktree_finish_runs[0].sources[0].agent_receipt_unknown = true;
    assert!(reduce(&mut state, start()).is_empty());
}

#[cfg(unix)]
mod site_identity;
