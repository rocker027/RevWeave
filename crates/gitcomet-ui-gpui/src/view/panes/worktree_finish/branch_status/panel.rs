//! The branch status workspace: header with the base picker, state filter,
//! list and details, and the deletion footer.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice};
use super::rows::{self, Measured};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::BranchBaseState;

pub(in crate::view) fn panel(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let measured = rows::measured(this, repo_id);
    let body = match &measured {
        Some(measured) => div()
            .flex_1()
            .min_h_0()
            .flex()
            .border_t_1()
            .border_b_1()
            .border_color(this.theme.colors.stroke.default)
            .child(
                div()
                    .w(relative(0.45))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(this.theme.colors.stroke.default)
                    .child(rows::list(this, repo_id, measured, cx)),
            )
            .child(rows::detail(this, repo_id, measured, cx)),
        None => placeholder(this, repo_id, cx),
    };
    let picker = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.base_picker_anchor)
        .map(|anchor| base_menu(this, repo_id, anchor, cx));
    div()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .relative()
        .child(header(this, repo_id, cx))
        .children(measured.as_ref().map(|measured| chips(this, measured, cx)))
        .child(body)
        .child(footer(this, repo_id, measured.as_ref(), cx))
        .children(picker)
}

fn header(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .child(
            div()
                .text_size(theme.ui_text(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(language.text("Branch status", "分支狀況")),
        )
        .child(
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("Base", "基準")),
        )
        .child(base_button(this, repo_id, cx))
        .children(base_warning(this, repo_id, language, cx))
        .child(div().flex_1())
        .child(
            components::Button::new(
                "branch_status_refresh",
                language.text("Refresh", "重新整理"),
            )
            .style(components::ButtonStyle::Outlined)
            .on_click(theme, cx, move |this, _, _, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    draft.requested_key = None;
                }
                this.store.dispatch(Msg::RefreshBranches { repo_id });
                this.store.dispatch(Msg::RefreshRemoteBranches { repo_id });
                this.store.dispatch(Msg::LoadWorktrees { repo_id });
                super::sync(this, repo_id);
                cx.notify();
            })
            .debug_selector(|| "branch_status_refresh".to_string()),
        )
        .child(
            components::Button::new("branch_status_close", language.text("Close", "關閉"))
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, |this, _, _, cx| this.close(cx))
                .debug_selector(|| "branch_status_close".to_string()),
        )
}

fn base_button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let label = match super::current_base(this, repo_id) {
        Some(BaseChoice::Ready(base)) => base.label,
        _ => language.text("Choose a base", "選擇基準").to_owned(),
    };
    let open = this
        .branch_status
        .as_ref()
        .is_some_and(|draft| draft.base_picker_anchor.is_some());
    components::Button::new("branch_status_base_picker", label)
        .style(components::ButtonStyle::Outlined)
        .open(open)
        .focus_handle(this.target_picker_focus.clone())
        .truncate_label()
        .end_slot(icons::svg_icon(
            "icons/chevron_down.svg",
            theme.colors.foreground.secondary,
            scaled_px(12.0),
        ))
        .on_click_with_bounds(theme, cx, |this, _, bounds, window, cx| {
            let Some(draft) = this.branch_status.as_mut() else {
                return;
            };
            draft.base_picker_anchor = Some(bounds.bottom_left());
            this.worktree_finish_target_filter_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
            let focus = this
                .worktree_finish_target_filter_input
                .read(cx)
                .focus_handle();
            window.focus(&focus, cx);
            cx.notify();
        })
        .max_w(scaled_px(240.0))
        .debug_selector(|| "branch_status_base_picker".to_string())
}

