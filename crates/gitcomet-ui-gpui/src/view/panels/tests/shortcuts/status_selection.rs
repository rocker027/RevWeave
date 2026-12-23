use super::*;

const REPO: RepoId = RepoId(731);
type View = gpui::Entity<crate::view::GitCometView>;

fn status_repo() -> RepoState {
    let mut repo = simple_worktree_repo(
        REPO,
        Path::new("/tmp/status-selection"),
        &CommitId("7317317317317317".into()),
        &["a.rs".into(), "b.rs".into(), "c.rs".into()],
        Path::new("a.rs"),
    );
    let file = |path: &str, kind| gitcomet_core::domain::FileStatus {
        path: path.into(),
        kind,
        conflict: None,
    };
    repo.worktree_status = Loadable::Ready(Arc::new(vec![
        file("a.rs", FileStatusKind::Modified),
        file("b.rs", FileStatusKind::Modified),
        file("c.rs", FileStatusKind::Modified),
        file("new/a.rs", FileStatusKind::Untracked),
        file("new/b.rs", FileStatusKind::Untracked),
    ]));
    repo.staged_status = Loadable::Ready(Arc::new(vec![
        file("staged/a.rs", FileStatusKind::Modified),
        file("staged/b.rs", FileStatusKind::Modified),
    ]));
    repo.worktree_status_rev = 1;
    repo.staged_status_rev = 1;
    repo
}

fn fixture(cx: &mut gpui::TestAppContext) -> (View, &mut gpui::VisualTestContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::view::GitCometView::new(store, events, None, window, cx)
    });
    apply_state(cx, &view, app_state_with_active_repo(status_repo()));
    cx.update(|_window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.set_file_list_layout(crate::view::FileListLayout::Flat, cx);
        });
    });
    bind_app_keys_and_global_diff_fallback_for_test(cx);
    cx.update(|_window, app| crate::app::bind_text_input_keys_for_test(app));
    draw_and_drain_test_window(cx);
    (view, cx)
}

fn click(cx: &mut gpui::VisualTestContext, selector: String, modifiers: gpui::Modifiers) {
    let header = selector.ends_with("_header");
    let bounds = cx
        .debug_bounds(Box::leak(selector.into_boxed_str()))
        .expect("rendered target");
    // Header padding avoids both the pane resize edge and the title's dropdown;
    // rows avoid the trailing action.
    cx.simulate_click(
        gpui::point(
            bounds.left()
                + if header {
                    px(6.0)
                } else {
                    px(40.0).min(bounds.size.width * 0.5)
                },
            bounds.center().y,
        ),
        modifiers,
    );
    draw_and_drain_test_window(cx);
}

fn click_row(
    cx: &mut gpui::VisualTestContext,
    section: StatusSection,
    ix: usize,
    modifiers: gpui::Modifiers,
) {
    click(
        cx,
        format!("status_row_{}_{}_{ix}", REPO.0, section.id_label()),
        modifiers,
    );
}

fn selected(
    cx: &mut gpui::VisualTestContext,
    view: &View,
    area: DiffArea,
) -> Vec<std::path::PathBuf> {
    cx.update(|_window, app| {
        view.read(app)
            .details_pane
            .read(app)
            .status_selected_paths_for_area(REPO, area)
            .to_vec()
    })
}

fn preview(cx: &mut gpui::VisualTestContext, view: &View) -> Option<DiffTarget> {
    cx.update(|_window, app| {
        view.read(app).store.snapshot().repos[0]
            .diff_state
            .diff_target
            .clone()
    })
}

