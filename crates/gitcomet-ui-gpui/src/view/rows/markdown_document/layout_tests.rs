use super::*;
use crate::view::markdown_preview::parse_markdown;

struct LayoutFixture {
    context: MarkdownDocumentContext,
    document: Arc<MarkdownPreviewDocument>,
    blocks: Vec<MarkdownBlock>,
    estimates: Cell<usize>,
}

impl LayoutFixture {
    fn new(source: &str) -> Self {
        let document = Arc::new(parse_markdown(source).expect("preview"));
        Self {
            context: MarkdownDocumentContext {
                scroll: Some(gpui::ScrollHandle::new()),
                ..MarkdownDocumentContext::detached(AppTheme::gitcomet_dark(), 100)
            },
            blocks: markdown_document_blocks(&document),
            document,
            estimates: Cell::new(0),
        }
    }

    fn at(&self, y: f32, target: Option<usize>) -> MarkdownWindow {
        let scroll = self.context.scroll.as_ref().unwrap();
        scroll.set_offset(point(px(0.), px(-y)));
        self.context.layout.plan(
            layout::LayoutKey::new(
                &self.context,
                layout::Source::Document(Arc::downgrade(&self.document)),
                4,
                None,
            ),
            self.blocks.len(),
            Some(scroll),
            target,
            |ix, width| {
                self.estimates.set(self.estimates.get() + 1);
                let gap = if ix == 0 {
                    px(0.)
                } else {
                    gap_above(&self.blocks[ix], &self.context)
                };
                (
                    gap + estimated_block_height(
                        &self.document,
                        &self.blocks[ix],
                        &self.context,
                        width,
                    ),
                    matches!(self.blocks[ix], MarkdownBlock::Diagram(_)),
                )
            },
        )
    }
}

#[test]
fn a_picture_outside_the_window_keeps_native_table_layout() {
    for (count, last, expected) in [
        (64, "last", true),
        (63, "last", false),
        (100, "![alt](photo.png)", false),
    ] {
        let source = format!(
            "| Key | Details |\n| --- | --- |\n{}| End | {last} |\n",
            "| one | ordinary |\n".repeat(count - 1)
        );
        let fixture = LayoutFixture::new(&source);
        assert_eq!(fixture.blocks.len(), 1);
        fixture.at(0., None);
        let rows = RowRun::new(&fixture.document, fixture.blocks[0].row_range());
        assert_eq!(rows.range.len(), count + 1);
        assert_eq!(
            row_window::TableWindow::plan(&rows, &fixture.context).is_some(),
            expected,
            "{count} rows, last cell {last}"
        );
    }
}

#[test]
fn scrolling_does_not_reestimate_the_whole_markdown_document() {
    let fixture = LayoutFixture::new(&"## Chapter\n\nA paragraph with some text.\n\n".repeat(1800));
    assert_eq!(fixture.blocks.len(), 3600);
    let top = fixture.at(0., None);
    assert_eq!(top.flow.start, 0);
    assert!(top.flow.end < 200);
    assert_eq!(fixture.estimates.replace(0), 3600);
    let middle = fixture.at(55_000., None);
    assert!(middle.flow.start > 1000);
    assert!(middle.flow.len() < 200);
    assert_eq!(
        fixture.estimates.get(),
        0,
        "a scroll should reuse the sizes"
    );
    let last = fixture.at(0., Some(3599));
    assert!(last.flow.contains(&3599));
    assert_eq!(
        fixture.estimates.get(),
        0,
        "a reveal should reuse the sizes"
    );
}

