//! The branch status workspace: header with the base picker, search & state
//! filter bar, list + inspector split, and the deletion footer.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice};
use super::rows::{self, Measured};
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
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
        Some(measured) => split_body(this, repo_id, measured, cx),
        None => placeholder(this, repo_id, cx),
    };
    let picker = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.base_picker_anchor)
        .map(|anchor| base_menu(this, repo_id, anchor, cx));
    let row_menu = measured
        .as_ref()
        .and_then(|measured| super::row_menu::menu(this, repo_id, measured, cx));
    div()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .relative()
        .child(header(this, repo_id, cx))
        .children(
            measured
                .as_ref()
                .map(|measured| toolbar(this, repo_id, measured, cx)),
        )
        .child(body)
        .child(footer(this, repo_id, measured.as_ref(), cx))
        .children(picker)
        .children(row_menu)
}

fn split_body(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .relative()
                .bg(theme.colors.surface.canvas)
                .child(crate::kit::restrict_scroll_to_vertical_axis(rows::list(
                    this, repo_id, measured, cx,
                )))
                .child(
                    components::Scrollbar::new(
                        "branch_status_list_scrollbar",
                        this.branch_status_list_scroll.clone(),
                    )
                    .render(theme),
                ),
        )
        .child(
            div()
                .w(scaled_px(368.0))
                .flex_shrink_0()
                .min_h_0()
                .relative()
                .bg(theme.colors.surface.panel)
                .border_l_1()
                .border_color(theme.colors.stroke.default)
                .child(crate::kit::restrict_scroll_to_vertical_axis(
                    super::inspector::detail(this, repo_id, measured, cx),
                ))
                .child(
                    components::Scrollbar::new(
                        "branch_status_detail_scrollbar",
                        this.branch_status_detail_scroll.clone(),
                    )
                    .render(theme),
                ),
        )
}

fn header(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .bg(theme.colors.surface.raised)
        .border_b_1()
        .border_color(theme.colors.stroke.default)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(icons::svg_icon(
                    "icons/branch_status.svg",
                    theme.colors.accent.foreground,
                    scaled_px(15.0),
                ))
                .child(
                    div()
                        .text_size(theme.ui_text(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(language.text("Branch status", "分支狀況")),
                ),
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
        .child(refresh_button(this, repo_id, language, cx))
        .child(
            components::Button::new("branch_status_close", language.text("Close", "關閉"))
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, |this, _, _, cx| this.close(cx))
                .debug_selector(|| "branch_status_close".to_string()),
        )
}

fn refresh_button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    components::Button::new(
        "branch_status_refresh",
        language.text("Refresh", "重新整理"),
    )
    .style(components::ButtonStyle::Outlined)
    .start_slot(icons::svg_icon(
        "icons/refresh.svg",
        theme.colors.foreground.secondary,
        scaled_px(12.0),
    ))
    .on_click(theme, cx, move |this, _, _, cx| {
        if let Some(draft) = this.branch_status.as_mut() {
            draft.requested_key = None;
            draft.requested_commits = None;
        }
        this.store.dispatch(Msg::RefreshBranches { repo_id });
        this.store.dispatch(Msg::RefreshRemoteBranches { repo_id });
        this.store.dispatch(Msg::LoadWorktrees { repo_id });
        this.store.dispatch(Msg::LoadRefMetadata { repo_id });
        super::sync(this, repo_id, cx);
        cx.notify();
    })
    .debug_selector(|| "branch_status_refresh".to_string())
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
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_full()
            .bg(theme.colors.status.warning.background)
            .border_1()
            .border_color(theme.colors.status.warning.border)
            .text_size(theme.ui_text(11.0))
            .text_color(theme.colors.status.warning.foreground)
            .child(icons::svg_icon(
                "icons/warning.svg",
                theme.colors.status.warning.foreground,
                scaled_px(12.0),
            ))
            .child(text),
    )
}

