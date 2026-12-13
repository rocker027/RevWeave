use super::*;

fn batch_fixture() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    let (dir, root, primary) = primary_repo();
    commit_sync_file(&primary, b"original\n");
    let mut sources = Vec::new();
    for (branch, text) in [
        ("feature-z", "same\n"),
        ("feature-a", "second\n"),
        ("feature-c", "same\n"),
    ] {
        git(
            &primary,
            &["worktree", "add", "-qb", branch, &format!("../{branch}")],
        );
        let source = root.join(branch);
        commit_sync_file(&source, text.as_bytes());
        sources.push(source);
    }
    (dir, primary, sources)
}

fn open_batch<'a>(
    cx: &'a mut gpui::TestAppContext,
    primary: &Path,
    sources: &[PathBuf],
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, view, cx) = open_repository_window(cx, primary);
    cx.simulate_resize(gpui::size(px(1520.), px(1040.)));
    let repo_id = store.snapshot().active_repo.unwrap();
    store.dispatch(Msg::LoadWorktrees { repo_id });
    store.dispatch(Msg::RefreshBranches { repo_id });
    pump_until(cx, "sources and branches loaded", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let repo = view.read(app).active_repo().unwrap();
            repo.worktrees
                .ready()
                .is_some_and(|w| w.len() == sources.len() + 1)
                && repo.branches.ready().is_some()
        })
    });
    cx.update(|window, app| {
        view.update(app, |root, cx| {
            root.open_popover_centered(
                PopoverKind::worktree(
                    repo_id,
                    WorktreePopoverKind::FinishSetup {
                        preselected: sources.to_vec(),
                        target: Some("main".into()),
                        mode: None,
                    },
                ),
                window,
                cx,
            );
        });
    });
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    (store, view, cx)
}

// The usual simulate_click drains the executor after each event. Dispatch
// directly so Cancel and a new request can run before the old worker returns.
fn click_before_jobs(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let position = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector}"))
        .center();
    let modifiers = gpui::Modifiers::default();
    let button = gpui::MouseButton::Left;
    for event in [
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position,
            modifiers,
            pressed_button: None,
        }),
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            modifiers,
            button,
            click_count: 1,
            first_mouse: false,
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            position,
            modifiers,
            button,
            click_count: 1,
        }),
    ] {
        cx.update(|window, app| {
            let _ = window.dispatch_event(event, app);
        });
    }
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
}

#[gpui::test]
fn worktree_finish_cancels_pending_simulations_before_retry_reordering_and_close(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, primary, sources) = batch_fixture();
    let refs = git(&primary, &["show-ref"]);
    let (store, view, cx) = open_batch(cx, &primary, &sources);
    wait_for_sync_control("finish_sequence_start", cx, &view);
    click_before_jobs(cx, "finish_sequence_start");
    click_before_jobs(cx, "finish_sequence_cancel");
    assert!(shows(cx, "finish_sequence_start"));
    click_before_jobs(cx, "finish_sequence_start");
    click_before_jobs(cx, "worktree_finish_src_down_1");
    wait_for_sync_control("finish_sequence_start", cx, &view);
    assert!(!shows(cx, "finish_sequence_again"));
    assert!(!shows(cx, "finish_sequence_stale"));
    click_before_jobs(cx, "finish_sequence_start");
    click_before_jobs(cx, "worktree_finish_setup_cancel");
    cx.run_until_parked();
    test_support::redraw(cx);
    assert!(!shows(cx, "finish_sequence_again"));
    assert!(!shows(cx, "worktree_finish_confirm_go"));
    assert!(
        store
            .snapshot()
            .worktree_finish_runs
            .iter()
            .all(|r| r.is_initial_draft())
    );
    assert_eq!(refs, git(&primary, &["show-ref"]));
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
}

