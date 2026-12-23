use super::*;

// Keep the renderer one snapshot behind, as when another key arrives
// before the next display update. The store barrier only observes the result.
fn file_burst_key(cx: &mut gpui::VisualTestContext, view: &View, key: &str, expected: &str) {
    cx.simulate_keystrokes(key);
    draw_and_drain_test_window(cx);
    crate::view::test_support::drain_store_worker(view, cx);
    assert_eq!(
        active_worktree_diff_target_path(cx, view).as_deref(),
        Some(Path::new("a.rs")),
        "the fixture must still show the first file"
    );
    assert_eq!(
        preview(cx, view),
        Some(DiffTarget::working_tree(
            expected.into(),
            DiffArea::Unstaged
        )),
        "wrong file after {key}"
    );
}

#[gpui::test]
fn file_burst_stage_button_then_space_submits_once(cx: &mut gpui::TestAppContext) {
    check_button_burst(cx, "space");
}

#[gpui::test]
fn file_burst_stage_button_then_discard_waits_for_the_new_area(cx: &mut gpui::TestAppContext) {
    check_button_burst(cx, "ctrl-u");
}

fn check_button_burst(cx: &mut gpui::TestAppContext, key: &str) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    let start = crate::view::test_support::repo_ops_rev(&view, cx, REPO);
    let button = cx
        .debug_bounds("diff_bar_stage")
        .expect("the open file's Stage button");
    cx.simulate_click(button.center(), gpui::Modifiers::default());
    crate::view::test_support::drain_store_worker(&view, cx);
    assert!(cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .read(app)
            .stage_file_transfer
            .is_some()
    }));
    cx.simulate_keystrokes(key);
    crate::view::test_support::drain_store_worker(&view, cx);
    let popup = cx.update(|_, app| crate::view::test_support::popover_kind(view.read(app), app));
    assert!(popup.is_none(), "unexpected dialog after {key}: {popup:?}");
    let snapshot = cx.update(|_, app| view.read(app).store.snapshot());
    let repo = &snapshot.repos[0];
    assert_eq!(
        repo.ops_rev - start + u64::from(repo.local_actions_in_flight),
        2
    );
    assert_eq!(
        preview(cx, &view),
        Some(DiffTarget::working_tree("a.rs".into(), DiffArea::Unstaged))
    );
}

#[gpui::test]
fn file_burst_steps_from_the_requested_file(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    file_burst_key(cx, &view, "f4", "b.rs");
    file_burst_key(cx, &view, "f4", "c.rs");
    sync_store_snapshot(cx, &view);
    cx.simulate_keystrokes("f1");
    wait_until_store_diff_target_path(cx, &view, Path::new("b.rs"));
}

#[gpui::test]
fn file_burst_can_reverse_before_the_snapshot_arrives(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    file_burst_key(cx, &view, "f4", "b.rs");
    file_burst_key(cx, &view, "f1", "a.rs");
    file_burst_key(cx, &view, "f1", "a.rs");
    check_space_skipped(cx, &view, false);
    file_burst_key(cx, &view, "f4", "b.rs");
}

#[gpui::test]
fn file_burst_list_steps_preserve_the_list_focus(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_changes(cx, &view);
    file_burst_key(cx, &view, "down", "b.rs");
    file_burst_key(cx, &view, "down", "c.rs");
    file_burst_key(cx, &view, "up", "b.rs");
    cx.update(|window, app| {
        let pane = view.read(app).details_pane.read(app);
        assert!(
            pane.status_section_focus_handle(StatusSection::CombinedUnstaged)
                .is_focused(window)
        );
    });
}

#[gpui::test]
fn file_burst_never_stages_the_previous_preview(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    file_burst_key(cx, &view, "f4", "b.rs");
    check_space_skipped(cx, &view, false);
}

#[gpui::test]
fn file_burst_never_stages_the_previous_list_row(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_changes(cx, &view);
    file_burst_key(cx, &view, "down", "b.rs");
    check_space_skipped(cx, &view, false);
}

#[gpui::test]
fn file_burst_list_can_reverse_and_continue_after_a_skipped_action(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_changes(cx, &view);
    file_burst_key(cx, &view, "down", "b.rs");
    check_space_skipped(cx, &view, false);
    file_burst_key(cx, &view, "up", "a.rs");
    file_burst_key(cx, &view, "down", "b.rs");
    file_burst_key(cx, &view, "end", "new/b.rs");
    file_burst_key(cx, &view, "down", "new/b.rs");
    file_burst_key(cx, &view, "home", "a.rs");
}