#[gpui::test]
fn status_select_all_is_scoped_to_each_focused_section(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    let before = preview(cx, &view);
    for (section, header, expected) in [
        (
            StatusSection::CombinedUnstaged,
            "unstaged_header",
            vec!["a.rs", "b.rs", "c.rs", "new/a.rs", "new/b.rs"],
        ),
        (
            StatusSection::Staged,
            "staged_header",
            vec!["staged/a.rs", "staged/b.rs"],
        ),
        (
            StatusSection::Untracked,
            "untracked_header",
            vec!["new/a.rs", "new/b.rs"],
        ),
        (
            StatusSection::Unstaged,
            "split_unstaged_header",
            vec!["a.rs", "b.rs", "c.rs"],
        ),
    ] {
        if section == StatusSection::Untracked {
            cx.update(|_window, app| {
                view.read(app).details_pane.clone().update(app, |pane, cx| {
                    pane.set_change_tracking_view(ChangeTrackingView::SplitUntracked, cx);
                });
            });
            draw_and_drain_test_window(cx);
        }
        click(cx, header.into(), gpui::Modifiers::default());
        cx.update(|window, app| {
            assert!(
                view.read(app)
                    .details_pane
                    .read(app)
                    .status_section_focus_handle(section)
                    .is_focused(window),
                "clicking {header} should focus its section"
            );
        });
        cx.simulate_keystrokes("secondary-a");
        draw_and_drain_test_window(cx);
        assert_eq!(
            selected(cx, &view, section.diff_area()),
            expected
                .iter()
                .map(std::path::PathBuf::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            preview(cx, &view),
            before,
            "select all must not change the preview"
        );
        cx.update(|window, app| {
            let pane = view.read(app).details_pane.read(app);
            assert!(pane.status_section_focus_handle(section).is_focused(window));
            let selection = &pane.status_multi_selection[&REPO];
            assert_eq!(selection.explicit_section, Some(section));
            assert_eq!(
                selection.untracked.len() + selection.unstaged.len() + selection.staged.len(),
                expected.len()
            );
            assert!(
                !view
                    .read(app)
                    .diff_renderer
                    .read(app)
                    .diff_text_has_selection()
            );
        });
    }
}

#[gpui::test]
fn status_select_all_can_be_reduced_to_a_range_and_then_nothing(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    // Start with the preview in a different section from the selection being edited.
    let before = preview(cx, &view);
    let section = StatusSection::Staged;
    let toggle = gpui::Modifiers {
        control: true,
        ..Default::default()
    };
    click_row(cx, section, 0, toggle);
    assert_eq!(preview(cx, &view), before);
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    assert_eq!(selected(cx, &view, DiffArea::Staged).len(), 2);
    click_row(cx, section, 1, toggle);
    assert_eq!(
        selected(cx, &view, DiffArea::Staged),
        vec![std::path::PathBuf::from("staged/a.rs")]
    );
    click_row(cx, section, 1, toggle);
    assert_eq!(selected(cx, &view, DiffArea::Staged).len(), 2);
    click_row(
        cx,
        section,
        1,
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(
        selected(cx, &view, DiffArea::Staged),
        vec![std::path::PathBuf::from("staged/b.rs")]
    );
    click_row(cx, section, 1, toggle);
    assert!(selected(cx, &view, DiffArea::Staged).is_empty());
    assert_eq!(preview(cx, &view), before);

    // A later snapshot must not remove the explicit empty selection.
    apply_state(cx, &view, app_state_with_active_repo(status_repo()));
    cx.simulate_keystrokes("space ctrl-u");
    draw_and_drain_test_window(cx);
    assert_eq!(preview(cx, &view), before);
    assert!(selected(cx, &view, DiffArea::Staged).is_empty());
    assert!(selected(cx, &view, DiffArea::Unstaged).is_empty());
    assert!(
        cx.debug_bounds("stage_selected_button").is_some(),
        "the empty staged selection must not suppress the unstaged preview's action"
    );
    cx.update(|_window, app| {
        let root = view.read(app);
        let pane = root.details_pane.read(app);
        assert_eq!(
            pane.status_multi_selection[&REPO].explicit_section,
            Some(section)
        );
        assert_eq!(root.store.snapshot().repos[0].local_actions_in_flight, 0);
    });
}

#[gpui::test]
fn status_select_all_includes_collapsed_and_offscreen_files(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    let mut repo = status_repo();
    let paths: Vec<_> = (0..100)
        .map(|ix| std::path::PathBuf::from(format!("src/file_{ix:03}.rs")))
        .collect();
    repo.worktree_status = Loadable::Ready(Arc::new(
        paths
            .iter()
            .map(|path| gitcomet_core::domain::FileStatus {
                path: path.clone(),
                kind: FileStatusKind::Modified,
                conflict: None,
            })
            .collect(),
    ));
    repo.worktree_status_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo));
    cx.update(|_window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.set_file_list_layout(crate::view::FileListLayout::Tree, cx);
        });
    });
    draw_and_drain_test_window(cx);
    assert!(
        cx.debug_bounds("status_row_731_unstaged_99").is_none(),
        "list should be virtualized"
    );
    click(
        cx,
        "status_dir_731_unstaged_0".into(),
        gpui::Modifiers::default(),
    );
    assert!(
        cx.debug_bounds("status_row_731_unstaged_1").is_none(),
        "folder should be collapsed"
    );
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    assert_eq!(selected(cx, &view, DiffArea::Unstaged), paths);
    assert!(
        cx.debug_bounds("status_row_731_unstaged_1").is_none(),
        "select all must not expand folders"
    );
}