#[gpui::test]
fn worktree_finish_simulates_selected_order_and_stops_at_the_first_conflict(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, primary, sources) = batch_fixture();
    // Identical edits made in the same second can have the same commit ID.
    // Give the third edit its own subject, keeping it a sibling, not a descendant.
    git(&sources[2], &["commit", "--amend", "-qm", "separate tip"]);
    assert_eq!(
        git(
            &primary,
            &[
                "rev-list",
                "--left-right",
                "--count",
                "feature-z...feature-c"
            ]
        ),
        b"1\t1\n"
    );
    let refs = git(&primary, &["show-ref"]);
    let (store, view, cx) = open_batch(cx, &primary, &sources);
    wait_for_sync_control("finish_sequence_start", cx, &view);
    assert!(!shows(cx, "finish_sequence_ff_0"));
    click(cx, "finish_sequence_start");
    wait_for_sync_control("finish_sequence_again", cx, &view);
    for key in [
        "finish_sequence_ff_0",
        "finish_sequence_conflict_1",
        "finish_sequence_path_0",
        "finish_sequence_skipped_2",
    ] {
        assert!(shows(cx, key), "{key}");
    }
    assert!(
        store
            .snapshot()
            .worktree_finish_runs
            .last()
            .unwrap()
            .can_confirm()
    );

    click(cx, "worktree_finish_src_inspect_2");
    click(cx, "worktree_finish_src_down_2");
    wait_for_sync_control("finish_sequence_start", cx, &view);
    assert!(!shows(cx, "finish_sequence_conflict_1"));
    click(cx, "finish_sequence_start");
    wait_for_sync_control("finish_sequence_again", cx, &view);
    for key in [
        "finish_sequence_ff_0",
        "finish_sequence_merge_1",
        "finish_sequence_conflict_2",
        "finish_sequence_path_0",
    ] {
        assert!(shows(cx, key), "{key}");
    }
    assert!(!shows(cx, "finish_sequence_skipped_2"));
    assert_eq!(refs, git(&primary, &["show-ref"]));
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
    assert!(
        store
            .snapshot()
            .worktree_finish_runs
            .last()
            .unwrap()
            .can_confirm()
    );

    // A repeat request re-reads all source refs and the target, not just the
    // displayed branch, and offers a fresh independent preview on drift.
    git(
        &sources[2],
        &["commit", "--allow-empty", "-qm", "move a source"],
    );
    click(cx, "finish_sequence_again");
    wait_for_sync_control("finish_sequence_stale", cx, &view);
    assert!(!shows(cx, "finish_sequence_ff_0"));
    click(cx, "finish_sequence_refresh");
    wait_for_sync_control("finish_sequence_start", cx, &view);
    git(&primary, &["commit", "--allow-empty", "-qm", "move target"]);
    click(cx, "finish_sequence_start");
    wait_for_sync_control("finish_sequence_stale", cx, &view);
    assert!(!shows(cx, "finish_sequence_conflict_2"));
    assert!(!primary.join(".git/MERGE_HEAD").exists());
}

#[gpui::test]
fn worktree_finish_sequence_is_unavailable_for_squash_or_rebase(cx: &mut gpui::TestAppContext) {
    let (_dir, primary, sources) = batch_fixture();
    let refs = git(&primary, &["show-ref"]);
    let (_store, view, cx) = open_batch(cx, &primary, &sources);
    wait_for_sync_control("finish_sequence_start", cx, &view);
    click(cx, "worktree_finish_src_squash_1");
    wait_for_sync_control("finish_sequence_unsupported", cx, &view);
    assert!(!shows(cx, "finish_sequence_start"));
    click(cx, "worktree_finish_src_squash_1");
    wait_for_sync_control("finish_sequence_start", cx, &view);
    click(cx, "worktree_finish_mode_rebase");
    wait_for_sync_control("finish_sequence_unsupported", cx, &view);
    assert!(!shows(cx, "finish_sequence_start"));
    click(cx, "worktree_finish_mode_merge");
    wait_for_sync_control("finish_sequence_start", cx, &view);
    assert_eq!(refs, git(&primary, &["show-ref"]));
}

#[gpui::test]
fn worktree_finish_shared_paths_select_tips_inspect_return_and_reject_moved_sources(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, primary, sources) = batch_fixture();
    let refs = git(&primary, &["show-ref"]);
    let (store, view, cx) = open_batch(cx, &primary, &sources);
    let inspect = |cx: &mut gpui::VisualTestContext| {
        click(cx, "finish_shared_toggle");
        click(cx, "finish_shared_path_0");
        assert!(shows(cx, "finish_shared_source_2"));
        assert!(shows(cx, "finish_compare_0_1"));
        assert!(!shows(cx, "finish_compare_1_2"));
    };
    inspect(cx);
    click(cx, "finish_shared_side_1_2");
    assert!(shows(cx, "finish_compare_0_2"));
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_same", cx, &view);
    click(cx, "finish_shared_back");
    click(cx, "finish_shared_side_1_1");
    click(cx, "finish_shared_side_0_1");
    assert!(shows(cx, "finish_compare_1_0"));
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_diff", cx, &view);
    assert!(
        store.snapshot().repos[0]
            .history_state
            .range_selection
            .is_none()
    );
    click(cx, "finish_shared_full");
    wait_for_sync_control("finish_comparison_return", cx, &view);
    pump_until(cx, "full pinned comparison", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos[0]
            .history_state
            .range_selection
            .as_ref()
            .is_some_and(|r| {
                r.from_label == "feature-a" && r.to_label == "feature-z" && r.base.is_some()
            })
    });
    click(cx, "finish_comparison_return");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(
            draft
                .selected_requests()
                .into_iter()
                .map(|s| s.path)
                .collect::<Vec<_>>(),
            sources
        );
    });
    assert_eq!(refs, git(&primary, &["show-ref"]));
    inspect(cx);
    git(&sources[0], &["commit", "--allow-empty", "-qm", "move tip"]);
    click(cx, "finish_compare_0_1");
    wait_for_sync_control("finish_shared_stale", cx, &view);
    assert!(!shows(cx, "finish_shared_full"));
    click(cx, "finish_shared_reload");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    inspect(cx);
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_diff", cx, &view);
    cx.update(|window, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(
            finish.focus.contains_focused(window, app),
            "preview lost focus"
        );
    });
    cx.simulate_keystrokes("escape");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    assert!(!shows(cx, "finish_shared_diff"));
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
}
