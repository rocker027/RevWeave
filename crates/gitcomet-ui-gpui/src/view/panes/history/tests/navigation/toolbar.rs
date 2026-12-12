use super::*;
use crate::localization::Language;
use gitcomet_state::model::ComparisonSource;

pub(super) fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
    cx.simulate_click(at, gpui::Modifiers::default());
    cx.run_until_parked();
    crate::view::test_support::redraw(cx);
}

fn assert_base(f: &NavigationFixture, cx: &mut gpui::VisualTestContext, index: Option<usize>) {
    wait_for_store(cx, &f.root, "comparison mark reflected in toolbar", || {
        f.store.snapshot().repos[0]
            .navigation
            .comparison_mark
            .as_ref()
            .map(|m| &m.commit_id)
            == index.map(|i| &f.commits[i].id)
    });
    assert_eq!(
        cx.debug_bounds("history_show_base").is_some(),
        index.is_some()
    );
    assert_eq!(
        cx.debug_bounds("history_mark_base").is_some(),
        index.is_none()
    );
}

fn assert_comparison(
    f: &NavigationFixture,
    cx: &mut gpui::VisualTestContext,
    from: usize,
    to: usize,
) {
    wait_for_store(cx, &f.root, "selected comparison direction", || {
        f.store.snapshot().repos[0]
            .history_state
            .range_selection
            .as_ref()
            .is_some_and(|range| {
                range.from == f.commits[from].id
                    && range.to.as_ref() == Some(&f.commits[to].id)
                    && range.source == ComparisonSource::Explicit
            })
    });
}

fn exercise_graph_toolbar(cx: &mut gpui::TestAppContext, indexed: bool) {
    let (f, cx) = mount_interleaved_navigation(cx, indexed);
    cx.simulate_resize(size(px(1480.), px(920.)));
    sync_view_with_store(cx, &f.root);
    // There is no child at the merge tip. The down arrow skips side1.
    click(cx, "history_branch_newer");
    f.assert_commit(cx, 0);
    click(cx, "history_branch_older");
    f.assert_commit(cx, 2);
    cx.simulate_keystrokes("shift-k j");
    f.assert_commit(cx, 1);
    // Follow the other lane to the fork, then retrace it.
    for (action, row) in [
        ("history_branch_older", 3),
        ("history_branch_older", 5),
        ("history_branch_newer", 3),
    ] {
        click(cx, action);
        f.assert_commit(cx, row);
        f.assert_visible(cx, row);
    }
    click(cx, "history_mark_base");
    assert_base(&f, cx, Some(3));
    click(cx, "history_compare_base");
    sync_view_with_store(cx, &f.root);
    assert!(
        f.store.snapshot().repos[0]
            .history_state
            .range_selection
            .is_none()
    );
    click(cx, "history_branch_newer");
    f.assert_commit(cx, 1);
    click(cx, "history_compare_base");
    assert_comparison(&f, cx, 3, 1);
    // Both IDs have the same eight-character prefix. A comparison titled
    // "00000000 → 00000000" would look like an accidental self-comparison.
    let state = f.store.snapshot();
    let range = state.repos[0]
        .history_state
        .range_selection
        .as_ref()
        .unwrap();
    assert_ne!(range.from_label, range.to_label);
    assert!(f.commits[1].id.as_ref().starts_with(&range.to_label));
    click(cx, "history_clear_base");
    assert_base(&f, cx, None);
    // Clearing the reusable base leaves an open comparison intact.
    assert_comparison(&f, cx, 3, 1);
}

#[gpui::test]
fn cached_graph_toolbar_follows_the_branch_and_compares_two_commits(cx: &mut gpui::TestAppContext) {
    exercise_graph_toolbar(cx, false);
}

#[gpui::test]
fn indexed_graph_toolbar_follows_the_branch_and_compares_two_commits(
    cx: &mut gpui::TestAppContext,
) {
    exercise_graph_toolbar(cx, true);
}

