//! Dragging a source by its grip to reorder the plan or take it out of it.
use super::super::setup::scroll_to_focus;
use super::*;
use std::path::PathBuf;

/// Moves the dragged source to `slot` in the plan, adding it when needed.
/// `None` takes it out of the plan.
pub(in crate::view) fn place_source(
    this: &mut WorktreeFinishView,
    dragged: &Path,
    slot: Option<usize>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(draft) = this.worktree_finish_setup.as_ref() else {
        return;
    };
    let Some(index) = row_index(draft, dragged) else {
        return;
    };
    let selected = draft.rows[index].selected;
    if slot.is_some() != selected {
        set_verb(
            this,
            index,
            if slot.is_some() {
                Verb::Finish
            } else {
                Verb::Skip
            },
            cx,
        );
    }
    let Some(slot) = slot else {
        return;
    };
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    let slots: Vec<usize> = draft
        .rows
        .iter()
        .enumerate()
        .filter_map(|(ix, row)| row.selected.then_some(ix))
        .collect();
    let Some(from) = slots.iter().position(|&ix| draft.rows[ix].path == dragged) else {
        return;
    };
    let to = slot.min(slots.len() - 1);
    if from == to {
        return;
    }
    let mut ordered: Vec<SetupSourceRow> = slots.iter().map(|&ix| draft.rows[ix].clone()).collect();
    let moved = ordered.remove(from);
    ordered.insert(to, moved);
    for (ix, row) in slots.into_iter().zip(ordered) {
        draft.rows[ix] = row;
    }
    draft.editing_squash_row = None;
    this.selected_path = Some(dragged.to_path_buf());
    scroll_to_focus(this);
    trigger_preview_if_needed(this);
    cx.notify();
}

#[derive(Clone)]
pub(in crate::view) struct SourceDrag {
    pub(super) path: PathBuf,
}

pub(super) struct SourceDragPreview {
    pub(super) theme: AppTheme,
    pub(super) label: String,
}

impl Render for SourceDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
        div()
            .w(scaled_px(260.0))
            .px_2()
            .py_1()
            .rounded(px(theme.radii.row))
            .bg(theme.colors.surface.raised)
            .border_1()
            .border_color(with_alpha(theme.colors.accent.foreground, 0.6))
            .text_size(theme.ui_text(13.0))
            .truncate()
            .child(self.label.clone())
    }
}