#[test]
fn zero_height_items_and_exact_edges_match_a_linear_scan() {
    let fixture = LayoutFixture::new("# Chapter");
    let scroll = fixture.context.scroll.as_ref().unwrap();
    for count in [0, 1, 37, 257] {
        let heights: Vec<_> = (0..count)
            .map(|ix| {
                if ix % 7 < 3 {
                    px(0.)
                } else {
                    px(((ix * 37) % 51) as f32 + 0.25)
                }
            })
            .collect();
        let cache = MarkdownDocumentLayoutCache::default();
        let plan = |target| {
            cache.plan(
                layout::LayoutKey::new(
                    &fixture.context,
                    layout::Source::Document(Arc::downgrade(&fixture.document)),
                    4,
                    None,
                ),
                count,
                Some(scroll),
                target,
                |ix, _| (heights[ix], false),
            )
        };
        let mut offsets = vec![px(0.)];
        for height in &heights {
            offsets.push(*offsets.last().unwrap() + *height);
        }
        scroll.set_offset(point(px(0.), px(0.)));
        let window = plan(None);
        assert_eq!(
            window.flow.end,
            offsets[..count]
                .iter()
                .take_while(|top| **top < px(3600.))
                .count()
        );
        let inner = cache.0.borrow();
        for edge in &offsets {
            for y in [*edge - px(0.125), *edge, *edge + px(0.125)] {
                let at = offsets[1..]
                    .iter()
                    .take_while(|bottom| **bottom <= y)
                    .count();
                let end = offsets[..count].iter().take_while(|top| **top < y).count();
                assert_eq!(inner.index.item_at(y), at);
                assert_eq!(inner.index.end_before(y), end);
                assert_eq!(inner.index.offset(at), offsets[at]);
                assert_eq!(inner.index.remaining(end), offsets[count] - offsets[end]);
            }
        }
        drop(inner);
        if count == 0 {
            assert_eq!(plan(Some(0)).flow, 0..0);
        } else {
            scroll.set_offset(point(px(0.), px(-1_000_000.)));
            assert_eq!(plan(None).flow, count - 1..count);
            assert!(plan(Some(0)).flow.contains(&0));
        }
    }
}

#[test]
fn a_measurement_above_the_window_preserves_the_anchor_and_moves_markers() {
    let fixture = LayoutFixture::new(&"## Chapter\n\nText\n\n".repeat(600));
    let cache = &fixture.context.layout;
    let extents = MarkdownChangeExtents::default();
    let first = fixture.at(18_000., None);
    let changed = first.flow.start;
    assert!(changed > 0);
    cache.record_changes(&extents, fixture.blocks.len(), |ix| {
        (px(5.), u8::from(ix == changed))
    });
    let before = extents.take();
    assert_eq!(before.len(), 1);
    {
        let mut inner = cache.0.borrow_mut();
        let old = inner.index.offset(1);
        assert!(inner.index.record(0, old + px(120.)));
        assert!(!inner.index.record(0, old + px(120.25)));
    }
    let second = fixture.at(18_000., None);
    assert_eq!(second.flow, first.flow);
    assert_eq!(
        fixture.context.scroll.as_ref().unwrap().offset().y,
        px(-18_120.)
    );
    cache.record_changes(&extents, fixture.blocks.len(), |_| {
        panic!("flags are immutable")
    });
    let after = extents.take();
    assert_eq!(after.len(), 1);
    assert!((after[0].0 - before[0].0 - 120.).abs() < 0.01);
    assert!((after[0].1 - before[0].1 - 120.).abs() < 0.01);
    assert_eq!(after[0].2, 1);
    let third = fixture.at(18_120., None);
    assert_eq!(third.leading, second.leading);
    assert_eq!(
        fixture.context.scroll.as_ref().unwrap().offset().y,
        px(-18_120.)
    );
}

#[test]
fn only_unmeasured_diagrams_revisit_their_estimate() {
    let fixture = LayoutFixture::new("First\n\nSecond\n\nThird");
    let cache = &fixture.context.layout;
    let visits = Cell::new(0);
    let frame = |height| {
        cache.plan(
            layout::LayoutKey::new(
                &fixture.context,
                layout::Source::Document(Arc::downgrade(&fixture.document)),
                4,
                None,
            ),
            3,
            None,
            None,
            |ix, _| {
                visits.set(visits.get() | (1 << ix));
                if ix == 1 {
                    (px(height), true)
                } else {
                    (px(10.), false)
                }
            },
        );
        f32::from(cache.0.borrow().index.offset(3))
    };
    assert_eq!(frame(30.), 50.);
    assert_eq!(visits.replace(0), 0b111);
    assert_eq!(frame(60.), 80.);
    assert_eq!(visits.replace(0), 0b010);
    assert!(cache.0.borrow_mut().index.record(1, px(70.)));
    assert_eq!(frame(120.), 90.);
    assert_eq!(visits.get(), 0);
    cache.0.borrow_mut().index.reflow();
    assert_eq!(frame(120.), 140.);
    assert_eq!(visits.replace(0), 0b111);
}