#[gpui::test]
fn status_select_all_leaves_text_inputs_and_other_shortcuts_intact(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    let text = "a commit message";
    cx.update(|window, app| {
        let input = view
            .read(app)
            .details_pane
            .read(app)
            .commit_message_input
            .clone();
        input.update(app, |input, cx| input.set_text(text, cx));
        window.focus(&input.read(app).focus_handle(), app);
    });
    draw_and_drain_test_window(cx);
    cx.simulate_keystrokes("secondary-a");
    draw_and_drain_test_window(cx);
    cx.update(|_window, app| {
        let pane = view.read(app).details_pane.read(app);
        assert_eq!(
            pane.commit_message_input.read(app).selected_range(),
            0..text.len()
        );
        assert!(!pane.status_multi_selection.contains_key(&REPO));
    });
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        1,
        gpui::Modifiers::default(),
    );
    wait_until_store_diff_target_path(cx, &view, Path::new("b.rs"));
    sync_store_snapshot(cx, &view);
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    assert_eq!(selected(cx, &view, DiffArea::Unstaged).len(), 5);
    cx.simulate_keystrokes("f4");
    wait_until_store_diff_target_path(cx, &view, Path::new("c.rs"));
}

#[gpui::test]
fn status_select_all_range_tracks_line_stats_and_refresh_prunes_only_missing_files(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        1,
        gpui::Modifiers::default(),
    );
    wait_until_store_diff_target_path(cx, &view, Path::new("b.rs"));
    sync_store_snapshot(cx, &view);
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    let mut repo = cx.update(|_window, app| {
        view.read(app)
            .details_pane
            .read(app)
            .active_repo()
            .unwrap()
            .clone()
    });
    load_unstaged_line_stats(
        &mut repo,
        &[("a.rs", 100, 0), ("b.rs", 1, 0), ("c.rs", 10, 0)],
    );
    apply_state(cx, &view, app_state_with_active_repo(repo.clone()));
    cx.update(|_window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.set_status_file_sort(
                StatusSection::CombinedUnstaged,
                crate::view::rows::CommitFileSort::EditSizeDescending,
                cx,
            );
        });
    });
    draw_and_drain_test_window(cx);
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        0,
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(
        selected(cx, &view, DiffArea::Unstaged),
        ["a.rs", "c.rs", "b.rs"].map(std::path::PathBuf::from)
    );
    assert_eq!(preview(cx, &view), repo.diff_state.diff_target);

    let Loadable::Ready(entries) = &mut repo.worktree_status else {
        unreachable!()
    };
    Arc::make_mut(entries).retain(|entry| entry.path != Path::new("c.rs"));
    Arc::make_mut(entries).push(gitcomet_core::domain::FileStatus {
        path: "d.rs".into(),
        kind: FileStatusKind::Modified,
        conflict: None,
    });
    repo.worktree_status_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo));
    assert_eq!(
        selected(cx, &view, DiffArea::Unstaged),
        ["a.rs", "b.rs"].map(std::path::PathBuf::from)
    );
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    assert!(selected(cx, &view, DiffArea::Unstaged).contains(&std::path::PathBuf::from("d.rs")));
}

