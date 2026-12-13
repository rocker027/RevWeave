//! A branch row's context menu, and showing the branch in the commit graph.
//!
//! The branch status workspace covers the repository canvas, so revealing
//! closes it first; the graph then selects the branch tip.

use super::WorktreeFinishView;
use super::rows;
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::BranchBaseStatus;

pub(super) fn open(this: &mut WorktreeFinishView, name: &str, position: gpui::Point<Pixels>) {
    if let Some(draft) = this.branch_status.as_mut() {
        draft.selected = Some(name.to_owned());
        draft.row_menu = Some((name.to_owned(), position));
    }
}

fn close_menu(this: &mut WorktreeFinishView, cx: &mut gpui::Context<WorktreeFinishView>) {
    if let Some(draft) = this.branch_status.as_mut() {
        draft.row_menu = None;
    }
    cx.notify();
}

/// Selects `tip` in the graph. A commit id, not a branch name, is revealed so
/// the graph shows exactly the commit the view describes.
pub(super) fn reveal(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    tip: CommitId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    this.store.dispatch(Msg::RevealCommit {
        repo_id,
        reference: tip,
    });
    this.close(cx);
}

fn reveal_label(language: Language) -> &'static str {
    language.text("Show in graph", "在圖譜中顯示")
}

pub(super) fn reveal_button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    status: &BranchBaseStatus,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    let tip = status.tip.clone();
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    div().flex().child(
        components::Button::new("branch_status_reveal", reveal_label(Language::current(cx)))
            .style(components::ButtonStyle::Outlined)
            .start_slot(icons::svg_icon(
                "icons/git_commit.svg",
                theme.colors.foreground.secondary,
                scaled_px(12.0),
            ))
            .on_click(theme, cx, move |this, _, _, cx| {
                reveal(this, repo_id, tip.clone(), cx);
            })
            .debug_selector(|| "branch_status_reveal".to_string()),
    )
}

/// The open context menu, anchored where the row was right-clicked.
pub(super) fn menu(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &rows::Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Option<gpui::Div> {
    let (name, anchor) = this.branch_status.as_ref()?.row_menu.clone()?;
    let tip = measured
        .statuses
        .iter()
        .find(|status| status.name == name)?
        .tip
        .clone();
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let language = Language::current(cx);
    let item = components::Button::new("branch_status_menu_reveal", reveal_label(language))
        .style(components::ButtonStyle::Subtle)
        .on_click(theme, cx, move |this, _, _, cx| {
            if let Some(draft) = this.branch_status.as_mut() {
                draft.row_menu = None;
            }
            reveal(this, repo_id, tip.clone(), cx);
        })
        .w_full()
        .justify_start()
        .debug_selector(|| "branch_status_menu_reveal".to_string());
    let copy_name = name.clone();
    let copy_item = components::Button::new(
        "branch_status_menu_copy",
        language.text("Copy branch name", "複製分支名稱"),
    )
    .style(components::ButtonStyle::Subtle)
    .on_click(theme, cx, move |this, _, _, cx| {
        if let Some(draft) = this.branch_status.as_mut() {
            draft.row_menu = None;
        }
        crate::clipboard::write_text(
            cx,
            copy_name.clone(),
            crate::clipboard::CopySource::ContextMenu,
        );
        cx.notify();
    })
    .w_full()
    .justify_start()
    .debug_selector(|| "branch_status_menu_copy".to_string());
    Some(
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        close_menu(this, cx);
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
                            .id("branch_status_row_menu")
                            .debug_selector(|| "branch_status_row_menu".to_string())
                            .occlude()
                            .w(scaled_px(200.0))
                            .p_1()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(item)
                            .child(copy_item),
                    ),
            ),
    )
}
