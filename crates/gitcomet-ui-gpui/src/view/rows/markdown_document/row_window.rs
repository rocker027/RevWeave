//! Window the rows of a tall block without splitting the block itself.
//! This preserves continuous code shells and keeps a split diff's alignment
//! padding at the end of the band, never between rows.

use super::*;

mod table;
pub(super) use table::TableWindow;

pub(super) struct RowLayout {
    column: MarkdownDocumentLayoutCache,
    /// Document indices without the other side's alignment padding.
    rows: Vec<usize>,
    code_width: Cell<Option<Pixels>>,
    tracks: std::cell::OnceCell<Option<Rc<table::TableTracks>>>,
}

fn row_window(
    rows: &RowRun<'_>,
    context: &MarkdownDocumentContext,
    estimate: impl Fn(usize, Option<Pixels>) -> Pixels,
) -> Option<(Rc<RowLayout>, MarkdownWindow)> {
    // A short block already fits in the enclosing column's overscan.
    if rows.range.len() <= 64 {
        return None;
    }
    let scroll = context.scroll.as_ref()?;
    let (block, key) = {
        let mut parent = context.layout.0.borrow_mut();
        let key = parent.index.key()?.clone();
        let block = Rc::clone(
            parent
                .row_layouts
                .entry((context.text_region, rows.range.start))
                .or_insert_with(|| {
                    Rc::new(RowLayout {
                        column: Default::default(),
                        code_width: Cell::new(None),
                        tracks: Default::default(),
                        rows: rows.iter().map(|(ix, _)| ix).collect(),
                    })
                }),
        );
        // Both sides of the diff share the same scroll offset. Only the
        // block crossing the top of the viewport may compensate for heights
        // measured above it, and only once per frame.
        {
            let mut child = block.column.0.borrow_mut();
            let y = -scroll.offset().y - child.top;
            if child.anchor.is_some()
                && !parent.row_anchor_claimed
                && !context.row_boxes.0.paused.get()
                && y >= px(0.)
                && y < child.index.remaining(0)
            {
                parent.row_anchor_claimed = true;
            } else {
                child.anchor = None;
            }
        }
        (block, key)
    };
    let target = context
        .reveal
        .pending()
        .and_then(|row| block.rows.binary_search(&row).ok());
    let window = block
        .column
        .plan(key, block.rows.len(), Some(scroll), target, |ix, width| {
            (estimate(block.rows[ix], width), false)
        });
    Some((block, window))
}

pub(super) fn list(
    tab_width: usize,
    rows: &RowRun<'_>,
    context: &MarkdownDocumentContext,
    indent_base: u8,
) -> Option<AnyElement> {
    let (block, window) = row_window(rows, context, |row, width| {
        estimated_block_height(
            rows.document,
            &MarkdownBlock::List(row..row + 1),
            context,
            width,
        )
    })?;
    Some(
        windowed_column(context, &block.column, &window, |ix| {
            let row_ix = block.rows[ix];
            let row = &rows.document.rows[row_ix];
            render_marked_row(
                tab_width,
                row_ix,
                row,
                row.indent_level.saturating_sub(indent_base),
                context,
            )
        })
        .into_any_element(),
    )
}

/// A zero-height child that gives the code block its intrinsic width. Measure
/// with the exact editor font, expanded tabs and syntax runs once, then keep
/// only the number. The widest line can be thousands of rows away.
#[derive(gpui::IntoElement)]
struct CodeWidth {
    layout: Rc<RowLayout>,
    lines: Vec<crate::view::CachedDiffStyledText>,
}

impl gpui::RenderOnce for CodeWidth {
    fn render(self, window: &mut Window, _: &mut App) -> impl gpui::IntoElement {
        let style = window.text_style();
        let font = style.font_size.to_pixels(window.rem_size());
        let line = window.pixel_snap(style.line_height.to_pixels(font.into(), window.rem_size()));
        let mut width = px(0.);
        for text in self.lines {
            let runs = crate::text_runs::text_runs_for_highlights(
                text.text.as_ref(),
                &style,
                &text.highlights,
            );
            if let Ok(shaped) = window
                .text_system()
                .shape_text(text.text, font, &runs, None, None)
            {
                width = width.max(shaped.size(line).width);
            }
        }
        self.layout.code_width.set(Some(width));
        width_spacer(width)
    }
}

fn width_spacer(width: Pixels) -> gpui::Div {
    div().flex_none().w(width).h(px(0.))
}

pub(super) fn code(
    tab_width: usize,
    rows: &RowRun<'_>,
    context: &MarkdownDocumentContext,
    body: gpui::Div,
) -> gpui::Div {
    let render = |row_ix, row| {
        recorded(
            row_shell(row_ix, row, context).child(render_row_line(tab_width, row_ix, row, context)),
            MarkdownBoxKind::Row(row_ix),
            context,
        )
    };
    let line_height = scaled(MARKDOWN_PREVIEW_BASE_FONT_PX, context) * 1.5;
    let Some((layout, window)) = row_window(rows, context, |_, _| line_height) else {
        return body.children(rows.iter().map(|(ix, row)| render(ix, row)));
    };
    let body = match layout.code_width.get() {
        Some(width) => body.child(width_spacer(width)),
        None => body.child(CodeWidth {
            layout: Rc::clone(&layout),
            lines: rows
                .iter()
                .map(|(_, row)| {
                    crate::view::rows::history::markdown_preview_row_styled_text(
                        tab_width,
                        context.theme,
                        row,
                    )
                })
                .collect(),
        }),
    };
    body.child(
        windowed_column(context, &layout.column, &window, |ix| {
            let row = layout.rows[ix];
            render(row, &rows.document.rows[row])
        })
        .flex_none(),
    )
}
