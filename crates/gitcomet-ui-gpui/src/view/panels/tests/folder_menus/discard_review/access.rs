use super::*;

// These checks use the real modal focus group and GPUI layout. No Git action
// should be dispatched just to inspect more than the first screen of paths.
#[gpui::test]
fn discard_review_keyboard_reaches_the_end_and_escape_keeps_the_selection(
    cx: &mut gpui::TestAppContext,
) {
    let names: Vec<_> = (0..250).map(|i| format!("src/file-{i:03}.rs")).collect();
    let refs: Vec<_> = names.iter().map(String::as_str).collect();
    let (view, cx) = status_tree_view(cx, REPO, &refs);
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    select(cx, &view, &refs);
    let before = repo_ops_rev(&view, cx, REPO);
    open(cx, &view, file(None));
    assert!(cx.debug_bounds("discard_review_row_0").is_some());
    assert!(cx.debug_bounds("discard_review_row_249").is_none());
    for (key, expected) in [
        ("enter", "discard_review_row_0"),
        ("end", "discard_review_row_249"),
        ("home", "discard_review_row_0"),
    ] {
        cx.simulate_keystrokes(key);
        draw_and_drain_test_window(cx);
        assert!(
            cx.debug_bounds(expected).is_some(),
            "{key} should show {expected}"
        );
        assert!(popover_kind(cx, &view).is_some());
    }
    cx.simulate_keystrokes("escape");
    draw_and_drain_test_window(cx);
    drain_store_worker(&view, cx);
    assert!(popover_kind(cx, &view).is_none());
    assert_eq!(repo_ops_rev(&view, cx, REPO), before);
    cx.update(|_, app| {
        let pane = view.read(app).details_pane.read(app);
        let kept = pane.status_selected_paths_for_area(REPO, DiffArea::Unstaged);
        assert_eq!(kept.len(), refs.len());
        assert!(kept.iter().zip(refs).all(|(p, s)| p == Path::new(s)));
    });
}

// Home and End name a fixed row. The other keys move from the row at the top,
// so they stall when that row is misread once the list has been drawn.
#[gpui::test]
fn discard_review_keyboard_steps_continue_from_the_drawn_row(cx: &mut gpui::TestAppContext) {
    let names: Vec<_> = (0..250).map(|i| format!("src/file-{i:03}.rs")).collect();
    let refs: Vec<_> = names.iter().map(String::as_str).collect();
    let (view, cx) = status_tree_view(cx, REPO, &refs);
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    // Tall enough that the explanation fits and every key moves the list.
    cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
    for scale in [100, 110, 150] {
        set_ui_scale_percent_for_test(cx, &view, scale);
        draw_and_drain_test_window(cx);
        open(cx, &view, scope());
        let edge = cx.debug_bounds("discard_review_row_0").unwrap().top();
        // Six rows are visible, so a page is five and the last top row is 244.
        for (keys, top) in [
            ("down", 1),
            ("down", 2),
            ("down", 3),
            // Both presses arrive before the list is drawn again.
            ("down down", 5),
            ("up", 4),
            ("pagedown", 9),
            ("pagedown", 14),
            ("pageup", 9),
            ("end", 244),
            ("up", 243),
            ("up", 242),
            ("pageup", 237),
            ("pagedown", 242),
            ("pagedown", 244),
            ("down", 244),
            ("home", 0),
            ("up", 0),
        ] {
            cx.update(|window, app| {
                for key in keys.split(' ') {
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), app);
                }
            });
            draw_and_drain_test_window(cx);
            // At a fractional row height the end of the list stops slightly
            // short of a row, so look for the row nearest to the top edge.
            let at_edge = (0..refs.len()).find(|i| {
                cx.debug_bounds(leaked(format!("discard_review_row_{i}")))
                    .is_some_and(|row| (row.top() - edge).abs() < row.size.height / 2.)
            });
            assert_eq!(at_edge, Some(top), "{keys} at {scale}%");
        }
        click(cx, &view, "discard_folder_changes_cancel");
        assert!(popover_kind(cx, &view).is_none());
    }
}