#[gpui::test]
fn status_selection_staging_uses_remaining_paths_even_when_the_preview_is_excluded(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("b.rs"),
        "<<<<<<< ours\nleft\n=======\nright\n>>>>>>> theirs\n",
    )
    .unwrap();
    let mut repo = status_repo();
    repo.spec.workdir = dir.path().to_path_buf();
    let Loadable::Ready(entries) = &mut repo.worktree_status else {
        unreachable!()
    };
    Arc::make_mut(entries)[1].conflict =
        Some(gitcomet_core::domain::FileConflictKind::BothModified);
    repo.status = Loadable::Ready(Arc::new(gitcomet_core::domain::RepoStatus {
        staged: repo.staged_status.ready().unwrap().clone(),
        unstaged: entries.clone(),
    }));
    repo.worktree_status_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo));
    click(cx, "unstaged_header".into(), gpui::Modifiers::default());
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        0,
        gpui::Modifiers {
            control: true,
            ..Default::default()
        },
    );
    let expected: Vec<_> = ["b.rs", "c.rs", "new/a.rs", "new/b.rs"]
        .map(std::path::PathBuf::from)
        .into();
    assert_eq!(selected(cx, &view, DiffArea::Unstaged), expected);
    for (shortcut, cancel) in [
        (Some("space"), "escape"),
        (Some("ctrl-s"), "button"),
        (None, "outside"),
        (Some("ctrl-s"), "escape"),
    ] {
        if let Some(shortcut) = shortcut {
            cx.simulate_keystrokes(shortcut);
        } else {
            click(
                cx,
                "stage_selected_button".into(),
                gpui::Modifiers::default(),
            );
        }
        draw_and_drain_test_window(cx);
        let kind =
            cx.update(|_window, app| crate::view::test_support::popover_kind(view.read(app), app));
        let Some(PopoverKind::StageConflictMarkersConfirm { paths, .. }) = kind else {
            panic!("expected selected-path confirmation, got {kind:?}");
        };
        assert_eq!(paths, expected);
        assert_eq!(selected(cx, &view, DiffArea::Unstaged), expected);
        match cancel {
            "escape" => cx.simulate_keystrokes("escape"),
            "button" => click(
                cx,
                "stage_conflict_markers_cancel_hint".into(),
                gpui::Modifiers::default(),
            ),
            "outside" => {
                let scrim = cx
                    .debug_bounds("repo_popover_close")
                    .expect("dismiss scrim");
                cx.simulate_click(
                    scrim.origin + point(px(8.0), px(8.0)),
                    gpui::Modifiers::default(),
                );
            }
            _ => unreachable!(),
        }
        draw_and_drain_test_window(cx);
        assert!(!popover_is_open(cx, &view));
        cx.update(|window, app| {
            assert!(
                view.read(app)
                    .details_pane
                    .read(app)
                    .status_section_focus_handle(StatusSection::CombinedUnstaged)
                    .is_focused(window),
                "{cancel} must restore section focus before retrying"
            );
            assert_eq!(
                view.read(app).store.snapshot().repos[0].local_actions_in_flight,
                0
            );
        });
        assert_eq!(
            selected(cx, &view, DiffArea::Unstaged),
            expected,
            "cancelling must preserve the edited selection"
        );
    }
}

