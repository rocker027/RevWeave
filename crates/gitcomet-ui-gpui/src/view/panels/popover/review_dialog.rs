//! Layout shared by confirmations that need a scrollable explanation and a
//! footer that stays reachable at larger font sizes.
use super::*;
use std::path::Path;

pub(super) struct Size {
    width: Pixels,
    pub(super) body: Pixels,
}

impl Size {
    pub(super) fn new(window: &Window, cx: &mut gpui::Context<PopoverHost>) -> Self {
        let scale = popover_ui_scale(cx);
        let surface = crate::kit::window_chrome::window_surface_bounds(window);
        let margin = scale.px(40.);
        let width = (surface.size.width - margin)
            .max(px(0.))
            .min(DIALOG_540_WIDTH.preferred_px(scale));
        let available = (surface.size.height - margin - scale.px(110.)).max(scale.px(56.));
        Self {
            width,
            body: available,
        }
    }

    pub(super) fn render(
        &self,
        theme: AppTheme,
        title: &'static str,
        body: impl IntoElement,
        cancel: impl IntoElement,
        go: impl IntoElement,
    ) -> gpui::Div {
        div()
            .w(self.width)
            .flex()
            .flex_col()
            .min_w(px(0.))
            .child(popover_title(theme, title))
            .child(popover_rule(theme))
            .child(body)
            .child(popover_rule(theme))
            .child(
                prompt_footer_row()
                    .flex_wrap()
                    .gap_1()
                    .child(cancel)
                    .child(go),
            )
    }
}

// Quote control and bidi characters as well as invalid OS strings, so a file
// name cannot supply another line of instructions in the confirmation.
pub(super) fn path_label(path: &Path) -> SharedString {
    let needs_quotes = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\\' | '"' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}'
            )
    };
    match path.to_str() {
        Some(s) if !s.chars().any(needs_quotes) => s.to_owned().into(),
        _ => format!("{:?}", path.as_os_str()).into(),
    }
}

/// The row at the top of the list. GPUI's own query is limited to test builds
/// and reads child bounds, which a uniform list never records.
fn top_row(rows: &UniformListScrollHandle, count: usize) -> usize {
    let state = rows.0.borrow();
    // A press that arrives before the next draw continues from the last one.
    if let Some(pending) = &state.deferred_scroll_to_item {
        return pending.item_index;
    }
    let Some(size) = state.last_item_size else {
        return 0;
    };
    let height = size.contents.height / count.max(1) as f32;
    if height <= px(0.) {
        return 0;
    }
    // Take the nearest row: at a fractional row height the end of the list
    // stops slightly short of one, and a wheel can stop anywhere.
    let row = -state.base_handle.offset().y / height;
    row.round().max(0.) as usize
}

pub(super) fn navigate(
    host: &mut PopoverHost,
    event: &gpui::KeyDownEvent,
    _window: &mut Window,
    cx: &mut gpui::Context<PopoverHost>,
) {
    if event.keystroke.modifiers.modified() {
        return;
    }

    // The explanation may itself be taller than the viewport. Move down
    // through it before advancing the list, and back up in reverse order.
    let (scroll, list) = if let Some(review) = &host.discard_review {
        review.scroll_targets()
    } else if let Some(review) = &host.submodule_removal {
        (&review.body, None)
    } else {
        return;
    };
    let (last, start, page) = list.map_or((0, 0, 1), |(rows, count, visible)| {
        let last = count.saturating_sub(visible);
        (
            last,
            top_row(rows, count).min(last),
            visible.saturating_sub(1).max(1),
        )
    });
    let bottom = scroll.max_offset().y.max(px(0.));
    let offset = scroll.offset();
    let line = components::control_height(popover_ui_scale(cx));
    let height = (scroll.bounds().size.height - line).max(line);
    let key = event.keystroke.key.as_str();
    let (row, y) = match key {
        "home" => (0, px(0.)),
        "end" => (last, -bottom),
        "up" | "pageup" => {
            if start > 0 {
                (
                    start.saturating_sub(if key == "up" { 1 } else { page }),
                    offset.y,
                )
            } else {
                (
                    0,
                    (offset.y + if key == "up" { line } else { height }).min(px(0.)),
                )
            }
        }
        "down" | "pagedown" => {
            // `Pixels` orders 0 above -0, so comparing with `-bottom` would spend
            // a press on an explanation that has nothing to scroll.
            if offset.y + bottom > px(0.) {
                (
                    start,
                    (offset.y - if key == "down" { line } else { height }).max(-bottom),
                )
            } else {
                (
                    start
                        .saturating_add(if key == "down" { 1 } else { page })
                        .min(last),
                    offset.y,
                )
            }
        }
        _ => return,
    };
    scroll.set_offset(gpui::point(offset.x, y));
    if last != 0
        && let Some((rows, _, _)) = list
    {
        rows.scroll_to_item_strict(row, gpui::ScrollStrategy::Top);
    }
    cx.stop_propagation();
    cx.notify();
}
