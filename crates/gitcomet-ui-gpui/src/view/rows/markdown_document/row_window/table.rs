//! A tall text table shares its column proportions across every viewport.
//! Inspecting only mounted rows would move a column when a wider cell appears.
//! Small grids and cells with pictures keep their native intrinsic sizing.

use super::*;

pub(in super::super) struct TableTracks {
    widths: Vec<Pixels>,
    striped: Vec<bool>,
    compact: Pixels,
}

impl TableTracks {
    fn build(rows: &RowRun<'_>, context: &MarkdownDocumentContext) -> Option<Self> {
        let mut widths = Vec::<Pixels>::new();
        let mut striped = Vec::with_capacity(rows.range.len());
        let mut stripe = false;
        let font = scaled(MARKDOWN_PREVIEW_BASE_FONT_PX, context);
        let padding = scaled(TABLE_CELL_PAD_X_PX, context) * 2. + px(1.);
        let minimum = padding + font;
        for (_, row) in rows.iter() {
            let table = row.table.as_ref()?;
            let header = matches!(
                row.kind,
                MarkdownPreviewRowKind::TableRow { is_header: true }
            );
            striped.push(!header && stripe);
            if !header {
                stripe = !stripe;
            }
            if table.cells.len() > widths.len() {
                widths.resize(table.cells.len(), minimum);
            }
            for (cell, width) in table.cells.iter().zip(&mut widths) {
                if !cell.content.is_empty() {
                    return None;
                }
                // Leave room for digits and semibold headers. Text still
                // wraps and its measured row height replaces the estimate.
                let text = row.text.get(cell.range.clone())?;
                for line in text.lines() {
                    let ems = line
                        .chars()
                        .map(|ch| if ch.is_ascii() { 0.63 } else { 1. })
                        .sum::<f32>();
                    *width = (*width).max(padding + font * ems);
                }
            }
        }
        Some(Self {
            widths,
            striped,
            compact: padding + font * 4.,
        })
    }

    pub(in super::super) fn columns(&self) -> usize {
        self.widths.len()
    }

    pub(in super::super) fn minimum_width(&self) -> Pixels {
        self.widths
            .iter()
            .fold(px(2.), |sum, width| sum + (*width).min(self.compact))
    }

    pub(in super::super) fn cell(&self, cell: gpui::Div, column: usize) -> gpui::Div {
        // One long description should not force short keys to wrap.
        cell.min_w(self.widths[column].min(self.compact))
            .flex_basis(self.widths[column])
            .flex_shrink(1.)
    }
}

pub(in super::super) struct TableWindow {
    layout: Rc<RowLayout>,
    window: MarkdownWindow,
    tracks: Rc<TableTracks>,
}

impl TableWindow {
    pub(in super::super) fn plan(
        rows: &RowRun<'_>,
        context: &MarkdownDocumentContext,
    ) -> Option<Self> {
        let estimate = scaled(MARKDOWN_PREVIEW_BASE_FONT_PX, context) * 1.5
            + scaled(TABLE_CELL_PAD_Y_PX, context) * 2.
            + px(1.);
        let (layout, window) = row_window(rows, context, |_, _| estimate)?;
        let tracks = Rc::clone(
            layout
                .tracks
                .get_or_init(|| TableTracks::build(rows, context).map(Rc::new))
                .as_ref()?,
        );
        Some(Self {
            layout,
            window,
            tracks,
        })
    }

    pub(in super::super) fn tracks(&self) -> &TableTracks {
        &self.tracks
    }

    pub(in super::super) fn render(
        &self,
        grid: gpui::Div,
        context: &MarkdownDocumentContext,
        mut line: impl FnMut(gpui::Div, usize, usize, bool) -> gpui::Div,
    ) -> gpui::Div {
        let width = self
            .tracks
            .widths
            .iter()
            .copied()
            .fold(px(2.), |a, b| a + b);
        let column = windowed_column(context, &self.layout.column, &self.window, |ix| {
            line(
                div()
                    .flex()
                    .flex_none()
                    .items_stretch()
                    .w_full()
                    .min_w(px(0.)),
                ix,
                self.layout.rows[ix],
                self.tracks.striped[ix],
            )
            .into_any_element()
        });
        grid.flex().flex_col().w(width).child(column.flex_none())
    }
}