#[gpui::test]
fn diff_stage_and_advance_clears_only_the_consumed_singleton_selection(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    for (section, shortcut, first, next) in [
        (StatusSection::CombinedUnstaged, "space", "a.rs", "b.rs"),
        (StatusSection::CombinedUnstaged, "ctrl-s", "a.rs", "b.rs"),
        (StatusSection::Staged, "space", "staged/a.rs", "staged/b.rs"),
        (
            StatusSection::Staged,
            "ctrl-u",
            "staged/a.rs",
            "staged/b.rs",
        ),
    ] {
        for leave_empty in [false, true] {
            cx.update(|_window, app| {
                view.read(app)
                    .details_pane
                    .clone()
                    .update(app, |pane, _cx| {
                        pane.clear_status_multi_selection(REPO);
                    });
            });
            apply_state(cx, &view, app_state_with_active_repo(status_repo()));
            click_row(cx, section, 0, gpui::Modifiers::default());
            wait_until_store_diff_target_path(cx, &view, Path::new(first));
            sync_store_snapshot(cx, &view);
            if leave_empty {
                click_row(
                    cx,
                    section,
                    0,
                    gpui::Modifiers {
                        control: true,
                        ..Default::default()
                    },
                );
                assert!(selected(cx, &view, section.diff_area()).is_empty());
            }
            focus_diff_panel(cx, &view);
            let ops_rev_before = crate::view::test_support::repo_ops_rev(&view, cx, REPO);
            cx.simulate_keystrokes(shortcut);
            wait_until_store_diff_target_path(cx, &view, Path::new(next));
            // Against this backend the action completes at once with a
            // missing-handle error, and that completion re-requests the status
            // loads. Wait for it so the modeled refresh below is not reset.
            wait_until(cx, "the stage action to complete", |cx| {
                crate::view::test_support::repo_ops_rev(&view, cx, REPO) >= ops_rev_before + 2
            });
            sync_store_snapshot(cx, &view);
            // Model the status refresh that removes the file just acted on,
            // starting from the fixture's lists: the store's are reloading.
            let mut repo =
                cx.update(|_window, app| view.read(app).store.snapshot().repos[0].clone());
            let fixture = status_repo();
            repo.worktree_status = fixture.worktree_status;
            repo.staged_status = fixture.staged_status;
            let status = match section.diff_area() {
                DiffArea::Unstaged => &mut repo.worktree_status,
                DiffArea::Staged => &mut repo.staged_status,
            };
            let Loadable::Ready(entries) = status else {
                unreachable!()
            };
            Arc::make_mut(entries).retain(|entry| entry.path != Path::new(first));
            repo.worktree_status_rev += 1;
            repo.staged_status_rev += 1;
            apply_state(cx, &view, app_state_with_active_repo(repo));
            cx.update(|_window, app| {
                let pane = view.read(app).details_pane.read(app);
                assert_eq!(
                    pane.status_multi_selection.contains_key(&REPO),
                    leave_empty,
                    "{shortcut} must clear a consumed selection and retain a user-emptied selection"
                );
            });
            if section == StatusSection::CombinedUnstaged {
                assert_eq!(
                    cx.debug_bounds("stage_selected_button").is_some(),
                    !leave_empty,
                    "the next preview must become the fallback selection"
                );
            }
        }
    }
}

#[gpui::test]
fn status_select_all_on_empty_or_loading_sections_never_selects_diff_text(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    for status in [Loadable::Ready(Arc::new(vec![])), Loadable::Loading] {
        let mut repo = status_repo();
        repo.staged_status = status;
        repo.staged_status_rev += 1;
        apply_state(cx, &view, app_state_with_active_repo(repo));
        click(cx, "staged_header".into(), gpui::Modifiers::default());
        cx.simulate_keystrokes("ctrl-a space ctrl-u");
        draw_and_drain_test_window(cx);
        assert!(selected(cx, &view, DiffArea::Staged).is_empty());
        cx.update(|_window, app| {
            assert!(
                !view
                    .read(app)
                    .diff_renderer
                    .read(app)
                    .diff_text_has_selection()
            );
            assert_eq!(
                view.read(app).store.snapshot().repos[0].local_actions_in_flight,
                0
            );
        });
    }
}

#[gpui::test]
fn status_section_space_rechecks_selection_before_deferred_staging(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    let section = StatusSection::CombinedUnstaged;
    click_row(cx, section, 1, gpui::Modifiers::default());
    wait_until_store_diff_target_path(cx, &view, Path::new("b.rs"));
    sync_store_snapshot(cx, &view);
    let before = preview(cx, &view);
    let ops_rev = crate::view::test_support::repo_ops_rev(&view, cx, REPO);

    cx.update(|window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            assert!(pane.handle_status_section_shortcut(
                section,
                &gpui::Keystroke::parse("space").unwrap(),
                window,
                cx,
            ));
            // Model deselection before the deferred action gets to run. Retain
            // the explicit empty selection, as Ctrl-clicking the last row does.
            pane.status_multi_selection
                .get_mut(&REPO)
                .unwrap()
                .unstaged
                .clear();
            cx.notify();
        });
    });
    draw_and_drain_test_window(cx);
    crate::view::test_support::drain_store_worker(&view, cx);
    assert_eq!(
        crate::view::test_support::repo_ops_rev(&view, cx, REPO),
        ops_rev
    );
    assert_eq!(preview(cx, &view), before);
    assert!(selected(cx, &view, DiffArea::Unstaged).is_empty());
}