fn toolbar(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .bg(theme.colors.surface.canvas)
        .border_b_1()
        .border_color(theme.colors.stroke.default)
        .child(search_field(this, repo_id, cx))
        .child(chips_row(this, repo_id, measured, cx))
        .child(lifecycle_buttons(this, repo_id, cx))
}

fn lifecycle_buttons(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    use model::Lifecycle;
    let lang = Language::current(cx);
    let theme = this.theme;
    let mut row = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap_1()
        .items_center()
        .text_size(theme.ui_text(11.5))
        .text_color(theme.colors.foreground.secondary)
        .child(lang.text("Unused local branches", "未簽出且未受保護的本機分支"));
    let current = this.branch_status.as_ref().and_then(|d| d.lifecycle);
    for (filter, id, title, detail) in [
        (
            Lifecycle::Contained,
            "branch_life_contained",
            lang.text("In base", "已併入基準"),
            lang.text(
                "Every commit is in the selected base. Excludes squash guesses.",
                "所有提交都在目前基準內，排除推測的 squash。",
            ),
        ),
        (
            Lifecycle::OldTip,
            "branch_life_old",
            lang.text("Tip ≥30 days", "提交已滿 30 天"),
            lang.text(
                "Age of the tip commit, not the last checkout.",
                "依頂端提交日期計算，無法推斷上次使用時間。",
            ),
        ),
        (
            Lifecycle::MissingUpstream,
            "branch_life_missing",
            lang.text("Missing tracking ref", "本機缺少追蹤參照"),
            lang.text(
                "Configured tracking ref absent locally. Fetch and check the remote.",
                "已有上游設定，但本機找不到追蹤參照。請擷取並核對遠端。",
            ),
        ),
    ] {
        row = row.child(
            components::Button::new(id, title)
                .style(components::ButtonStyle::Outlined)
                .selected(current == Some(filter))
                .on_click(theme, cx, move |this, _, _, cx| {
                    if let Some(draft) = this.branch_status.as_mut() {
                        draft.lifecycle = (draft.lifecycle != Some(filter)).then_some(filter);
                        draft.checked.clear();
                        draft.confirm_open = false;
                        draft.allow_unmerged = false;
                        draft.row_menu = None;
                        draft.filter = None;
                        draft.collapsed.clear();
                    }
                    super::reconcile_selected_branch(this, repo_id, cx);
                    cx.notify();
                })
                .debug_selector(move || id.into())
                .gitcomet_tooltip(theme, detail.into()),
        );
    }
    row
}

fn search_field(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let has_query = !this
        .branch_status_filter_input
        .read(cx)
        .text()
        .trim()
        .is_empty();
    div()
        .id("branch_status_search")
        .debug_selector(|| "branch_status_search".to_string())
        .flex()
        .items_center()
        .gap_1()
        .w(scaled_px(220.0))
        .flex_shrink_0()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(this.branch_status_filter_input.clone()),
        )
        .when(has_query, |box_div| {
            box_div.child(
                components::Button::new("branch_status_search_clear", "")
                    .style(components::ButtonStyle::Subtle)
                    .start_slot(icons::svg_icon(
                        "icons/repo_tab_close.svg",
                        theme.colors.foreground.secondary,
                        scaled_px(12.0),
                    ))
                    .on_click(theme, cx, move |this, _, window, cx| {
                        this.branch_status_filter_input
                            .update(cx, |input, cx| input.set_text(String::new(), cx));
                        super::reconcile_selected_branch(this, repo_id, cx);
                        window.focus(&this.focus, cx);
                        cx.notify();
                    })
                    .gitcomet_tooltip(theme, language.text("Clear filter", "清除搜尋").into())
                    .debug_selector(|| "branch_status_search_clear".to_string()),
            )
        })
}

fn chips_row(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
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
    let mut row = div().flex().flex_wrap().items_center().gap_1().flex_1();
    for (filter, label, count) in all.chain(states) {
        row = row.child(filter_chip(
            this,
            repo_id,
            filter,
            label,
            count,
            current == filter,
            cx,
        ));
    }
    row
}

