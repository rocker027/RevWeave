//! The Finish / Squash / Skip menu that a plan row's verb button opens.
use super::*;

pub(in crate::view) fn close_verb_menu(
    this: &mut WorktreeFinishView,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    if let Some(draft) = this.worktree_finish_setup.as_mut() {
        draft.verb_menu = None;
    }
    window.focus(&this.focus, cx);
    cx.notify();
}

/// The menu a row's verb button opens.
pub(in crate::view) fn verb_menu(
    this: &WorktreeFinishView,
    index: usize,
    anchor: gpui::Point<Pixels>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let current = this
        .worktree_finish_setup
        .as_ref()
        .and_then(|draft| draft.rows.get(index))
        .map(Verb::of);
    let mut items = div().flex().flex_col().gap_0p5();
    for verb in [Verb::Finish, Verb::Squash, Verb::Skip] {
        let id = format!("worktree_finish_verb_{}", verb.key());
        let selector = id.clone();
        items = items.child(
            components::Button::new(id, verb.label(language))
                .style(components::ButtonStyle::Subtle)
                .selected(current == Some(verb))
                .on_click(theme, cx, move |this, _, window, cx| {
                    set_verb(this, index, verb, cx);
                    close_verb_menu(this, window, cx);
                })
                .w_full()
                .justify_start()
                .debug_selector(move || selector.clone()),
        );
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    close_verb_menu(this, window, cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            gpui::anchored()
                .position(anchor)
                .anchor(gpui::Anchor::TopLeft)
                .snap_to_window_with_margin(scaled_px(4.0))
                .child(
                    components::popover_surface(theme)
                        .id("worktree_finish_verb_menu")
                        .debug_selector(|| "worktree_finish_verb_menu".to_owned())
                        .occlude()
                        .w(scaled_px(160.0))
                        .p_1()
                        .capture_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape"
                                    && event.keystroke.modifiers == gpui::Modifiers::default()
                                {
                                    close_verb_menu(this, window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .child(items),
                ),
        )
}