#[gpui::test]
fn status_section_keys_step_through_files(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    let section = StatusSection::CombinedUnstaged;
    click_row(cx, section, 0, gpui::Modifiers::default());
    wait_until_store_diff_target_path(cx, &view, Path::new("a.rs"));
    sync_store_snapshot(cx, &view);
    let press = |cx: &mut gpui::VisualTestContext, keys: &str, path: &str| {
        cx.simulate_keystrokes(keys);
        draw_and_drain_test_window(cx);
        wait_until_store_diff_target_path(cx, &view, Path::new(path));
        sync_store_snapshot(cx, &view);
    };
    press(cx, "down", "b.rs");
    press(cx, "end", "new/b.rs");
    press(cx, "home", "a.rs");
    cx.update(|window, app| {
        let pane = view.read(app).details_pane.read(app);
        assert!(pane.status_section_focus_handle(section).is_focused(window));
    });
    cx.simulate_keystrokes("ctrl-a");
    draw_and_drain_test_window(cx);
    assert!(selected(cx, &view, DiffArea::Unstaged).len() > 1);
    press(cx, "down", "b.rs");
    assert!(selected(cx, &view, DiffArea::Unstaged).len() <= 1);
}

/// Ctrl+U in an unstaged list asks to discard the selection; Ctrl+D, beside
/// Ctrl+S, does nothing there.
#[gpui::test]
fn ctrl_u_in_the_unstaged_list_asks_to_discard(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    apply_state(cx, &view, app_state_with_active_repo(status_repo()));
    click_row(
        cx,
        StatusSection::CombinedUnstaged,
        0,
        gpui::Modifiers::default(),
    );
    wait_until_store_diff_target_path(cx, &view, Path::new("a.rs"));
    let discard_prompt = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_window, app| {
            match view
                .read(app)
                .popover_host
                .read(app)
                .popover_kind_for_tests()
            {
                Some(PopoverKind::DiscardChangesConfirm { area, path, .. }) => Some((area, path)),
                _ => None,
            }
        })
    };
    cx.simulate_keystrokes("ctrl-d");
    draw_and_drain_test_window(cx);
    assert_eq!(discard_prompt(cx), None, "Ctrl+D must not discard");
    cx.simulate_keystrokes("ctrl-u");
    draw_and_drain_test_window(cx);
    // No path: the clicked row is an explicit selection, which the dialog
    // discards, as the list's Discard button does.
    assert_eq!(discard_prompt(cx), Some((DiffArea::Unstaged, None)));
}

fn focus_changes(cx: &mut gpui::VisualTestContext, view: &View) {
    cx.update(|window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.focus_status_section(StatusSection::CombinedUnstaged, window, cx);
        });
    });
    draw_and_drain_test_window(cx);
}

#[track_caller]
fn check_space_skipped(cx: &mut gpui::VisualTestContext, view: &View, held: bool) {
    let target = preview(cx, view);
    let selection = selected(cx, view, DiffArea::Unstaged);
    let before = crate::view::test_support::repo_ops_rev(view, cx, REPO);
    let warning_count = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            view.read(app)
                .toast_host
                .read(app)
                .toasts_for_tests(app)
                .into_iter()
                .filter(|(kind, _)| *kind == crate::view::components::ToastKind::Warning)
                .count()
        })
    };
    let previous_warnings = warning_count(cx);
    for _ in 0..3 {
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
            is_held: held,
            prefer_character_input: false,
        });
        draw_and_drain_test_window(cx);
        crate::view::test_support::drain_store_worker(view, cx);
        assert_eq!(preview(cx, view), target);
        assert_eq!(
            crate::view::test_support::repo_ops_rev(view, cx, REPO),
            before
        );
        assert_eq!(selected(cx, view, DiffArea::Unstaged), selection);
    }
    assert_eq!(warning_count(cx), previous_warnings + usize::from(!held));
}