fn filter_chip(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    filter: Option<BranchBaseState>,
    label: &'static str,
    count: usize,
    selected: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let id = format!("branch_status_filter_{filter:?}");
    let debug_id = id.clone();
    let count_bg = crate::theme::with_alpha(
        theme.colors.foreground.secondary,
        if theme.is_dark { 0.16 } else { 0.12 },
    );
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug_id.clone())
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            theme.colors.interaction.selected_indicator
        } else {
            theme.colors.stroke.subtle
        })
        .when(count == 0 && !selected, |d| d.opacity(0.5))
        .control_interaction(
            controls::InteractionStyle::new(theme).resting_background(theme.colors.surface.panel),
            controls::InteractionState::default()
                .selected(selected, theme.colors.interaction.selected_background),
        )
        .on_activate(
            false,
            controls::ControlActivation::Composite,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    draft.filter = filter;
                }
                super::reconcile_selected_branch(this, repo_id, cx);
                cx.notify();
            }),
        )
        .when_some(filter, |d, state| {
            d.child(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(rows::state_color(theme, state)),
            )
        })
        .child(
            div()
                .text_size(theme.ui_text(11.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected {
                    theme.colors.interaction.selected_foreground
                } else {
                    theme.colors.foreground.secondary
                })
                .child(label),
        )
        .child(
            div()
                .px_1p5()
                .rounded_full()
                .bg(count_bg)
                .text_size(theme.ui_text(10.5))
                .text_color(if selected {
                    theme.colors.interaction.selected_foreground
                } else {
                    theme.colors.foreground.secondary
                })
                .child(count.to_string()),
        )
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
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .debug_selector(|| "branch_status_placeholder".to_string())
        .child(components::empty_state_message(theme, text))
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
    let count = batch.as_ref().map_or(0, rows::Batch::total);
    let confirm_open = this
        .branch_status
        .as_ref()
        .is_some_and(|draft| draft.confirm_open);
    if confirm_open
        && count > 0
        && let Some(batch) = batch.as_ref()
    {
        return super::confirm::confirmation(this, repo_id, batch, cx);
    }
    let deletable: Vec<String> = measured
        .zip(model::repo_by_id(&this.state, repo_id))
        .map(|(measured, repo)| {
            model::deletable_names(
                &this.state,
                repo,
                &measured.base.refname,
                &measured.statuses,
            )
        })
        .unwrap_or_default();
    let deletable_count = deletable.len();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .bg(theme.colors.surface.raised)
        .border_t_1()
        .border_color(theme.colors.stroke.default)
        .child(unmerged_switch(this, repo_id, language, cx))
        .child(footer_summary(
            theme,
            language,
            count,
            rows::allow_unmerged(this),
        ))
        .child(div().flex_1())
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
        .child(clean_contained_button(
            theme,
            language,
            deletable,
            deletable_count,
            cx,
        ))
        .child(delete_checked_button(theme, language, count, cx))
}

/// Off by default: only then does every checkable branch lose nothing.
fn unmerged_switch(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    let theme = this.theme;
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let on = rows::allow_unmerged(this);
    let knob = div()
        .size(scaled_px(13.0))
        .rounded_full()
        .bg(theme.colors.foreground.emphasis);
    let track = div()
        .w(scaled_px(30.0))
        .h(scaled_px(17.0))
        .p(px(2.0))
        .rounded_full()
        .flex()
        .items_center()
        .when(on, |d| {
            d.justify_end().bg(theme.colors.status.warning.foreground)
        })
        .when(!on, |d| d.justify_start().bg(theme.colors.stroke.default))
        .child(knob);
    div()
        .id("branch_status_allow_unmerged")
        .debug_selector(|| "branch_status_allow_unmerged".to_string())
        .flex()
        .items_center()
        .gap_1p5()
        .control_interaction(
            controls::InteractionStyle::new(theme),
            controls::InteractionState::default(),
        )
        .text_size(theme.ui_text(12.0))
        .text_color(if on {
            theme.colors.status.warning.foreground
        } else {
            theme.colors.foreground.secondary
        })
        .child(track)
        .child(language.text("Allow unmerged", "允許勾選未併入分支"))
        .on_activate(false, controls::ControlActivation::Action, cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            super::set_allow_unmerged(this, repo_id, !on);
            cx.notify();
        }))
        .gitcomet_tooltip(
            theme,
            language
                .text(
                    "Also lets likely squash-merged, ahead-only and diverged branches be checked. Their commits missing from the base are deleted with them.",
                    "也可勾選「疑似 squash 併入」「只領先」「分歧」的分支。這些分支上基準沒有的提交會一起刪除。",
                )
                .into(),
        )
}