/// A missing saved base, or a local base behind its own upstream, both make
/// the statuses misleading; say so next to the picker.
fn base_warning(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Option<gpui::Div> {
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let text = match super::current_base(this, repo_id)? {
        BaseChoice::Missing(refname) => match language {
            Language::English => {
                format!("The saved base {refname} no longer exists. Choose a base.")
            }
            Language::TraditionalChinese => {
                format!("已儲存的基準 {refname} 不存在，請重新選擇。")
            }
        },
        BaseChoice::Ready(base) => {
            let local = base.refname.strip_prefix("refs/heads/")?;
            let behind = model::repo_by_id(&this.state, repo_id)?
                .branches
                .ready()?
                .iter()
                .find(|branch| branch.name == local)?
                .divergence
                .as_ref()?
                .behind;
            if behind == 0 {
                return None;
            }
            match language {
                Language::English => {
                    format!("Local {local} is {behind} behind its upstream; results may be stale.")
                }
                Language::TraditionalChinese => {
                    format!("本機 {local} 落後 upstream {behind} 個提交，判斷可能過時。")
                }
            }
        }
        BaseChoice::Unset => return None,
    };
    Some(
        div()
            .text_size(theme.ui_text(12.0))
            .flex()
            .items_center()
            .gap_1()
            .text_color(theme.colors.status.warning.foreground)
            .child(icons::svg_icon(
                "icons/warning.svg",
                theme.colors.status.warning.foreground,
                scaled_px(12.0),
            ))
            .child(text),
    )
}

fn chips(
    this: &WorktreeFinishView,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let current = this.branch_status.as_ref().and_then(|draft| draft.filter);
    let all = std::iter::once((None, language.text("All", "全部"), measured.statuses.len()));
    let states = BranchBaseState::ALL.into_iter().map(|state| {
        (
            Some(state),
            rows::state_label(language, state),
            model::count_by_state(&measured.statuses, state),
        )
    });
    let mut row = div().flex().flex_wrap().gap_1().px_2().pb_1();
    for (filter, label, count) in all.chain(states) {
        let id = format!("branch_status_filter_{filter:?}");
        row = row.child(
            components::Button::new(SharedString::from(id.clone()), format!("{label} {count}"))
                .style(components::ButtonStyle::Subtle)
                .selected(current == filter)
                .on_click(theme, cx, move |this, _, _, cx| {
                    if let Some(draft) = this.branch_status.as_mut() {
                        draft.filter = filter;
                    }
                    cx.notify();
                })
                .debug_selector(move || id.clone()),
        );
    }
    row
}

fn placeholder(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let slot = model::repo_by_id(&this.state, repo_id).and_then(|repo| repo.branch_status.as_ref());
    let text = match (
        super::current_base(this, repo_id),
        slot.map(|slot| &slot.result),
    ) {
        (Some(BaseChoice::Ready(_)), Some(Loadable::Error(error))) => error.clone(),
        (Some(BaseChoice::Ready(_)), _) => language
            .text("Measuring branches…", "正在比對分支…")
            .to_owned(),
        _ => language
            .text(
                "Choose a base branch to compare against.",
                "請選擇要比對的基準分支。",
            )
            .to_owned(),
    };
    div()
        .flex_1()
        .p_2()
        .border_t_1()
        .border_color(theme.colors.stroke.default)
        .text_size(theme.ui_text(12.0))
        .text_color(theme.colors.foreground.secondary)
        .debug_selector(|| "branch_status_placeholder".to_string())
        .child(text)
}

fn footer(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: Option<&Measured>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let batch = measured.and_then(|_| rows::current_batch(this, repo_id));
    let count = batch.as_ref().map_or(0, |batch| batch.branches.len());
    let confirm_open = this
        .branch_status
        .as_ref()
        .is_some_and(|draft| draft.confirm_open);
    if confirm_open && count > 0 {
        let names: Vec<String> = batch
            .map(|batch| batch.branches.into_iter().map(|(name, _)| name).collect())
            .unwrap_or_default();
        return confirmation(this, repo_id, &names, cx);
    }
    let info = if count == 0 {
        language
            .text(
                "Only branches the base fully contains can be checked.",
                "只有「與基準相同」「已完全併入」的分支可以勾選。",
            )
            .to_owned()
    } else {
        match language {
            Language::English => format!("{count} branch(es) checked"),
            Language::TraditionalChinese => format!("已勾選 {count} 個分支"),
        }
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .child(
            div()
                .flex_1()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(info),
        )
        .child(
            components::Button::new("branch_status_clear", language.text("Clear", "取消勾選"))
                .style(components::ButtonStyle::Outlined)
                .disabled(count == 0)
                .on_click(theme, cx, |this, _, _, cx| {
                    if let Some(draft) = this.branch_status.as_mut() {
                        draft.checked.clear();
                    }
                    cx.notify();
                }),
        )
        .child(
            components::Button::new(
                "branch_status_delete",
                language.text("Delete checked…", "刪除已勾選…"),
            )
            .style(components::ButtonStyle::Danger)
            .disabled(count == 0)
            .on_click(theme, cx, |this, _, _, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    draft.confirm_open = true;
                }
                cx.notify();
            })
            .debug_selector(|| "branch_status_delete".to_string()),
        )
}

