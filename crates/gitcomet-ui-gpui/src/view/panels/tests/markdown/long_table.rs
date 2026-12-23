use super::*;

fn long_table(count: usize) -> String {
    let mut text = String::from("| Key | Method | Details | Status |\n| --- | --- | --- | --- |\n");
    for ix in 0..count {
        let details = if ix == count - 17 {
            "A longer explanation that wraps without moving the following column"
        } else {
            "繁中"
        };
        text.push_str(&format!("| R{ix:04} | **open** | {details} | ok |\n"));
    }
    text.push_str("\nEnd.\n");
    text
}

fn table_columns(cx: &mut gpui::VisualTestContext, row: usize) -> [gpui::Bounds<Pixels>; 4] {
    [0, 1, 2, 3].map(|column| {
        cx.debug_bounds(leaked_selector(format!(
            "markdown_preview_cell_box_{row}_{column}"
        )))
        .unwrap_or_else(|| panic!("missing row {row}, column {column}"))
    })
}

fn check_tracks(row: &[gpui::Bounds<Pixels>; 4], reference: &[gpui::Bounds<Pixels>; 4]) {
    for (cell, expected) in row.iter().zip(reference) {
        assert!(
            (cell.left() - expected.left()).abs() < px(1.)
                && (cell.right() - expected.right()).abs() < px(1.),
            "{cell:?} {expected:?}"
        );
        assert_eq!(cell.top(), row[0].top());
        assert_eq!(cell.bottom(), row[0].bottom());
    }
    for pair in row.windows(2) {
        assert!((pair[0].right() - pair[1].left()).abs() < px(1.));
    }
}

#[gpui::test]
fn long_table_uses_stable_tracks_and_copies_rows_outside_the_window(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1230.), px(720.)));
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19824),
        "long_table",
        &long_table(600),
    );
    assert_eq!(
        fixture.document.rows[584].text.as_ref().split('\t').next(),
        Some("R0583")
    );
    let start = table_columns(cx, 0);
    let first = table_columns(cx, 1);
    check_tracks(&first, &start);
    // A long description far below the viewport must not squeeze a short
    // identifier onto multiple lines in an otherwise roomy pane.
    assert!(
        first[0].size.height <= px(42.),
        "short rows wrap unnecessarily: {first:?}"
    );
    crate::view::rows::take_markdown_flow_texts_built_for_tests();
    cx.update(|window, app| {
        window.refresh();
        let _ = window.draw(app);
    });
    let built = crate::view::rows::take_markdown_flow_texts_built_for_tests();
    super::wide_search::find(cx, &view, "R0583");
    let far = table_columns(cx, 584);
    check_tracks(&far, &start);
    check_tracks(&table_columns(cx, 585), &start);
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
        scroll.bounds().contains(&far[0].center()),
        "{far:?} {:?}",
        scroll.bounds()
    );
    cx.simulate_resize(gpui::size(px(1010.), px(720.)));
    draw_frames(cx, 6);
    super::wide_search::find(cx, &view, "R0012");
    let small = table_columns(cx, 13);
    check_tracks(&table_columns(cx, 14), &small);
    assert!(small[3].right() - small[0].left() < start[3].right() - start[0].left());
    assert!(scroll.bounds().contains(&small[0].center()));
    cx.update(|window, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.select_all_diff_text(window, cx);
            });
    });
    let copied = copied_preview_selection(cx, &view).expect("table selected");
    assert_eq!(copied.matches("\topen\t").count(), 600);
    assert!(copied.contains("R0599\topen\t繁中\tok"));
    assert!(
        (1..=800).contains(&built),
        "built {built} cells while displaying a 600-row table"
    );
    fixture.cleanup();
}