#[gpui::test]
fn file_burst_intermediate_snapshot_does_not_release_the_last_request(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    file_burst_key(cx, &view, "f4", "b.rs");
    let intermediate = cx.update(|_, app| view.read(app).store.snapshot());
    file_burst_key(cx, &view, "f4", "c.rs");
    // Deliver only B to the panes. The worker has already selected C.
    cx.update(|_, app| {
        view.update(app, |root, cx| push_test_state(root, intermediate, cx));
    });
    draw_and_drain_test_window(cx);
    assert_eq!(
        active_worktree_diff_target_path(cx, &view).as_deref(),
        Some(Path::new("b.rs"))
    );
    check_space_skipped(cx, &view, false);
    cx.simulate_keystrokes("f1");
    draw_and_drain_test_window(cx);
    crate::view::test_support::drain_store_worker(&view, cx);
    assert_eq!(
        preview(cx, &view),
        Some(DiffTarget::working_tree("b.rs".into(), DiffArea::Unstaged))
    );
    sync_store_snapshot(cx, &view);
    cx.update(|_, app| {
        let root = view.read(app);
        let renderer = root.diff_renderer.read(app);
        assert!(
            renderer
                .file_navigation
                .pending(renderer.active_repo().unwrap())
                .is_none()
        );
        let details = root.details_pane.read(app);
        assert!(
            details
                .file_navigation
                .pending(details.active_repo().unwrap())
                .is_none()
        );
    });
}

#[gpui::test]
fn file_burst_does_not_submit_or_ask_to_discard_a_stale_file(cx: &mut gpui::TestAppContext) {
    for from_list in [false, true] {
        for staged in [false, true] {
            let (view, cx) = fixture(cx);
            let (section, next) = if staged {
                let mut repo = status_repo();
                repo.diff_state.diff_target = Some(DiffTarget::working_tree(
                    "staged/a.rs".into(),
                    DiffArea::Staged,
                ));
                repo.diff_state.diff_target_rev += 1;
                apply_state(cx, &view, app_state_with_active_repo(repo));
                (StatusSection::Staged, "staged/b.rs")
            } else {
                (StatusSection::CombinedUnstaged, "b.rs")
            };
            if from_list {
                cx.update(|window, app| {
                    view.read(app).details_pane.clone().update(app, |pane, cx| {
                        pane.focus_status_section(section, window, cx);
                    });
                });
            } else {
                focus_diff_panel(cx, &view);
            }
            let before = crate::view::test_support::repo_ops_rev(&view, cx, REPO);
            cx.simulate_keystrokes(if from_list { "down" } else { "f4" });
            draw_and_drain_test_window(cx);
            crate::view::test_support::drain_store_worker(&view, cx);
            let pending = Some(DiffTarget::working_tree(next.into(), section.diff_area()));
            assert_eq!(preview(cx, &view), pending);
            for key in ["ctrl-s", "ctrl-u", "space"] {
                cx.simulate_keystrokes(key);
                draw_and_drain_test_window(cx);
                crate::view::test_support::drain_store_worker(&view, cx);
                let popover = cx
                    .update(|_, app| crate::view::test_support::popover_kind(view.read(app), app));
                assert!(
                    popover.is_none(),
                    "wrong dialog for {key} in {section:?}: {popover:?}"
                );
                assert_eq!(preview(cx, &view), pending);
                assert_eq!(
                    crate::view::test_support::repo_ops_rev(&view, cx, REPO),
                    before
                );
            }
        }
    }
}

#[gpui::test]
fn file_burst_uses_the_clicked_file_for_the_next_step(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        1,
        gpui::Modifiers::default(),
    );
    crate::view::test_support::drain_store_worker(&view, cx);
    assert_eq!(
        preview(cx, &view),
        Some(DiffTarget::working_tree("b.rs".into(), DiffArea::Unstaged))
    );
    file_burst_key(cx, &view, "down", "c.rs");
    file_burst_key(cx, &view, "up", "b.rs");
}

#[gpui::test]
fn file_burst_cannot_carry_a_cursor_into_a_reopened_repository(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    file_burst_key(cx, &view, "f4", "b.rs");
    apply_state(cx, &view, app_state_with_active_repo(status_repo()));
    file_burst_key(cx, &view, "f4", "b.rs");
}