#[gpui::test]
fn discard_review_fits_narrow_windows_and_large_text_in_both_languages(
    cx: &mut gpui::TestAppContext,
) {
    use crate::localization::Language;
    let long = format!("src/{}file.rs", "deep/".repeat(90));
    let (view, cx) = status_tree_view(cx, REPO, &[&long, "src/new.txt"]);
    replace_status(cx, &view, true, |repo| {
        let mut rows = repo.worktree_status_entries().unwrap().to_vec();
        rows[1].kind = FileStatusKind::Untracked;
        repo.worktree_status = Loadable::Ready(Arc::new(rows));
        repo.worktree_status_rev += 1;
    });
    let before = repo_ops_rev(&view, cx, REPO);
    for lang in [Language::English, Language::TraditionalChinese] {
        cx.update(|_, app| app.set_global(lang));
        for (width, height, scale) in [(380., 340., 100), (570., 410., 150), (720., 480., 200)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            set_ui_scale_percent_for_test(cx, &view, scale);
            draw_and_drain_test_window(cx);
            open(cx, &view, scope());
            let frame = cx.debug_bounds("app_popover").expect("review is visible");
            let cancel = cx
                .debug_bounds("discard_folder_changes_cancel")
                .expect("cancel");
            let confirm = cx
                .debug_bounds("discard_folder_changes_go")
                .expect("confirm");
            for b in [frame, cancel, confirm] {
                assert!(
                    b.left() >= px(0.)
                        && b.top() >= px(0.)
                        && b.right() <= px(width)
                        && b.bottom() <= px(height),
                    "{lang:?}, scale={scale} at {width}×{height}: {b:?}"
                );
            }
            assert!(
                cancel.right() <= confirm.left() || cancel.bottom() <= confirm.top(),
                "action buttons overlap for {lang:?} at {scale}%"
            );
            click(cx, &view, "discard_folder_changes_cancel");
            assert!(
                popover_kind(cx, &view).is_none(),
                "cancel failed for {lang:?} at {scale}%: {width}×{height}, frame={frame:?}, cancel={cancel:?}, go={confirm:?}, kind={:?}, now={:?}, notice={:?}",
                popover_kind(cx, &view),
                cx.debug_bounds("discard_folder_changes_cancel"),
                cx.debug_bounds("discard_review_notice")
            );
        }
    }
    assert_eq!(repo_ops_rev(&view, cx, REPO), before);
}

#[gpui::test]
fn discard_review_cancel_stays_above_old_and_new_errors(cx: &mut gpui::TestAppContext) {
    use crate::view::ErrorReport;
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs", "src/b.rs"]);
    let before = repo_ops_rev(&view, cx, REPO);
    cx.simulate_resize(gpui::size(px(380.), px(340.)));
    let report = |cx: &mut gpui::VisualTestContext, text: &str| {
        cx.update(|_, app| {
            view.update(app, |root, cx| {
                root.report_error(ErrorReport::message(None, text), cx)
            })
        });
        draw_and_drain_test_window(cx);
        cx.update(|_, app| view.read(app).toast_host.read(app).error_notices()[0].0)
    };
    cx.update(|_, app| crate::view::test_support::dismiss_error_toasts(&view, app));
    let old = report(cx, "Cannot write settings");
    open(cx, &view, scope());
    let latest = report(cx, "Could not refresh tags");
    assert_ne!(old, latest);
    let cancel = cx.debug_bounds("discard_folder_changes_cancel").unwrap();
    let mut overlaps = false;
    for id in [old, latest] {
        let name = leaked(format!("toast_error_show_{id}"));
        let error = cx.debug_bounds(name).expect("notification retained");
        overlaps |= error.intersects(&cancel);
    }
    assert!(overlaps, "exercise the overlapping controls");
    click(cx, &view, "discard_folder_changes_cancel");
    assert!(popover_kind(cx, &view).is_none());
    assert_eq!(repo_ops_rev(&view, cx, REPO), before);
    let kept = cx.update(|_, app| view.read(app).toast_host.read(app).error_notices());
    assert_eq!(
        kept.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [latest, old]
    );
    click(cx, &view, leaked(format!("toast_error_show_{latest}")));
    assert_eq!(
        popover_kind(cx, &view),
        Some(PopoverKind::ErrorDetails { toast_id: latest })
    );
}