fn footer_summary(
    theme: AppTheme,
    language: Language,
    checked_count: usize,
    allow_unmerged: bool,
) -> gpui::Div {
    let text = if checked_count > 0 {
        match language {
            Language::English => format!("{checked_count} selected"),
            Language::TraditionalChinese => format!("已勾選 {checked_count} 個分支"),
        }
    } else if allow_unmerged {
        language
            .text(
                "Unmerged branches can be checked.",
                "未併入分支已開放勾選。",
            )
            .to_owned()
    } else {
        language
            .text(
                "Only contained branches can be checked.",
                "僅「與基準相同」「已完全併入」可勾選。",
            )
            .to_owned()
    };
    div()
        .text_size(theme.ui_text(11.5))
        .text_color(if checked_count > 0 {
            theme.colors.foreground.primary
        } else {
            theme.colors.foreground.secondary
        })
        .child(text)
}

fn clean_contained_button(
    theme: AppTheme,
    language: Language,
    deletable: Vec<String>,
    deletable_count: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let disabled = deletable_count == 0;
    let label = match language {
        Language::English => format!("Clean all contained ({deletable_count})…"),
        Language::TraditionalChinese => format!("清理全部已併入（{deletable_count}）…"),
    };
    div()
        .id("branch_status_delete_all")
        .debug_selector(|| "branch_status_delete_all".to_string())
        .h(components::control_height(ui_scale::UiScale::current(cx)))
        .px_2p5()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme.radii.control))
        .border_1()
        .border_color(theme.colors.status.danger.border)
        .control_interaction(
            controls::InteractionStyle::new(theme)
                .resting_background(theme.colors.status.danger.background),
            controls::InteractionState::default().disabled(disabled),
        )
        .text_size(theme.ui_text(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.colors.status.danger.foreground)
        .when(disabled, |d| d.opacity(0.42))
        .on_activate(
            disabled,
            controls::ControlActivation::Action,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    if let Some(draft) = this.branch_status.as_mut() {
                        draft.checked = deletable.iter().cloned().collect();
                        draft.confirm_open = true;
                    }
                    cx.notify();
            }),
        )
        .gitcomet_tooltip(
            theme,
            language
                .text(
                    "Check every local branch that is the same as or fully contained in the base, then open the confirmation card. Remote-only branches are never included; check them yourself.",
                    "勾選所有「與基準相同」「已完全併入」且可刪除的本機分支，並直接開啟確認卡。僅遠端的分支不會納入，需要自行勾選。",
                )
                .into(),
        )
        .child(label)
}

fn delete_checked_button(
    theme: AppTheme,
    language: Language,
    count: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let label = match (language, count) {
        (Language::English, 0) => "Delete checked…".to_owned(),
        (Language::English, _) => format!("Delete checked ({count})…"),
        (Language::TraditionalChinese, 0) => "刪除已勾選…".to_owned(),
        (Language::TraditionalChinese, _) => format!("刪除已勾選（{count}）…"),
    };
    components::Button::new("branch_status_delete", label)
        .style(components::ButtonStyle::Danger)
        .disabled(count == 0)
        .on_click(theme, cx, |this, _, _, cx| {
            if let Some(draft) = this.branch_status.as_mut() {
                draft.confirm_open = true;
            }
            cx.notify();
        })
        .debug_selector(|| "branch_status_delete".to_string())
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