fn check_detached_head_ring(cx: &mut gpui::TestAppContext, indexed: bool) {
    let (f, cx) = mount_interleaved_navigation(cx, indexed);
    let mut state = (*f.store.snapshot()).clone();
    let repo = &mut state.repos[0];
    repo.head_branch = Loadable::Ready("HEAD".into());
    repo.detached_head_commit = Some(f.commits[2].id.clone());
    repo.head_branch_rev += 1;
    let state = Arc::new(state);
    f.store.replace_snapshot_for_test(Arc::clone(&state));
    if indexed {
        set_history_view_state_for_tests(cx, &f.root, state);
    } else {
        ensure_history_cache_for_tests(cx, &f.root, state);
    }

    // Count concentric, bordered discs in the actual canvas. A selection glow
    // on the tip must never become a second HEAD, including after navigation.
    let discs = |cx: &mut gpui::VisualTestContext| {
        let graph = cx.debug_bounds("history_graph_header_cell")?;
        let tip = cx.debug_bounds("history_row_0")?;
        let head = cx.debug_bounds("history_row_2")?;
        Some(cx.update(|window, _| {
            let quads = window.painted_quads();
            [tip, head].map(|row| {
                super::super::branch_names::graph_discs_at(
                    &quads,
                    graph,
                    row.center().y,
                    window.scale_factor(),
                )
                .count()
            })
        }))
    };
    wait_until(cx, "double ring only on detached HEAD", |cx| {
        discs(cx) == Some([1, 2])
    });
    f.assert_commit(cx, 0);
    click(cx, "history_branch_older");
    f.assert_commit(cx, 2);
    assert_eq!(discs(cx), Some([1, 2]));
}

#[gpui::test]
fn cached_graph_toolbar_movement_keeps_the_detached_head_ring(cx: &mut gpui::TestAppContext) {
    check_detached_head_ring(cx, false);
}

#[gpui::test]
fn indexed_graph_toolbar_movement_keeps_the_detached_head_ring(cx: &mut gpui::TestAppContext) {
    check_detached_head_ring(cx, true);
}

#[gpui::test]
fn comparison_keys_follow_pending_selection_but_leave_find_input_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (f, cx) = mount_interleaved_navigation(cx, true);
    click(cx, "history_open_find");
    assert!(cx.debug_bounds("history_find").is_some());
    let header = cx.debug_bounds("history_message_header_cell").unwrap();
    let find = cx.debug_bounds("history_find").unwrap();
    assert!(
        find.top() >= header.bottom(),
        "find over header: {find:?} {header:?}"
    );
    cx.simulate_keystrokes("m shift-m");
    sync_view_with_store(cx, &f.root);
    assert!(
        f.store.snapshot().repos[0]
            .navigation
            .comparison_mark
            .is_none()
    );
    assert!(
        f.store.snapshot().repos[0]
            .history_state
            .range_selection
            .is_none()
    );
    cx.simulate_keystrokes("escape");
    sync_view_with_store(cx, &f.root);
    assert!(cx.debug_bounds("history_find").is_none());
    cx.simulate_keystrokes("home");
    f.assert_commit(cx, 0);
    // Each pair is sent without applying a store snapshot between keys.
    cx.simulate_keystrokes("shift-j m");
    assert_base(&f, cx, Some(2));
    cx.simulate_keystrokes("shift-k shift-m");
    assert_comparison(&f, cx, 2, 0);
    cx.simulate_keystrokes("m");
    assert_base(&f, cx, None);
}

#[gpui::test]
fn comparison_controls_reject_multiple_commits_and_do_not_leak_between_repos(
    cx: &mut gpui::TestAppContext,
) {
    let (f, cx) = mount_interleaved_navigation(cx, false);
    let mut state = (*f.store.snapshot()).clone();
    let repo = &mut state.repos[0];
    repo.history_state.multi_selection.commits =
        Arc::new(vec![f.commits[0].id.clone(), f.commits[1].id.clone()]);
    let mut other = RepoState::new_opening(
        RepoId(2),
        RepoSpec {
            workdir: PathBuf::from("/tmp/graph-toolbar-second"),
        },
    );
    other.navigation.comparison_mark = Some(gitcomet_state::model::ComparisonMark {
        commit_id: f.commits[2].id.clone(),
        label: "release/next".into(),
    });
    state.repos.push(other);
    f.store.replace_snapshot_for_test(Arc::new(state.clone()));
    set_history_view_state_for_tests(cx, &f.root, Arc::new(state.clone()));
    click(cx, "history_mark_base");
    cx.simulate_keystrokes("m shift-m");
    sync_view_with_store(cx, &f.root);
    assert!(
        f.store.snapshot().repos[0]
            .navigation
            .comparison_mark
            .is_none()
    );
    assert!(
        f.store.snapshot().repos[0]
            .history_state
            .range_selection
            .is_none()
    );
    state.active_repo = Some(RepoId(2));
    f.store.replace_snapshot_for_test(Arc::new(state.clone()));
    set_history_view_state_for_tests(cx, &f.root, Arc::new(state));
    assert!(cx.debug_bounds("history_show_base").is_some());
    click(cx, "history_clear_base");
    wait_for_store(
        cx,
        &f.root,
        "cleared the second repository's comparison base",
        || {
            f.store
                .snapshot()
                .repos
                .iter()
                .all(|repo| repo.navigation.comparison_mark.is_none())
        },
    );
}