fn confirmation(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    names: &[String],
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let count = names.len();
    let list = gitcomet_state::name_summary::elide_names(names, ", ");
    let base = match super::current_base(this, repo_id) {
        Some(BaseChoice::Ready(base)) => base.label,
        _ => String::new(),
    };
    let question = match language {
        Language::English => {
            format!("Delete {count} local branch(es) contained in {base}: {list}?")
        }
        Language::TraditionalChinese => {
            format!("要刪除 {count} 個已在 {base} 內的本機分支嗎？{list}")
        }
    };
    div()
        .debug_selector(|| "branch_status_confirm".to_string())
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_2()
        .bg(theme.colors.surface.raised)
        .child(div().text_size(theme.ui_text(12.0)).child(question))
        .child(
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "Each branch is checked again first: it must still be at the measured commit and contained in the base. Branches that changed are skipped. Remote branches are not touched.",
                    "刪除前會逐筆重新核對：分支仍在檢視時的提交，且仍在基準內。有變動的分支會跳過。遠端分支不受影響。",
                )),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    components::Button::new("branch_status_confirm_cancel", language.text("Cancel", "取消"))
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, |this, _, _, cx| {
                            if let Some(draft) = this.branch_status.as_mut() {
                                draft.confirm_open = false;
                            }
                            cx.notify();
                        }),
                )
                .child(
                    components::Button::new("branch_status_confirm_go", language.text("Delete", "確認刪除"))
                        .style(components::ButtonStyle::Danger)
                        .on_click(theme, cx, move |this, _, _, cx| {
                            super::delete_checked(this, repo_id);
                            cx.notify();
                        })
                        .debug_selector(|| "branch_status_confirm_go".to_string()),
                ),
        )
}

fn base_menu(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    anchor: gpui::Point<Pixels>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    close_base_menu(this, window, cx);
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
                        .id("branch_status_base_menu")
                        .occlude()
                        .w(scaled_px(300.0))
                        .p_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .capture_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape"
                                    && event.keystroke.modifiers == gpui::Modifiers::default()
                                {
                                    close_base_menu(this, window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .child(this.worktree_finish_target_filter_input.clone())
                        .child(base_options_list(this, repo_id, cx)),
                ),
        )
}

fn base_options_list(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let filter = this
        .worktree_finish_target_filter_input
        .read(cx)
        .text()
        .trim()
        .to_ascii_lowercase();
    let current = match super::current_base(this, repo_id) {
        Some(BaseChoice::Ready(base)) => Some(base.refname),
        _ => None,
    };
    let options = model::repo_by_id(&this.state, repo_id)
        .map(model::base_options)
        .unwrap_or_default();
    let mut list = div()
        .id("branch_status_base_list")
        .flex()
        .flex_col()
        .gap_0p5()
        .max_h(scaled_px(260.0))
        .overflow_y_scroll();
    let mut shown = 0;
    for (ix, option) in options
        .into_iter()
        .filter(|option| filter.is_empty() || option.label.to_ascii_lowercase().contains(&filter))
        .enumerate()
    {
        shown += 1;
        let refname = option.refname.clone();
        list = list.child(
            components::Button::new(format!("branch_status_base_{ix}"), option.label.clone())
                .style(components::ButtonStyle::Subtle)
                .selected(current.as_deref() == Some(option.refname.as_str()))
                .truncate_label()
                .on_click(theme, cx, move |this, _, window, cx| {
                    super::choose_base(this, repo_id, refname.clone());
                    close_base_menu(this, window, cx);
                })
                .w_full()
                .justify_start()
                .flex_shrink_0()
                .debug_selector(move || format!("branch_status_base_{ix}")),
        );
    }
    if shown == 0 {
        list = list.child(
            div()
                .p_1()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("No matching branches.", "找不到符合的分支。")),
        );
    }
    list
}

fn close_base_menu(
    this: &mut WorktreeFinishView,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    if let Some(draft) = this.branch_status.as_mut() {
        draft.base_picker_anchor = None;
    }
    window.focus(&this.target_picker_focus, cx);
    cx.notify();
}
