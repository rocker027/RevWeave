use super::*;

pub(super) fn find(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::super::GitCometView>,
    query: &str,
) {
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.diff_search_active = true;
                pane.diff_search_query = query.to_owned().into();
                pane.diff_search_input
                    .update(cx, |input, cx| input.set_text(query, cx));
                pane.diff_search_recompute_matches_and_scroll_to_first();
                cx.notify();
            });
    });
    draw_frames(cx, 7);
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert_eq!(pane.diff_search_matches.len(), 1, "matches for {query}");
    });
}

#[gpui::test]
fn a_prose_match_only_requests_a_vertical_reveal(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19827),
        "prose_reveal",
        &format!("{}\n\nLast paragraph here.\n", "Some text.\n\n".repeat(220)),
    );
    let ix = fixture.row_ix("Last paragraph here.");
    cx.update(|window, app| {
        view.read(app).diff_renderer.clone().update(app, |pane, _| {
            pane.diff_search_active = true;
            pane.diff_search_query = "paragraph".into();
            pane.diff_search_recompute_matches_and_scroll_to_first();
            assert_eq!(pane.markdown_interaction.reveal.pending(), Some(ix));
            pane.apply_pending_diff_search_horizontal_reveal(window);
            assert!(pane.diff_search_horizontal_reveal.is_none());
            assert_eq!(pane.markdown_interaction.reveal.pending(), Some(ix));
        });
    });
    fixture.cleanup();
}

#[gpui::test]
fn code_search_exposes_the_hit_then_leaves_the_reader_in_control(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let far = format!("\t{}\tfar_result", "寬字 xyz ".repeat(70));
    let source = format!("```text\n{}near_result\n{far}\n```\n", "line\n".repeat(430));
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19820),
        "wide_search_code",
        &source,
    );
    let target = fixture.row_ix(&far);
    let shell = cx.debug_bounds("markdown_preview_code_shell_0").unwrap();
    let far_box = leaked_selector(format!("markdown_preview_text_box_{target}"));
    assert!(cx.debug_bounds(far_box).is_none());
    find(cx, &view, "far_result");
    let visible = cx
        .debug_bounds(far_box)
        .expect("search brought the far line into view");
    assert!(visible.size.width > shell.size.width * 2.);
    assert!(
        visible.right() <= shell.right() + px(1.) && visible.right() > shell.left(),
        "the matching suffix remains outside the code viewport: {visible:?} {shell:?}"
    );
    let viewport = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert!(pane.diff_search_horizontal_reveal.is_none());
        pane.worktree_preview_scroll.0.borrow().base_handle.bounds()
    });
    assert!(
        visible.top() >= viewport.top() && visible.bottom() <= viewport.bottom(),
        "the final line must be visible before panning it: {visible:?} {viewport:?}"
    );
    let position = point(shell.center().x, visible.center().y);
    cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(120.), px(0.))),
        ..Default::default()
    });
    draw_frames(cx, 4);
    let moved = cx.debug_bounds(far_box).expect("manual pan");
    assert!(
        moved.left() > visible.left() + px(60.),
        "manual pan from {visible:?} to {moved:?} in {viewport:?}"
    );
    find(cx, &view, "near_result");
    let near = cx
        .debug_bounds(leaked_selector(format!(
            "markdown_preview_text_box_{}",
            target - 1
        )))
        .unwrap();
    assert!(near.left() >= shell.left() && near.right() < shell.right());
    fixture.cleanup();
}

#[gpui::test]
fn a_match_in_the_last_column_reveals_the_table_without_panning_the_document(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1050.), px(720.)));
    let source = format!(
        "{} H |\n{} - |\n{} QZ |\n\nEnd.\n",
        "| H ".repeat(44) + "|",
        "| --- ".repeat(44) + "|",
        "| v ".repeat(44) + "|"
    );
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19821),
        "wide_search_table",
        &source,
    );
    let cell = "markdown_preview_cell_box_1_44";
    let end = leaked_selector(format!(
        "markdown_preview_text_box_{}",
        fixture.row_ix("End.")
    ));
    let origin = cx.debug_bounds(end).unwrap().left();
    let viewport = cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .read(app)
            .worktree_preview_scroll
            .0
            .borrow()
            .base_handle
            .bounds()
    });
    let before = cx.debug_bounds(cell).expect("last table cell");
    let previous = cx.debug_bounds("markdown_preview_cell_box_1_43").unwrap();
    let limit = cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .read(app)
            .worktree_markdown
            .block_scrolls
            .max_scroll_for_tests(0)
    });
    assert!(
        previous.right() <= before.left() + px(0.5)
            && before.left() > viewport.right()
            && limit.is_some_and(|x| x >= before.right() - viewport.right()),
        "adjacent cells {previous:?} {before:?}, viewport {viewport:?}, scroll range {limit:?}"
    );
    find(cx, &view, "QZ");
    let after = cx.debug_bounds(cell).expect("matching table cell");
    assert!(viewport.contains(&after.center()), "{after:?} {viewport:?}");
    assert_eq!(cx.debug_bounds(end).unwrap().left(), origin);
    fixture.cleanup();
}

#[gpui::test]
fn the_last_task_stays_in_view_until_the_reader_scrolls_back(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1100.), px(720.)));
    let source = format!(
        "{}- [ ] final task\n",
        "- [ ] text\n- [x] another line with a few words and some extra wrapping\n".repeat(460)
    );
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19823),
        "last_search_task",
        &source,
    );
    find(cx, &view, "final task");
    let ix = fixture.row_ix("final task");
    let hit = cx
        .debug_bounds(leaked_selector(format!("markdown_task_checkbox_{ix}")))
        .expect("last checkbox");
    let scroll = cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .read(app)
            .worktree_preview_scroll
            .0
            .borrow()
            .base_handle
            .clone()
    });
    assert!(
        hit.top() >= scroll.bounds().top() && hit.bottom() <= scroll.bounds().bottom(),
        "final task {hit:?} outside {:?}",
        scroll.bounds()
    );
    let before = scroll.offset().y;
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.bounds().center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(120.))),
        ..Default::default()
    });
    draw_frames(cx, 4);
    assert!(scroll.offset().y >= before + px(100.));
    fixture.cleanup();
}

#[gpui::test]
fn split_search_pans_only_the_code_block_that_contains_the_match(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1450.), px(720.)));
    let line = "x".repeat(320);
    let old = format!("```text\nfirst\n{line} OLD_TAG\nlast\n```\n");
    let new = old.replace("OLD_TAG", "NEW_TAG");
    let workdir = open_rendered_markdown_diff_in(
        cx,
        &view,
        gitcomet_state::model::RepoId(19822),
        "split_wide_search",
        &old,
        &new,
        DiffViewMode::Split,
    );
    let lefts = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            [DiffTextRegion::SplitLeft, DiffTextRegion::SplitRight].map(|region| {
                pane.diff_text_hitbox_bounds_for_tests(0, region)
                    .unwrap()
                    .left()
            })
        })
    };
    let [left, right] = lefts(cx);
    find(cx, &view, "NEW_TAG");
    let [same, shifted] = lefts(cx);
    assert_eq!(left, same);
    assert!(shifted < right - px(500.));
    find(cx, &view, "OLD_TAG");
    let [shifted_left, still_right] = lefts(cx);
    assert!(shifted_left < left - px(500.));
    assert_eq!(still_right, shifted);
    std::fs::remove_dir_all(workdir).unwrap();
}