#[gpui::test]
fn file_burst_follows_commit_and_comparison_files(cx: &mut gpui::TestAppContext) {
    for range in [false, true] {
        let (view, cx) = fixture(cx);
        let tip = CommitId("aabbccddeeff0011".into());
        let base = CommitId("1100ffeeddccbbaa".into());
        let mut repo = shortcut_fixture_repo(REPO, Path::new("/tmp/status-selection"), &tip);
        let files: Vec<_> = ["a.rs", "b.rs", "c.rs"]
            .into_iter()
            .map(|path| CommitFileChange::new(path.into(), FileStatusKind::Modified))
            .collect();
        let target = |path: &str| {
            if range {
                DiffTarget::commit_range(base.clone(), Some(tip.clone()), Some(path.into()))
            } else {
                DiffTarget::commit(tip.clone(), path.into())
            }
        };
        if range {
            repo.history_state.range_selection = Some(gitcomet_state::model::RangeSelection::new(
                base.clone(),
                Some(tip.clone()),
                "base".into(),
                "tip".into(),
            ));
            repo.history_state.range_files = Loadable::Ready(Arc::new(files));
            repo.history_state.range_files_rev += 1;
        } else {
            repo.history_state.selected_commit = Some(tip.clone());
            repo.history_state.commit_details = Loadable::Ready(Arc::new(CommitDetails {
                id: tip.clone(),
                message: "subject".into(),
                author_name: String::new(),
                author_email: String::new(),
                authored_at_unix: 0,
                committed_at: "2026-04-14 12:00:00 +0300".into(),
                committed_at_unix: 0,
                parent_ids: vec![],
                files,
            }));
        }
        repo.diff_state.diff_target = Some(target("a.rs"));
        apply_state(cx, &view, app_state_with_active_repo(repo));
        focus_diff_panel(cx, &view);
        for (key, path) in [
            ("f4", "b.rs"),
            ("f4", "c.rs"),
            ("f4", "c.rs"),
            ("f1", "b.rs"),
            ("f1", "a.rs"),
        ] {
            cx.simulate_keystrokes(key);
            draw_and_drain_test_window(cx);
            crate::view::test_support::drain_store_worker(&view, cx);
            assert_eq!(
                preview(cx, &view),
                Some(target(path)),
                "after {key} range={range}"
            );
        }
    }
}

#[gpui::test]
fn file_burst_cannot_apply_a_shortcut_to_the_tab_being_left(cx: &mut gpui::TestAppContext) {
    for from_list in [false, true] {
        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            window.activate();
            crate::view::GitCometView::new(store.clone(), events, None, window, cx)
        });
        cx.update(|_, app| crate::app::install_app_shortcuts_for_test(app, Arc::new(TestBackend)));
        let other_id = RepoId(732);
        let other = simple_worktree_repo(
            other_id,
            Path::new("/tmp/second-status-repository"),
            &CommitId("7327327327327327".into()),
            &["a.rs".into()],
            Path::new("a.rs"),
        );
        let mut state = app_state_with_active_repo(status_repo());
        Arc::make_mut(&mut state).repos.push(other);
        apply_state(cx, &view, state);
        if from_list {
            focus_changes(cx, &view);
        } else {
            focus_diff_panel(cx, &view);
        }
        cx.simulate_keystrokes("secondary-2");
        crate::view::test_support::drain_store_worker(&view, cx);
        assert_eq!(store.snapshot().active_repo, Some(other_id));
        assert_eq!(
            cx.update(|_, app| view.read(app).active_repo_id()),
            Some(REPO)
        );
        let other_ops = crate::view::test_support::repo_ops_rev(&view, cx, other_id);
        check_space_skipped(cx, &view, false);
        assert_eq!(
            crate::view::test_support::repo_ops_rev(&view, cx, other_id),
            other_ops
        );
        let switching = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, app| {
                let root = view.read(app);
                root.file_navigation.switching_tabs(&root.state)
            })
        };
        assert!(switching(cx));
        // A second press on the now active tab is a no-op in the worker,
        // but the first selection hasn't yet appeared on screen.
        cx.simulate_keystrokes("secondary-2");
        crate::view::test_support::drain_store_worker(&view, cx);
        assert!(switching(cx));
        sync_store_snapshot(cx, &view);
        assert!(!switching(cx));
        assert_eq!(
            cx.update(|_, app| view.read(app).active_repo_id()),
            Some(other_id)
        );
    }
}