#[gpui::test]
fn space_repeated_before_the_store_snapshot_changes_submits_just_once(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    focus_diff_panel(cx, &view);
    let start = crate::view::test_support::repo_ops_rev(&view, cx, REPO);
    let before = cx.update(|window, app| {
        let root = view.read(app);
        let previous = root.toast_host.read(app).toasts_for_tests(app).len();
        root.diff_renderer.clone().update(app, |pane, cx| {
            for _ in 0..5 {
                assert!(pane.toggle_stage_shown_file(window, cx));
            }
        });
        previous
    });
    draw_and_drain_test_window(cx);
    crate::view::test_support::drain_store_worker(&view, cx);
    cx.update(|_, app| {
        let state = view.read(app).store.snapshot();
        let repo = &state.repos[0];
        // A started action bumps this revision once and finishing bumps it again.
        assert_eq!(
            repo.ops_rev - start + u64::from(repo.local_actions_in_flight),
            2
        );
    });
    let warnings = cx.update(|_, app| {
        view.read(app)
            .toast_host
            .read(app)
            .toasts_for_tests(app)
            .into_iter()
            .skip(before)
            .filter(|(kind, _)| *kind == crate::view::components::ToastKind::Warning)
            .count()
    });
    assert_eq!(warnings, 1, "duplicate presses need a single retry hint");
    assert_eq!(
        preview(cx, &view),
        Some(DiffTarget::working_tree("b.rs".into(), DiffArea::Unstaged))
    );
}

#[gpui::test]
fn held_space_never_advances_from_the_diff_list_or_global_fallback(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    check_space_skipped(cx, &view, true);
    focus_diff_panel(cx, &view);
    check_space_skipped(cx, &view, true);
    focus_changes(cx, &view);
    check_space_skipped(cx, &view, true);
    focus_detached_window_focus(cx);
    check_space_skipped(cx, &view, true);
    cx.update(|window, app| window.blur(app));
    draw_and_drain_test_window(cx);
    check_space_skipped(cx, &view, true);
}

#[gpui::test]
fn repeated_list_space_after_a_batch_cannot_fall_back_to_the_preview(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    focus_changes(cx, &view);
    cx.simulate_keystrokes("secondary-a");
    draw_and_drain_test_window(cx);
    assert_eq!(selected(cx, &view, DiffArea::Unstaged).len(), 5);
    let start = crate::view::test_support::repo_ops_rev(&view, cx, REPO);
    cx.update(|window, app| {
        let details = view.read(app).details_pane.clone();
        details.update(app, |pane, cx| {
            let key = gpui::Keystroke::parse("space").unwrap();
            for _ in 0..5 {
                assert!(pane.handle_status_section_shortcut(
                    StatusSection::CombinedUnstaged,
                    &key,
                    window,
                    cx
                ));
            }
        });
    });
    draw_and_drain_test_window(cx);
    crate::view::test_support::drain_store_worker(&view, cx);
    cx.update(|_, app| {
        let state = view.read(app).store.snapshot();
        let repo = &state.repos[0];
        assert_eq!(
            repo.ops_rev - start + u64::from(repo.local_actions_in_flight),
            2
        );
    });
}

