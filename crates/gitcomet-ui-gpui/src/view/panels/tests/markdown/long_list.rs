use super::*;

fn list_preview(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::super::GitCometView>,
    len: usize,
) -> RenderedPreviewFixture {
    let source = (1..=len)
        .map(|ix| format!("{ix}. Task number {ix}\n"))
        .collect::<String>();
    let fixture = RenderedPreviewFixture::open(
        cx,
        view,
        gitcomet_state::model::RepoId(19816),
        "markdown_long_list",
        &source,
    );
    assert_eq!(fixture.document.rows.len(), len);
    fixture
}

fn list_frame(cx: &mut gpui::VisualTestContext) -> usize {
    crate::view::rows::take_markdown_flow_texts_built_for_tests();
    cx.update(|window, app| {
        window.refresh();
        let _ = window.draw(app);
    });
    crate::view::rows::take_markdown_flow_texts_built_for_tests()
}

#[gpui::test]
fn a_single_long_list_only_builds_text_near_the_viewport(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let fixture = list_preview(cx, &view, 1200);
    let built = list_frame(cx);
    assert!((1..=300).contains(&built), "built {built} out of 1200 rows");
    let marker = |ix| leaked_selector(format!("markdown_preview_marker_{ix}"));
    let mut bounds = |ix| cx.debug_bounds(marker(ix)).expect("numbered row");
    let step = bounds(15).top() - bounds(14).top();
    assert!(step > px(0.));
    assert!((bounds(16).top() - bounds(15).top() - step).abs() < px(0.5));
    assert!(cx.debug_bounds("markdown_preview_block_gap_1").is_none());

    // Search can still jump to an unbuilt row. The other rows retain their
    // source indices when selecting and copying the entire document.
    let target = fixture.row_ix("Task number 1121");
    assert!(cx.debug_bounds(marker(target)).is_none());
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.markdown_interaction.reveal.request(target);
                cx.notify();
            });
    });
    draw_frames(cx, 5);
    cx.update(|window, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                let viewport = pane.worktree_preview_scroll.0.borrow().base_handle.bounds();
                let hit = pane
                    .diff_text_hitbox_bounds_for_tests(target, DiffTextRegion::Inline)
                    .expect("the requested item is drawn");
                assert!(hit.bottom() > viewport.top() && hit.top() < viewport.bottom());
                pane.select_all_diff_text(window, cx);
                pane.copy_selected_diff_text_to_clipboard(cx);
                let copied = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap();
                assert_eq!(copied.matches("Task number ").count(), 1200);
                assert!(copied.ends_with("Task number 1200"));
            });
    });
    assert!(list_frame(cx) <= 300);
    fixture.cleanup();
}

#[gpui::test]
fn both_diff_modes_window_lists_without_padding_between_items(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1300.), px(720.)));
    let old = (0..720)
        .map(|ix| format!("- Row {ix}\n"))
        .collect::<String>();
    let new = old
        .replace("- Row 13\n", "- Extra\n- Row 13\n")
        .replace("- Row 675\n", "- Final insertion\n- Row 675\n");
    let workdir = open_rendered_markdown_diff_in(
        cx,
        &view,
        gitcomet_state::model::RepoId(19817),
        "markdown_long_diff_list",
        &old,
        &new,
        DiffViewMode::Split,
    );
    let split = list_frame(cx);
    let (target, inline_target) = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        let gitcomet_state::model::Loadable::Ready(diff) = &pane.diff_markdown.preview else {
            panic!("missing diff")
        };
        assert_eq!(diff.bands.len(), 1, "the list stays aligned as one band");
        let row = |text| {
            let ix = row_ix_with_text(&diff.old, text);
            pane.diff_text_hitbox_bounds_for_tests(ix, DiffTextRegion::SplitLeft)
                .expect("left row in view")
                .top()
        };
        let step = row("Row 12") - row("Row 11");
        assert!(step > px(0.));
        assert!((row("Row 13") - row("Row 12") - step).abs() < px(0.5));
        (
            row_ix_with_text(&diff.new, "Final insertion"),
            row_ix_with_text(&diff.inline, "Final insertion"),
        )
    });
    for (mode, region, ix) in [
        (DiffViewMode::Split, DiffTextRegion::SplitRight, target),
        (DiffViewMode::Inline, DiffTextRegion::Inline, inline_target),
    ] {
        cx.update(|_, app| {
            view.read(app)
                .diff_renderer
                .clone()
                .update(app, |pane, cx| {
                    pane.diff_view = mode;
                    pane.diff_scroll
                        .0
                        .borrow()
                        .base_handle
                        .set_offset(point(px(0.), px(0.)));
                    pane.markdown_interaction.reveal.request(ix);
                    cx.notify();
                });
        });
        draw_frames(cx, 5);
        cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            let viewport = pane.diff_scroll.0.borrow().base_handle.bounds();
            let hit = pane
                .diff_text_hitbox_bounds_for_tests(ix, region)
                .expect("target drawn");
            assert!(
                hit.bottom() > viewport.top() && hit.top() < viewport.bottom(),
                "{region:?} {hit:?} outside {viewport:?}"
            );
        });
    }
    let inline = list_frame(cx);
    assert!(
        (1..=500).contains(&split) && (1..=300).contains(&inline),
        "split built {split} rows and inline built {inline}"
    );
    std::fs::remove_dir_all(workdir).unwrap();
}