#[test]
fn new_document_size_or_metrics_drop_previous_measurements() {
    let mut fixture = LayoutFixture::new("## One\n\nFirst");
    let cache = fixture.context.layout.clone();
    let first = fixture.at(0., None);
    assert_eq!(fixture.estimates.replace(0), 2);
    assert!(cache.0.borrow_mut().index.record(0, px(101.)));
    let mut generation = first.generation;
    for change in 0..3 {
        match change {
            0 => fixture.context.ui_scale_percent = 150,
            1 => fixture.context.editor_font_family = "Different font".into(),
            _ => fixture.context.flush_left = true,
        }
        let next = fixture.at(0., None);
        assert_ne!(next.generation, generation);
        assert_eq!(fixture.estimates.replace(0), 2);
        assert!(!cache.0.borrow().index.measured(0));
        generation = next.generation;
        assert!(cache.0.borrow_mut().index.record(0, px(101.)));
    }
    {
        let mut inner = cache.0.borrow_mut();
        inner.width = Some(px(450.));
        inner.top = px(17.);
        inner.index.reflow();
    }
    let resized = fixture.at(0., None);
    assert_eq!(resized.generation, generation);
    assert_eq!(fixture.estimates.replace(0), 2);
    let old = Arc::downgrade(&fixture.document);
    fixture.document = Arc::new(parse_markdown("## Two\n\nOther").unwrap());
    fixture.blocks = markdown_document_blocks(&fixture.document);
    assert!(
        old.upgrade().is_none(),
        "the index should not own the document"
    );
    let other = fixture.at(0., None);
    assert_ne!(other.generation, generation);
    assert_eq!(fixture.estimates.get(), 2);
    let inner = cache.0.borrow();
    assert_eq!(inner.width, None);
    assert_eq!(inner.top, px(0.));
}

#[test]
fn a_split_resize_and_a_mode_switch_reflow_the_same_diff() {
    let fixture = LayoutFixture::new("## Chapter\n");
    let diff = Arc::new(
        crate::view::markdown_preview::build_markdown_diff_preview("# Title\n", "# Updated\n")
            .unwrap(),
    );
    let cache = &fixture.context.layout;
    let plan = |mode, tab_width, ratio| {
        let source = if mode == DiffViewMode::Split {
            layout::Source::Split(Arc::downgrade(&diff))
        } else {
            layout::Source::Inline(Arc::downgrade(&diff))
        };
        cache
            .plan(
                layout::LayoutKey::new(&fixture.context, source, tab_width, ratio),
                1,
                None,
                None,
                |_, _| (px(28.), false),
            )
            .generation
    };
    let first = plan(DiffViewMode::Split, 4, Some(0.5));
    assert!(cache.0.borrow_mut().index.record(0, px(94.)));
    assert_eq!(first, plan(DiffViewMode::Split, 4, Some(0.5)));
    assert!(cache.0.borrow().index.measured(0));
    let narrow = plan(DiffViewMode::Split, 4, Some(0.2));
    assert_ne!(first, narrow);
    assert!(!cache.0.borrow().index.measured(0));
    let tabs = plan(DiffViewMode::Split, 8, Some(0.2));
    assert_ne!(narrow, tabs);
    assert_ne!(tabs, plan(DiffViewMode::Inline, 8, None));
}

#[test]
#[ignore = "time just the layout plan, excluding parsing, actual layout and painting"]
fn timing_markdown_window_plan() {
    use std::time::Instant;
    let fixture = LayoutFixture::new(&"## Chapter\n\nA paragraph with some text.\n\n".repeat(4000));
    assert_eq!(fixture.blocks.len(), 8000);
    let warm = fixture.at(0., None);
    assert!(warm.flow.contains(&0));
    for sample in 0..42 {
        let y = if sample % 2 == 0 { 195_000. } else { 45_000. };
        fixture.estimates.set(0);
        let started = Instant::now();
        let window = std::hint::black_box(fixture.at(y, None));
        let elapsed = started.elapsed();
        assert!(window.flow.len() < 200 && !window.flow.is_empty());
        assert!(window.flow.start > 1000);
        eprintln!(
            "markdown plan sample={sample} elapsed_ns={} estimates={} start={} end={} measured={}",
            elapsed.as_nanos(),
            fixture.estimates.get(),
            window.flow.start,
            window.flow.end,
            window.measure.len()
        );
    }
}