#[gpui::test]
#[ignore = "bulk selection and conflict confirmation timing probe"]
fn timing_stage_preflight(cx: &mut gpui::TestAppContext) {
    let (view, cx) = fixture(cx);
    for count in [1_000, 50_000] {
        let paths = (0..count)
            .map(|i| std::path::PathBuf::from(format!("src/components/list/row_{i:06}.rs")))
            .collect::<Vec<_>>();
        let repo = simple_worktree_repo(
            REPO,
            Path::new("/tmp/status-selection"),
            &CommitId("7317317317317317".into()),
            &paths,
            &paths[0],
        );
        let state = app_state_with_active_repo(repo);
        apply_state(cx, &view, state.clone());
        cx.update(|_, app| {
            view.read(app).details_pane.clone().update(app, |pane, _| {
                pane.status_multi_selection
                    .entry(REPO)
                    .or_default()
                    .unstaged = paths.clone();
                for sample in 0..12 {
                    let start = std::time::Instant::now();
                    let single = pane.status_section_stage_and_advance_target(
                        REPO,
                        StatusSection::CombinedUnstaged,
                    );
                    let selected = start.elapsed();
                    let unresolved =
                        crate::view::conflict_markers::unresolved_conflict_marker_paths(
                            &state, REPO, &paths,
                        );
                    let total = start.elapsed();
                    assert!(single.is_none());
                    assert!(unresolved.is_empty());
                    eprintln!(
                        "bulk count={count} sample={sample} single_ns={} preflight_ns={}",
                        selected.as_nanos(),
                        total.as_nanos()
                    );
                }
            });
        });
    }
}

#[gpui::test]
fn busy_space_keeps_the_batch_and_gives_one_retry_hint(cx: &mut gpui::TestAppContext) {
    for from_list in [true, false] {
        let (view, cx) = fixture(cx);
        let mut repo = status_repo();
        repo.local_actions_in_flight = 1;
        repo.ops_rev += 1;
        apply_state(cx, &view, app_state_with_active_repo(repo));
        focus_changes(cx, &view);
        cx.simulate_keystrokes("secondary-a");
        draw_and_drain_test_window(cx);
        assert_eq!(selected(cx, &view, DiffArea::Unstaged).len(), 5);
        if !from_list {
            focus_diff_panel(cx, &view);
        }
        check_space_skipped(cx, &view, false);
    }
}

#[gpui::test]
fn diff_progress_waits_for_the_current_file_and_leaves_as_soon_as_it_settles(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = fixture(cx);
    let mut repo = status_repo();
    repo.diff_state.diff = Loadable::Loading;
    repo.diff_state.diff_file = Loadable::Loading;
    repo.diff_state.diff_state_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo.clone()));
    let tick = |cx: &mut gpui::VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        draw_and_drain_test_window(cx);
        cx.debug_bounds("diff_progress_notice").is_some()
    };
    assert!(!tick(cx, 99));
    repo.diff_state.diff_target = Some(DiffTarget::working_tree("b.rs".into(), DiffArea::Unstaged));
    repo.diff_state.diff_target_rev += 1;
    repo.diff_state.diff_state_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo.clone()));
    assert!(
        !tick(cx, 1),
        "the first file's timer must not show the notice"
    );
    assert!(!tick(cx, 98));
    assert!(tick(cx, 1));

    repo.diff_state.diff = Loadable::Error("cannot load patch".to_owned());
    repo.diff_state.diff_file = Loadable::Error("cannot load file".to_owned());
    repo.diff_state.diff_state_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo.clone()));
    assert!(!tick(cx, 0));
    repo.diff_state.diff = Loadable::Loading;
    repo.diff_state.diff_file = Loadable::Loading;
    repo.diff_state.diff_state_rev += 1;
    apply_state(cx, &view, app_state_with_active_repo(repo));
    assert!(!tick(cx, 10), "retry starts a fresh delay");
    let mut ready = status_repo();
    ready.diff_state.diff_state_rev += 10;
    apply_state(cx, &view, app_state_with_active_repo(ready));
    assert!(!tick(cx, 110), "a late timeout must not cover a ready diff");
}

#[gpui::test]
fn space_during_a_loading_diff_does_not_consume_or_advance(cx: &mut gpui::TestAppContext) {
    for from_list in [false, true] {
        let (view, cx) = fixture(cx);
        let mut repo = status_repo();
        repo.diff_state.diff = Loadable::Loading;
        repo.diff_state.diff_state_rev += 1;
        apply_state(cx, &view, app_state_with_active_repo(repo));
        if from_list {
            focus_changes(cx, &view);
        } else {
            focus_diff_panel(cx, &view);
        }
        check_space_skipped(cx, &view, false);
    }
}

mod file_burst;