#[gpui::test]
fn cached_notifications_yield_to_cancel_and_are_clickable_again_afterwards(
    cx: &mut gpui::TestAppContext,
) {
    use crate::view::ErrorReport;
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs", "src/b.rs"]);
    let before = repo_ops_rev(&view, cx, REPO);
    cx.simulate_resize(gpui::size(px(380.), px(340.)));
    cx.update(|_, app| {
        crate::view::test_support::dismiss_error_toasts(&view, app);
        view.update(app, |root, cx| {
            for text in ["Cannot write settings", "Could not refresh tags"] {
                root.report_error(ErrorReport::message(None, text), cx);
            }
        });
    });
    draw_and_drain_test_window(cx);
    // GPUI doesn't replay debug bounds when reusing cached paint. Capture
    // the real click points before enabling reuse, then leave the cards alone.
    let errors = cx.update(|_, app| view.read(app).toast_host.read(app).error_notices());
    assert_eq!(errors.len(), 2);
    let cards: Vec<_> = errors
        .iter()
        .map(|(id, _)| {
            let name = leaked(format!("toast_error_show_{id}"));
            (*id, cx.debug_bounds(name).unwrap())
        })
        .collect();
    let _cache = crate::view::enable_stable_cached_views_for_test();
    open(cx, &view, scope());
    let cancel = cx.debug_bounds("discard_folder_changes_cancel").unwrap();
    let (id, bounds) = cards
        .into_iter()
        .find(|(_, bounds)| bounds.intersects(&cancel))
        .expect("exercise the overlapping controls");
    click(cx, &view, "discard_folder_changes_cancel");
    assert!(popover_kind(cx, &view).is_none());
    assert_eq!(repo_ops_rev(&view, cx, REPO), before);
    simulate_counted_click(cx, bounds.center(), 1);
    draw_and_drain_test_window(cx);
    assert_eq!(
        popover_kind(cx, &view),
        Some(PopoverKind::ErrorDetails { toast_id: id })
    );
}

#[gpui::test]
fn discard_review_requires_a_new_confirmation_after_a_scope_change(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    open(cx, &view, scope());
    assert!(cx.debug_bounds("discard_review_row_1").is_none());
    replace_status(cx, &view, true, add_file);
    assert_refused(cx, &view, "discard_folder_changes_go");
    let before = repo_ops_rev(&view, cx, REPO);
    click(cx, &view, "discard_review_again");
    assert_eq!(before, repo_ops_rev(&view, cx, REPO));
    assert!(popover_kind(cx, &view).is_some());
    assert!(cx.debug_bounds("discard_review_row_1").is_some());
    click(cx, &view, "discard_folder_changes_go");
    assert!(popover_kind(cx, &view).is_none());
    assert!(repo_ops_rev(&view, cx, REPO) > before);
}

#[gpui::test]
fn discard_review_does_not_run_while_submodule_information_is_missing(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    replace_status(cx, &view, true, |repo| {
        repo.submodules = Loadable::Loading;
        repo.submodules_rev += 1;
    });
    assert_refused(cx, &view, "discard_changes_go");
    replace_status(cx, &view, true, |repo| {
        repo.submodules = Loadable::Error("Cannot read .gitmodules".into());
        repo.submodules_rev += 1;
    });
    assert_refused(cx, &view, "discard_changes_go");
    assert!(cx.debug_bounds("discard_review_again").is_some());
    assert!(cx.debug_bounds("discard_review_error").is_some());
    click(cx, &view, "discard_changes_cancel");
    assert!(popover_kind(cx, &view).is_none());
}