#[gpui::test]
fn revealing_a_task_in_another_list_tracks_the_right_item_after_reflow(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1300.), px(780.)));
    let mut source = String::new();
    for section in ["Tuesday", "Wednesday"] {
        source.push_str(&format!("## {section}\n\n"));
        for ix in 1..=900 {
            source.push_str(&format!("- [ ] {section} {ix}\n"));
            if ix % 5 == 0 {
                source.push_str(&format!("  - {}\n", "some longer details ".repeat(8)));
            }
        }
        source.push_str("\n---\n\n");
    }
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19817),
        "two_task_lists",
        &source,
    );
    let first = fixture.row_ix("Tuesday 73");
    let last = fixture.row_ix("Wednesday 845");
    for (width, ix) in [(1300., last), (930., first), (930., last), (1400., first)] {
        cx.simulate_resize(gpui::size(px(width), px(780.)));
        cx.update(|_, app| {
            view.read(app)
                .diff_renderer
                .clone()
                .update(app, |pane, cx| {
                    pane.markdown_interaction.reveal.request(ix);
                    cx.notify();
                });
        });
        draw_frames(cx, 7);
        let checkbox = cx
            .debug_bounds(leaked_selector(format!("markdown_task_checkbox_{ix}")))
            .unwrap_or_else(|| panic!("task {ix} not drawn at width {width}"));
        cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            let viewport = pane.worktree_preview_scroll.0.borrow().base_handle.bounds();
            let hit = pane
                .diff_text_hitbox_bounds_for_tests(ix, DiffTextRegion::Inline)
                .unwrap_or_else(|| panic!("no text at row {ix}"));
            assert!(
                viewport.contains(&checkbox.center()),
                "task {ix} at {checkbox:?} outside {viewport:?} at width {width}"
            );
            assert!(
                checkbox.right() <= hit.left()
                    && hit.top() < checkbox.bottom()
                    && hit.bottom() > checkbox.top()
            );
        });
        assert!((1..=360).contains(&list_frame(cx)));
    }
    fixture.cleanup();
}

#[gpui::test]
#[ignore = "measure a real flowing list frame with the text backend"]
fn timing_markdown_long_list(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let len = std::env::var("GITCOMET_BENCH_LIST_ROWS")
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or(1200);
    let fixture = list_preview(cx, &view, len);
    let scroll = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        pane.worktree_preview_scroll.0.borrow().base_handle.clone()
    });
    assert!(scroll.max_offset().y > px(4000.));
    for sample in 0..22 {
        set_scroll_handle_offset(&scroll, point(px(0.), -px(48. * sample as f32)));
        let started = std::time::Instant::now();
        let built = list_frame(cx);
        let elapsed = started.elapsed();
        assert!(built > 0);
        assert!(cx.debug_bounds("markdown_preview_marker_60").is_some());
        eprintln!(
            "markdown list sample={sample} rows={len} built={built} elapsed_ns={}",
            elapsed.as_nanos()
        );
    }
    fixture.cleanup();
}

#[gpui::test]
#[ignore = "measure wheel dispatch, layout and drawing with cached views"]
fn timing_markdown_list_wheel(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let len = std::env::var("GITCOMET_BENCH_LIST_ROWS")
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or(1200);
    let started = std::time::Instant::now();
    let fixture = list_preview(cx, &view, len);
    let setup = started.elapsed();
    let _cached_views = crate::view::enable_stable_cached_views_for_test();
    let scroll = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        pane.worktree_preview_scroll.0.borrow().base_handle.clone()
    });
    let position = cx
        .debug_bounds("markdown_preview_text_box_0")
        .expect("first row")
        .center();
    assert!(scroll.max_offset().y > px(1500.));
    eprintln!(
        "markdown list setup rows={len} elapsed_ns={}",
        setup.as_nanos()
    );
    for sample in 0..22 {
        let before = scroll.offset().y;
        crate::view::rows::take_markdown_flow_texts_built_for_tests();
        let started = std::time::Instant::now();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-48.))),
            ..Default::default()
        });
        cx.update(|window, app| {
            let _ = window.draw(app);
        });
        let elapsed = started.elapsed();
        let built = crate::view::rows::take_markdown_flow_texts_built_for_tests();
        let after = scroll.offset().y;
        assert!(
            after < before && built > 0,
            "wheel {sample} {before:?} -> {after:?}, built {built}"
        );
        eprintln!(
            "markdown wheel sample={sample} rows={len} built={built} offset={} elapsed_ns={}",
            f32::from(after),
            elapsed.as_nanos()
        );
    }
    fixture.cleanup();
}