#[gpui::test]
fn moving_through_a_long_table_keeps_visible_rows_in_order(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1370.), px(740.)));
    let fixture = RenderedPreviewFixture::open(
        cx,
        &view,
        gitcomet_state::model::RepoId(19825),
        "table_motion",
        &long_table(480),
    );
    let _cached = crate::view::enable_stable_cached_views_for_test();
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
    let first = table_columns(cx, 0);
    let mut previous = 0;
    for _ in 0..18 {
        let before = scroll.offset().y;
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: scroll.bounds().center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-240.))),
            ..Default::default()
        });
        draw_frames(cx, 3);
        assert!(scroll.offset().y < before);
        let (ix, next) = cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            let in_view = (previous..fixture.document.rows.len())
                .filter(|&ix| {
                    pane.diff_text_hitbox_bounds_for_tests(ix, DiffTextRegion::Inline)
                        .is_some_and(|bounds| scroll.bounds().contains(&bounds.center()))
                })
                .take(2)
                .collect::<Vec<_>>();
            assert_eq!(in_view.len(), 2, "blank table at {:?}", scroll.offset());
            (in_view[0], in_view[1])
        });
        assert!(ix > previous);
        assert_eq!(next, ix + 1);
        // Cached paints reuse their hitboxes but do not register fresh
        // debug selectors. Read them only after checking the cached frame.
        cx.update(|window, app| {
            window.refresh();
            let _ = window.draw(app);
        });
        check_tracks(&table_columns(cx, ix), &first);
        previous = ix;
    }
    assert!(previous > 64, "wheel never left the original viewport");
    fixture.cleanup();
}

#[gpui::test]
fn searching_a_changed_column_in_a_tall_table_shows_the_correct_side(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1450.), px(720.)));
    let mut old = String::from("| Key | Method | Details |\n| --- | --- | --- |\n");
    for ix in 0..256 {
        old.push_str(&format!("| R{ix:04} | **open** | OLD{ix:04} |\n"));
    }
    let new = long_table(256).replace(
        "| R0229 | **open** | 繁中 | ok |",
        "| R0229 | **open** | 繁中 | NEW0229 |",
    );
    let workdir = open_rendered_markdown_diff_in(
        cx,
        &view,
        gitcomet_state::model::RepoId(19826),
        "tall_table_diff",
        &old,
        &new,
        DiffViewMode::Split,
    );
    for (mode, region, query, count) in [
        (
            DiffViewMode::Split,
            DiffTextRegion::SplitRight,
            "NEW0229",
            4,
        ),
        (DiffViewMode::Split, DiffTextRegion::SplitLeft, "OLD0042", 3),
        (DiffViewMode::Inline, DiffTextRegion::Inline, "NEW0229", 4),
        (DiffViewMode::Inline, DiffTextRegion::Inline, "OLD0042", 3),
    ] {
        cx.update(|_, app| {
            view.read(app)
                .diff_renderer
                .clone()
                .update(app, |pane, cx| {
                    pane.diff_view = mode;
                    cx.notify();
                });
        });
        draw_frames(cx, 3);
        super::wide_search::find(cx, &view, query);
        let (ix, viewport) = cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            let gitcomet_state::model::Loadable::Ready(diff) = &pane.diff_markdown.preview else {
                panic!("table diff not ready")
            };
            let doc = match region {
                DiffTextRegion::SplitRight => &diff.new,
                DiffTextRegion::SplitLeft => &diff.old,
                _ => &diff.inline,
            };
            let ix = doc
                .rows
                .iter()
                .position(|row| row.text.contains(query))
                .unwrap();
            assert_eq!(doc.rows[ix].table.as_ref().unwrap().cells.len(), count);
            let viewport = pane.diff_scroll.0.borrow().base_handle.bounds();
            let hit = pane
                .diff_text_hitbox_bounds_for_tests(ix, region)
                .unwrap_or_else(|| panic!("missing {query} in {mode:?}"));
            assert!(
                hit.top() < viewport.bottom() && hit.bottom() > viewport.top(),
                "{query} at {hit:?} in {viewport:?}"
            );
            (ix, viewport)
        });
        if mode == DiffViewMode::Inline {
            let cells = (0..count)
                .map(|column| {
                    cx.debug_bounds(leaked_selector(format!(
                        "markdown_preview_cell_box_{ix}_{column}"
                    )))
                    .expect("a visible cell")
                })
                .collect::<Vec<_>>();
            for pair in cells.windows(2) {
                assert_eq!(pair[0].top(), pair[1].top());
                assert!((pair[0].right() - pair[1].left()).abs() < px(1.));
            }
            assert!(viewport.contains(&cells[count - 1].center()));
        }
    }
    std::fs::remove_dir_all(workdir).unwrap();
}
