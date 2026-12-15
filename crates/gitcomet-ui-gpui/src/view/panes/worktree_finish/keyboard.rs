//! Match the visual order of the setup list and the execution order of the queue.
use super::*;

pub(super) fn navigate(
    this: &mut WorktreeFinishView,
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let key = &event.keystroke;
    if key.modifiers.modified() || !matches!(key.key.as_str(), "up" | "down" | "home" | "end") {
        return false;
    }
    let (paths, current, selected_count) = match &this.route {
        Some((_, WorktreePopoverKind::FinishQueue { run_id })) => {
            let Some(run) = this
                .state
                .worktree_finish_runs
                .iter()
                .find(|run| run.id == *run_id)
            else {
                return false;
            };
            let current = queue::selected_source(run, this.selected_path.as_deref());
            let paths: Vec<_> = run.sources.iter().map(|s| &s.path).collect();
            (paths, current, run.sources.len())
        }
        Some((_, WorktreePopoverKind::FinishSetup { .. })) => {
            let Some(draft) = &this.worktree_finish_setup else {
                return false;
            };
            if draft.target_picker_anchor.is_some()
                || draft.verb_menu.is_some()
                || this
                    .worktree_finish_squash_input
                    .read(cx)
                    .focus_handle()
                    .is_focused(window)
            {
                return false;
            }
            let rows = draft.display_rows();
            let selected = rows.iter().take_while(|(_, row)| row.selected).count();
            let current = rows
                .iter()
                .position(|(_, row)| Some(&row.path) == this.selected_path.as_ref());
            (
                rows.into_iter().map(|(_, row)| &row.path).collect(),
                current,
                selected,
            )
        }
        _ => return false,
    };
    let Some(last) = paths.len().checked_sub(1) else {
        return false;
    };
    let next = match key.key.as_str() {
        "up" => current.map_or(last, |i| i.saturating_sub(1)),
        "down" => current.map_or(0, |i| (i + 1).min(last)),
        "home" => 0,
        _ => last,
    };
    this.selected_path = Some(paths[next].clone());
    if let Some(draft) = this.worktree_finish_setup.as_mut() {
        draft.editing_squash_row = None;
    }
    match (&this.route, this.worktree_finish_setup.as_ref()) {
        // The plan list puts the target row and group headers between rows.
        (Some((_, WorktreePopoverKind::FinishSetup { .. })), Some(draft)) => this
            .sources_scroll
            .scroll_to_item(super::plan::scroll_index(draft, next)),
        _ => this
            .sources_scroll
            .scroll_to_item(next + usize::from(selected_count > 0 && next >= selected_count)),
    }
    window.focus(&this.focus, cx);
    cx.notify();
    true
}