fn check_toolbar_bounds(cx: &mut gpui::VisualTestContext, marked: bool, case: &str) {
    let bar = cx
        .debug_bounds("history_graph_toolbar")
        .expect("graph toolbar");
    let header = cx
        .debug_bounds("history_message_header_cell")
        .expect("column titles");
    assert!(
        bar.bottom() <= header.top(),
        "{case}: {bar:?} over {header:?}"
    );
    let mut controls = vec![
        "history_jump_head",
        "history_go_to",
        "history_open_find",
        "history_branch_newer",
        "history_branch_older",
    ];
    if marked {
        controls.extend([
            "history_show_base",
            "history_compare_base",
            "history_clear_base",
        ]);
    } else {
        controls.push("history_mark_base");
    }
    let mut previous = Vec::<(&str, gpui::Bounds<Pixels>)>::new();
    for id in controls {
        let b = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{case}: missing {id}"));
        assert!(
            b.size.width >= px(18.)
                && b.size.height >= px(16.)
                && b.left() >= bar.left()
                && b.right() <= bar.right()
                && b.top() >= bar.top()
                && b.bottom() <= bar.bottom(),
            "{case}: {id} {b:?} clipped by {bar:?}"
        );
        for (other, bounds) in &previous {
            assert!(
                bounds.intersect(&b).is_empty(),
                "{case}: {other} {bounds:?} overlaps {id} {b:?}"
            );
        }
        previous.push((id, b));
    }
}

#[gpui::test]
fn graph_toolbar_high_zoom_keeps_the_narrow_pane_clickable(cx: &mut gpui::TestAppContext) {
    let (f, cx) = mount_interleaved_navigation(cx, false);
    cx.simulate_keystrokes("m");
    assert_base(&f, cx, Some(0));
    cx.simulate_keystrokes("shift-j");
    f.assert_commit(cx, 2);
    for (percent, font, language) in [
        (80, 10, Language::English),
        (100, 24, Language::TraditionalChinese),
        (125, 18, Language::English),
        (150, 14, Language::TraditionalChinese),
        (200, 14, Language::English),
    ] {
        cx.update(|window, app| {
            app.set_global(language);
            crate::ui_scale::set_default(app, percent);
            crate::ui_scale::apply_to_window(window, percent);
            f.history.update(app, |history, cx| {
                history.ui_scale_percent = percent;
                history.appearance_metrics.ui_font_size_px = font;
                history.theme.metrics.ui_font_size_px = font;
                cx.notify();
            });
            window.refresh();
        });
        for width in [820., 1000., 1270., 1550., 1850., 2100.] {
            cx.simulate_resize(size(px(width), px(970.)));
            sync_view_with_store(cx, &f.root);
            check_toolbar_bounds(
                cx,
                true,
                &format!("{language:?} {percent}% font {font} {width}px"),
            );
        }
    }
}

#[gpui::test]
fn graph_toolbar_keeps_navigation_and_comparison_reachable_across_pane_sizes(
    cx: &mut gpui::TestAppContext,
) {
    let (f, cx) = mount_interleaved_navigation(cx, false);
    for language in Language::ALL {
        cx.update(|_, app| app.set_global(language));
        for marked in [false, true] {
            if marked {
                click(cx, "history_mark_base");
                assert_base(&f, cx, Some(0));
            }
            for width in [820., 910., 1024., 1140., 1300., 1480., 1680., 1900.] {
                cx.simulate_resize(size(px(width), px(900.)));
                sync_view_with_store(cx, &f.root);
                check_toolbar_bounds(cx, marked, &format!("{language:?} {width}px"));
            }
            if marked {
                cx.simulate_keystrokes("shift-j");
                f.assert_commit(cx, 2);
                for width in [820., 1130., 1440., 1800.] {
                    cx.simulate_resize(size(px(width), px(900.)));
                    sync_view_with_store(cx, &f.root);
                    check_toolbar_bounds(cx, true, &format!("{language:?} compare {width}px"));
                }
                click(cx, "history_clear_base");
                assert_base(&f, cx, None);
                cx.simulate_keystrokes("home");
                f.assert_commit(cx, 0);
            }
        }
    }
}