#[gpui::test]
fn discard_review_can_reach_the_last_row_when_explanations_also_scroll(
    cx: &mut gpui::TestAppContext,
) {
    let paths = (0..36).map(|i| format!("src/f{i}.txt")).collect::<Vec<_>>();
    let refs = paths.iter().map(String::as_str).collect::<Vec<_>>();
    let (view, cx) = status_tree_view(cx, REPO, &refs);
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    cx.simulate_resize(gpui::size(px(570.), px(410.)));
    set_ui_scale_percent_for_test(cx, &view, 150);
    replace_status(cx, &view, true, |repo| {
        let mut entries = repo.worktree_status_entries().unwrap().to_vec();
        entries[0].kind = FileStatusKind::Untracked;
        entries[1].kind = FileStatusKind::Conflicted;
        entries[1].conflict = Some(gitcomet_core::domain::FileConflictKind::BothModified);
        repo.worktree_status = Loadable::Ready(Arc::new(entries));
        repo.worktree_status_rev += 1;
    });
    let before = repo_ops_rev(&view, cx, REPO);
    open(cx, &view, scope());
    let body = cx.debug_bounds("discard_review_body").unwrap();
    for key in ["pagedown", "down", "up", "pageup", "end"] {
        cx.simulate_keystrokes(key);
        draw_and_drain_test_window(cx);
    }
    let last = cx.debug_bounds("discard_review_row_35").expect("last item");
    assert!(
        last.top() >= body.top() - px(1.) && last.bottom() <= body.bottom() + px(1.),
        "last row {last:?} must be readable in {body:?}"
    );
    cx.simulate_keystrokes("home");
    draw_and_drain_test_window(cx);
    assert!(cx.debug_bounds("discard_review_row_35").is_none());
    cx.simulate_keystrokes("escape");
    draw_and_drain_test_window(cx);
    assert!(popover_kind(cx, &view).is_none());
    drain_store_worker(&view, cx);
    assert_eq!(repo_ops_rev(&view, cx, REPO), before);
}

#[gpui::test]
fn discard_review_does_not_offer_a_retry_loop_for_a_vanished_file(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs", "src/b.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    replace_status(cx, &view, true, |repo| {
        let mut entries = repo.worktree_status_entries().unwrap().to_vec();
        entries.remove(0);
        repo.worktree_status = Loadable::Ready(Arc::new(entries));
        repo.worktree_status_rev += 1;
    });
    assert_refused(cx, &view, "discard_changes_go");
    assert!(cx.debug_bounds("discard_review_notice").is_some());
    assert!(cx.debug_bounds("discard_review_again").is_none());
}

#[gpui::test]
fn discard_review_waits_for_status_and_handles_a_late_busy_publication(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    replace_status(cx, &view, false, |repo| repo.commit_in_flight = 1);
    assert_refused(cx, &view, "discard_changes_go");
    assert!(cx.debug_bounds("discard_review_notice").is_some());
    replace_status(cx, &view, true, |repo| {
        repo.commit_in_flight = 0;
        repo.worktree_status = Loadable::Error("Cannot read index".to_string());
        repo.worktree_status_rev += 1;
    });
    assert_refused(cx, &view, "discard_changes_go");
    assert!(cx.debug_bounds("discard_review_error").is_some());
    assert!(cx.debug_bounds("discard_review_again").is_some());
}

#[gpui::test]
fn discard_review_denies_linked_and_read_only_panes(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    for linked in [true, false] {
        cx.update(|_, app| {
            let renderer = view.read(app).diff_renderer.clone();
            renderer.update(app, |pane, _| {
                pane.store.set_linked(linked);
                if !linked {
                    pane.store.disable_commands();
                }
            });
            view.read(app).popover_host.clone().update(app, |host, cx| {
                host.bind_diff_pane(renderer, cx);
            });
        });
        open(cx, &view, file(Some("src/a.rs")));
        assert_refused(cx, &view, "discard_changes_go");
        assert!(cx.debug_bounds("discard_review_notice").is_some());
        click(cx, &view, "discard_changes_cancel");
    }
}
