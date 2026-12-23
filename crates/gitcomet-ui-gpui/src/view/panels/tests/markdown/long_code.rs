use super::*;

fn code_sample(count: usize) -> (String, String) {
    let wide = format!("\t{}\t{}", "寬字".repeat(60), "W".repeat(120));
    let mut source = format!("```text\n{wide}\n```\n\nReceipt\n\n```text\n");
    for ix in 0..count {
        if ix == count - 36 {
            source.push_str(&wide);
        } else {
            source.push_str(&format!("  row {ix}"));
        }
        source.push('\n');
    }
    source.push_str("```\n");
    (source, wide)
}

#[gpui::test]
fn an_offscreen_line_sets_the_full_scroll_range_of_a_long_code_block(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let (source, wide) = code_sample(1200);
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19818),
        "long_fenced_code",
        &source,
    );
    let first = fixture.row_ix(&wide);
    let second = fixture.row_ix("  row 0");
    let target = second + 1200 - 36;
    assert_eq!(fixture.document.rows[target].text.as_ref(), wide);
    let limits = cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .read(app)
            .worktree_markdown
            .block_scrolls
            .clone()
    });
    let reference = limits.max_scroll_for_tests(first).unwrap();
    assert!(reference > px(500.));
    assert!((reference - limits.max_scroll_for_tests(second).unwrap()).abs() < px(1.));
    crate::view::rows::take_markdown_flow_texts_built_for_tests();
    cx.update(|window, app| {
        window.refresh();
        let _ = window.draw(app);
    });
    let built = crate::view::rows::take_markdown_flow_texts_built_for_tests();
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.markdown_interaction.reveal.request(target);
                cx.notify();
            });
    });
    draw_frames(cx, 6);
    let (position, left) = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        let viewport = pane.worktree_preview_scroll.0.borrow().base_handle.bounds();
        let hit = pane
            .diff_text_hitbox_bounds_for_tests(target, DiffTextRegion::Inline)
            .expect("the widest line is in view");
        assert!(hit.top() < viewport.bottom() && hit.bottom() > viewport.top());
        assert!((reference - limits.max_scroll_for_tests(second).unwrap()).abs() < px(1.));
        (point(viewport.center().x, hit.center().y), hit.left())
    });
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(-96.), px(0.))),
        ..Default::default()
    });
    draw_frames(cx, 3);
    cx.update(|window, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                let hit = pane
                    .diff_text_hitbox_bounds_for_tests(target, DiffTextRegion::Inline)
                    .unwrap();
                assert!(
                    hit.left() < left - px(48.),
                    "the long line should slide under its shell"
                );
                pane.select_all_diff_text(window, cx);
            });
    });
    let copied = copied_preview_selection(cx, &view).expect("selection spans unmounted rows");
    assert_eq!(copied.matches("  row ").count(), 1199);
    assert_eq!(copied.matches(&wide).count(), 2, "copy must preserve tabs");
    assert!(copied.ends_with("  row 1199"));
    assert!(
        (1..=300).contains(&built),
        "built {built} text elements for a 1200-line block"
    );
    fixture.cleanup();
}

#[gpui::test]
fn a_code_diff_can_reveal_an_inserted_line_on_its_own_side_and_inline(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1300.), px(720.)));
    let old = format!(
        "```rust\n{}```\n",
        (0..540)
            .map(|ix| format!("let x_{ix} = {ix};\n"))
            .collect::<String>()
    );
    let new = old.replace("let x_500", "// inserted here\nlet x_500");
    let workdir = open_rendered_markdown_diff_in(
        cx,
        &view,
        gitcomet_state::model::RepoId(19819),
        "code_block_diff",
        &old,
        &new,
        DiffViewMode::Split,
    );
    for (mode, region) in [
        (DiffViewMode::Split, DiffTextRegion::SplitRight),
        (DiffViewMode::Inline, DiffTextRegion::Inline),
    ] {
        let target = cx.update(|_, app| {
            view.read(app)
                .diff_renderer
                .clone()
                .update(app, |pane, cx| {
                    let gitcomet_state::model::Loadable::Ready(diff) = &pane.diff_markdown.preview
                    else {
                        panic!("missing code diff")
                    };
                    let document = if mode == DiffViewMode::Split {
                        &diff.new
                    } else {
                        &diff.inline
                    };
                    let ix = row_ix_with_text(document, "// inserted here");
                    pane.diff_view = mode;
                    pane.diff_scroll
                        .0
                        .borrow()
                        .base_handle
                        .set_offset(point(px(0.), px(0.)));
                    pane.markdown_interaction.reveal.request(ix);
                    cx.notify();
                    ix
                })
        });
        draw_frames(cx, 6);
        crate::view::rows::take_markdown_flow_texts_built_for_tests();
        cx.update(|window, app| {
            window.refresh();
            let _ = window.draw(app);
            let pane = view.read(app).diff_renderer.read(app);
            let viewport = pane.diff_scroll.0.borrow().base_handle.bounds();
            let hit = pane
                .diff_text_hitbox_bounds_for_tests(target, region)
                .expect("the new line should be painted");
            assert!(hit.top() < viewport.bottom() && hit.bottom() > viewport.top());
        });
        let built = crate::view::rows::take_markdown_flow_texts_built_for_tests();
        assert!((1..=500).contains(&built), "{mode:?} built {built}");
    }
    std::fs::remove_dir_all(workdir).unwrap();
}

#[gpui::test]
#[ignore = "measure scroll events over the start of a long fenced code block"]
fn timing_markdown_code_wheel(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let len = std::env::var("GITCOMET_BENCH_CODE_LINES")
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or(1200);
    let (source, _) = code_sample(len);
    let started = std::time::Instant::now();
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19818),
        "markdown_code_wheel",
        &source,
    );
    let setup = started.elapsed();
    let _cached_views = crate::view::enable_stable_cached_views_for_test();
    let row = fixture.row_ix("  row 2");
    assert_eq!(fixture.row_ix(&format!("  row {}", len - 1)), row + len - 3);
    let scroll = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        pane.worktree_preview_scroll.0.borrow().base_handle.clone()
    });
    let position = cx
        .debug_bounds(leaked_selector(format!("markdown_preview_text_box_{row}")))
        .expect("ordinary code line")
        .center();
    assert!(scroll.bounds().contains(&position));
    eprintln!(
        "markdown code setup rows={len} elapsed_ns={}",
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
            "event {sample} {before:?} -> {after:?}, built {built}"
        );
        eprintln!(
            "markdown code sample={sample} rows={len} built={built} offset={} elapsed_ns={}",
            f32::from(after),
            elapsed.as_nanos()
        );
    }
    fixture.cleanup();
}
