//! The branch list with search filtering, collapsible groups, and unified
//! leading slots at comfortable row density.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice, BaseOption, GroupCheckState, RowLock};
use crate::kit::click::PointerClickExt as _;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus, MeasuredBranchDeletion};

/// A measurement that still matches the repository, with its base.
pub(super) struct Measured {
    pub base: BaseOption,
    pub statuses: Arc<Vec<BranchBaseStatus>>,
}

pub(super) fn measured(this: &WorktreeFinishView, repo_id: RepoId) -> Option<Measured> {
    let Some(BaseChoice::Ready(base)) = super::current_base(this, repo_id) else {
        return None;
    };
    let repo = model::repo_by_id(&this.state, repo_id)?;
    let statuses = model::measurement_is_current(repo, &base, &model::measured_tips(repo))?;
    // Apply the same projection to pointer selection, keyboard navigation,
    // inspector, group checks, and the existing bulk confirmation.
    let statuses = match this.branch_status.as_ref().and_then(|d| d.lifecycle) {
        None => statuses,
        Some(filter) => {
            let now = model::now_seconds();
            Arc::new(
                statuses
                    .iter()
                    .filter(|status| {
                        model::lifecycle_matches(
                            &this.state,
                            repo,
                            &base.refname,
                            status,
                            filter,
                            now,
                        )
                    })
                    .cloned()
                    .collect(),
            )
        }
    };
    Some(Measured { base, statuses })
}

pub(super) struct Batch {
    pub base_ref: String,
    pub branches: Vec<MeasuredBranchDeletion>,
    pub remote: Vec<model::RemoteBranchDeletion>,
}

impl Batch {
    pub fn total(&self) -> usize {
        self.branches.len() + self.remote.len()
    }
}

pub(super) fn allow_unmerged(this: &WorktreeFinishView) -> bool {
    this.branch_status
        .as_ref()
        .is_some_and(|draft| draft.allow_unmerged)
}

pub(super) fn current_batch(this: &WorktreeFinishView, repo_id: RepoId) -> Option<Batch> {
    let measured = measured(this, repo_id)?;
    let repo = model::repo_by_id(&this.state, repo_id)?;
    let draft = this.branch_status.as_ref()?;
    let branches = model::deletion_batch(
        &this.state,
        repo,
        &measured.base.refname,
        &measured.statuses,
        &draft.checked,
        draft.allow_unmerged,
    );
    let remote = model::remote_deletion_batch(
        &this.state,
        repo,
        &measured.base.refname,
        &measured.statuses,
        &draft.checked,
        draft.allow_unmerged,
    );
    Some(Batch {
        base_ref: measured.base.refname,
        branches,
        remote,
    })
}

pub(super) fn state_label(language: Language, state: BranchBaseState) -> &'static str {
    match state {
        BranchBaseState::SameAsBase => language.text("Same as base", "與基準相同"),
        BranchBaseState::Contained => language.text("Fully contained", "已完全併入"),
        BranchBaseState::LikelySquashed => {
            language.text("Likely squash-merged", "疑似 squash 併入")
        }
        BranchBaseState::Ahead => language.text("Ahead only", "只領先"),
        BranchBaseState::Diverged => language.text("Diverged", "分歧"),
    }
}

pub(super) fn verdict(language: Language, state: BranchBaseState) -> &'static str {
    match state {
        BranchBaseState::SameAsBase => language.text(
            "The branch tip is the base tip. Deleting it loses no commits.",
            "分支頂端就是基準頂端，刪除不會遺失任何提交。",
        ),
        BranchBaseState::Contained => language.text(
            "Every commit is already in the base, so the branch can be deleted safely. Behind only shows how old it is.",
            "所有提交都已在基準內，可以安全刪除。「落後」只代表分支多舊。",
        ),
        BranchBaseState::LikelySquashed => language.text(
            "Some commits are not in the base, but merging the branch would not change the base's files. This is an inference, not proof, so deleting it needs the unmerged-branch switch.",
            "有提交不在基準內，但合併後的檔案內容和基準相同。這是推論，不是 Git 證明，要刪除須打開「允許勾選未併入分支」。",
        ),
        BranchBaseState::Ahead => language.text(
            "The branch has commits the base lacks and is not behind. Keep it; Finish can fast-forward it into the base.",
            "有基準沒有的提交，且沒有落後。建議保留，可用「收尾」快轉併入。",
        ),
        BranchBaseState::Diverged => language.text(
            "The branch is both ahead and behind. Keep it; it needs a merge or rebase.",
            "同時領先與落後。建議保留，需要合併或變基。",
        ),
    }
}

pub(super) fn lock_label(language: Language, lock: RowLock) -> &'static str {
    match lock {
        RowLock::Base => language.text("Base branch", "基準分支"),
        RowLock::Head => language.text("Current HEAD", "目前 HEAD"),
        RowLock::Worktree => language.text("Used by a worktree", "工作樹使用中"),
        RowLock::Protected => language.text("Protected trunk", "受保護分支"),
        RowLock::Finishing => language.text("Finish in progress", "收尾進行中"),
    }
}

pub(super) fn state_color(theme: AppTheme, state: BranchBaseState) -> gpui::Rgba {
    match state {
        BranchBaseState::SameAsBase => theme.colors.status.success.foreground,
        BranchBaseState::Contained => theme.colors.status.info.foreground,
        BranchBaseState::LikelySquashed => theme.colors.status.warning.foreground,
        BranchBaseState::Ahead => theme.colors.accent.foreground,
        BranchBaseState::Diverged => theme.colors.status.danger.foreground,
    }
}

/// Groups in display order, each with a collapsible header, honoring both the
/// state filter chip and the keyword filter input.
pub(super) fn list(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let filter = this.branch_status.as_ref().and_then(|draft| draft.filter);
    let query = this.branch_status_filter_input.read(cx).text().to_owned();
    let mut container = div()
        .id("branch_status_list")
        .debug_selector(|| "branch_status_list".to_string())
        .size_full()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&this.branch_status_list_scroll)
        .pl_2()
        .pr(components::Scrollbar::gutter(
            components::ScrollbarAxis::Vertical,
        ))
        .py_1p5()
        .flex()
        .flex_col()
        .gap_0p5();
    let reveal_selection = this
        .branch_status
        .as_mut()
        .is_some_and(|draft| std::mem::take(&mut draft.reveal_selection));
    let selected = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.selected.as_deref());
    let mut child_index = 0;
    for state in BranchBaseState::ALL {
        if filter.is_some_and(|active| active != state) {
            continue;
        }
        let group: Vec<&BranchBaseStatus> = measured
            .statuses
            .iter()
            .filter(|status| status.state() == state && model::matches_query(&status.name, &query))
            .collect();
        if group.is_empty() {
            continue;
        }
        child_index += 1; // The group header is also a scrollable child.
        let collapsed = this
            .branch_status
            .as_ref()
            .is_some_and(|draft| draft.collapsed.contains(&state));
        container = container.child(group_header(
            this, repo_id, measured, state, &group, collapsed, cx,
        ));
        if !collapsed {
            for status in group {
                if reveal_selection && selected == Some(status.name.as_str()) {
                    this.branch_status_list_scroll.scroll_to_item(child_index);
                }
                child_index += 1;
                container = container.child(row(this, repo_id, &measured.base.refname, status, cx));
            }
        }
    }
    if child_index == 0 {
        container = container.child(empty_filter_state(this, repo_id, cx));
    }
    container
}

fn empty_filter_state(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .py_4()
        .child(components::empty_state_message(
            theme,
            language.text(
                "No branches match the current filter.",
                "找不到符合條件的分支。",
            ),
        ))
        .child(
            components::Button::new(
                "branch_status_empty_reset",
                language.text("Clear filters", "清除篩選條件"),
            )
            .style(components::ButtonStyle::Outlined)
            .on_click(theme, cx, move |this, _, window, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    draft.filter = None;
                    if draft.lifecycle.take().is_some() {
                        draft.checked.clear();
                        draft.allow_unmerged = false;
                        draft.confirm_open = false;
                    }
                }
                this.branch_status_filter_input
                    .update(cx, |input, cx| input.set_text(String::new(), cx));
                super::reconcile_selected_branch(this, repo_id, cx);
                window.focus(&this.focus, cx);
                cx.notify();
            }),
        )
}

fn group_header(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    state: BranchBaseState,
    group: &[&BranchBaseStatus],
    collapsed: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let allow = allow_unmerged(this);
    let checkable: Vec<String> = model::repo_by_id(&this.state, repo_id)
        .map(|repo| {
            group
                .iter()
                .filter(|status| {
                    model::can_check(&this.state, repo, &measured.base.refname, status, allow)
                })
                .map(|status| status.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let check_state = this
        .branch_status
        .as_ref()
        .map_or(GroupCheckState::Unchecked, |draft| {
            model::group_check_state(&checkable, &draft.checked)
        });
    let header_bg = crate::theme::with_alpha(
        theme.colors.foreground.secondary,
        if theme.is_dark { 0.06 } else { 0.05 },
    );
    let mut header = div()
        .mt_2()
        .px_1p5()
        .py_1()
        .rounded(px(theme.radii.row))
        .bg(header_bg)
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(theme.ui_text(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.colors.foreground.secondary);
    header = header.child(group_leading_slot(
        theme,
        state,
        checkable.clone(),
        check_state,
        cx,
    ));
    header = header.child(group_toggle_button(
        this,
        repo_id,
        state,
        collapsed,
        group.len(),
        cx,
    ));
    if !checkable.is_empty() {
        header = header.child(group_quick_toggle(
            theme,
            language,
            state,
            checkable,
            check_state == GroupCheckState::Checked,
            cx,
        ));
    }
    header
}

fn group_leading_slot(
    theme: AppTheme,
    state: BranchBaseState,
    checkable: Vec<String>,
    check_state: GroupCheckState,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    let scale = ui_scale::UiScale::current(cx);
    if checkable.is_empty() {
        return neutral_dot_slot(theme, scale);
    }
    let language = Language::current(cx);
    let all_on = check_state == GroupCheckState::Checked;
    tri_state_check_box(
        theme,
        SharedString::from(format!("branch_status_group_{state:?}")),
        check_state,
        scale,
    )
    .on_activate(
        false,
        controls::ControlActivation::Nested,
        cx.listener(move |this, _e: &gpui::ClickEvent, _, cx| {
            toggle_group_checks(this, &checkable, all_on, cx);
        }),
    )
    .gitcomet_tooltip(
        theme,
        language
            .text("Check or uncheck this group", "勾選或取消此群組")
            .into(),
    )
    .debug_selector(move || format!("branch_status_group_{state:?}"))
    .into_any_element()
}

fn group_toggle_button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    state: BranchBaseState,
    collapsed: bool,
    count: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let icon_size = ui_scale::scaler(ui_scale::UiScale::current(cx))(12.0);
    let count_bg = crate::theme::with_alpha(
        theme.colors.foreground.secondary,
        if theme.is_dark { 0.14 } else { 0.11 },
    );
    let chevron = if collapsed {
        "icons/chevron_right.svg"
    } else {
        "icons/chevron_down.svg"
    };
    div()
        .id(SharedString::from(format!(
            "branch_status_group_toggle_{state:?}"
        )))
        .debug_selector(move || format!("branch_status_group_toggle_{state:?}"))
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap_1p5()
        .control_interaction(
            controls::InteractionStyle::new(theme),
            controls::InteractionState::default(),
        )
        .on_activate(
            false,
            controls::ControlActivation::Action,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                if let Some(draft) = this.branch_status.as_mut()
                    && !draft.collapsed.remove(&state)
                {
                    draft.collapsed.insert(state);
                }
                super::reconcile_selected_branch(this, repo_id, cx);
                cx.notify();
            }),
        )
        .child(icons::svg_icon(
            chevron,
            theme.colors.foreground.secondary,
            icon_size,
        ))
        .child(
            div()
                .size(px(7.0))
                .rounded_full()
                .bg(state_color(theme, state)),
        )
        .child(state_label(language, state))
        .child(
            div()
                .px_1p5()
                .rounded_full()
                .bg(count_bg)
                .text_size(theme.ui_text(10.5))
                .child(count.to_string()),
        )
}

fn group_quick_toggle(
    theme: AppTheme,
    language: Language,
    state: BranchBaseState,
    checkable: Vec<String>,
    all_on: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let label = if all_on {
        language.text("Unselect", "取消全選")
    } else {
        language.text("Select all", "全選")
    };
    div()
        .id(SharedString::from(format!(
            "branch_status_group_all_{state:?}"
        )))
        .px_1p5()
        .py_0p5()
        .rounded(px(theme.radii.row))
        .cursor_pointer()
        .text_size(theme.ui_text(11.0))
        .text_color(theme.colors.accent.foreground)
        .control_interaction(
            controls::InteractionStyle::new(theme),
            controls::InteractionState::default(),
        )
        .on_activate(
            false,
            controls::ControlActivation::Nested,
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                toggle_group_checks(this, &checkable, all_on, cx);
            }),
        )
        .child(label)
}

fn toggle_group_checks(
    this: &mut WorktreeFinishView,
    checkable: &[String],
    all_on: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    if let Some(draft) = this.branch_status.as_mut() {
        for name in checkable {
            if all_on {
                draft.checked.remove(name);
            } else {
                draft.checked.insert(name.clone());
            }
        }
        draft.confirm_open = false;
    }
    cx.notify();
}

fn row(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    base_refname: &str,
    status: &BranchBaseStatus,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let repo = model::repo_by_id(&this.state, repo_id);
    let lock = repo.and_then(|repo| model::row_lock(&this.state, repo, base_refname, status));
    let checkable = repo.is_some_and(|repo| {
        model::can_check(
            &this.state,
            repo,
            base_refname,
            status,
            allow_unmerged(this),
        )
    });
    let draft = this.branch_status.as_ref();
    let is_checked = draft.is_some_and(|draft| draft.checked.contains(&status.name));
    let is_selected = draft.is_some_and(|draft| draft.selected.as_deref() == Some(&status.name));
    let name = status.name.clone();
    let mut line = div()
        .id(SharedString::from(format!("branch_status_row_{name}")))
        .debug_selector({
            let name = name.clone();
            move || format!("branch_status_row_{name}")
        })
        .min_h(scaled_px(34.0))
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_1()
        .rounded(px(theme.radii.row))
        .border_l_2()
        .border_color(if is_selected {
            theme.colors.interaction.selected_indicator
        } else {
            gpui::rgba(0x00000000)
        })
        .control_interaction(
            controls::InteractionStyle::new(theme),
            controls::InteractionState::default()
                .selected(is_selected, theme.colors.interaction.selected_background),
        )
        .on_activate(
            false,
            controls::ControlActivation::Composite,
            cx.listener({
                let name = name.clone();
                move |this, _e: &gpui::ClickEvent, _, cx| {
                    if let Some(draft) = this.branch_status.as_mut() {
                        draft.selected = Some(name.clone());
                    }
                    super::commits::sync(this, repo_id);
                    cx.notify();
                }
            }),
        )
        .on_pointer_click(
            gpui::MouseButton::Right,
            cx.listener({
                let name = name.clone();
                move |this, event: &gpui::MouseDownEvent, _, cx| {
                    super::row_menu::open(this, &name, event.position);
                    super::commits::sync(this, repo_id);
                    cx.stop_propagation();
                    cx.notify();
                }
            }),
        );
    line = line.child(row_leading_slot(
        this, &name, is_checked, checkable, lock, cx,
    ));
    line = line.children(repo.map(|repo| super::kind_icon::icon(theme, language, repo, &name, cx)));
    line = line.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(theme.ui_text(12.0))
            .font_weight(if is_selected {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(if lock.is_some() && !is_selected {
                theme.colors.foreground.secondary
            } else {
                theme.colors.foreground.primary
            })
            .child(name.clone()),
    );
    line = append_row_tags(line, theme, language, repo, status, lock);
    line.child(divergence_badge(theme, language, status, scaled_px(84.0)))
}

fn append_row_tags(
    mut line: gpui::Stateful<gpui::Div>,
    theme: AppTheme,
    language: Language,
    repo: Option<&RepoState>,
    status: &BranchBaseStatus,
    lock: Option<RowLock>,
) -> gpui::Stateful<gpui::Div> {
    // A worktree holding the branch is shown by the kind icon, not a tag.
    if let Some(lock) = lock {
        line = line.child(tag(theme, lock_label(language, lock)));
    }
    if model::missing_tracking_ref(status).is_some() {
        line = line.child(info_tag(
            theme,
            language.text("Upstream missing", "缺少追蹤參照"),
        ));
    } else if model::old_tip(status, model::now_seconds()) {
        line = line.child(info_tag(theme, language.text("Tip ≥30d", "提交 ≥30 天")));
    }
    let unpushed = repo.map_or(0, |repo| model::unpushed(repo, &status.name));
    if unpushed > 0 {
        line = line.child(info_tag(
            theme,
            &match language {
                Language::English => format!("↑{unpushed} unpushed"),
                Language::TraditionalChinese => format!("↑{unpushed} 未推送"),
            },
        ));
    }
    line
}

fn divergence_badge(
    theme: AppTheme,
    language: Language,
    status: &BranchBaseStatus,
    min_width: Pixels,
) -> gpui::Div {
    let mut cell = div()
        .min_w(min_width)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_1p5()
        .text_size(theme.ui_text(11.0));
    match status.state() {
        BranchBaseState::SameAsBase => cell.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.colors.status.success.foreground)
                .child(language.text("= base", "= 基準")),
        ),
        BranchBaseState::Contained => cell.child(
            div()
                .text_color(theme.colors.foreground.secondary)
                .child(format!("↓{}", status.behind)),
        ),
        BranchBaseState::Ahead => cell.child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.colors.accent.foreground)
                .child(format!("↑{}", status.ahead)),
        ),
        BranchBaseState::LikelySquashed | BranchBaseState::Diverged => {
            cell = cell
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.colors.accent.foreground)
                        .child(format!("↑{}", status.ahead)),
                )
                .child(
                    div()
                        .text_color(theme.colors.foreground.secondary)
                        .child(format!("↓{}", status.behind)),
                );
            cell
        }
    }
}

fn row_leading_slot(
    this: &WorktreeFinishView,
    name: &str,
    is_checked: bool,
    checkable: bool,
    lock: Option<RowLock>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    let theme = this.theme;
    let language = Language::current(cx);
    let scale = ui_scale::UiScale::current(cx);
    let scaled_px = ui_scale::scaler(scale);
    let slot_width = scaled_px(20.0);
    if let Some(lock) = lock {
        return div()
            .id(SharedString::from(format!("branch_status_lock_{name}")))
            .w(slot_width)
            .h(scaled_px(18.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(icons::svg_icon(
                "icons/pin.svg",
                theme.colors.foreground.disabled,
                scaled_px(11.0),
            ))
            .gitcomet_tooltip(theme, lock_label(language, lock).into())
            .into_any_element();
    }
    if !checkable {
        return neutral_dot_slot(theme, scale);
    }
    let owned = name.to_owned();
    let check_state = if is_checked {
        GroupCheckState::Checked
    } else {
        GroupCheckState::Unchecked
    };
    tri_state_check_box(
        theme,
        SharedString::from(format!("branch_status_check_{name}")),
        check_state,
        scale,
    )
    .on_activate(
        false,
        controls::ControlActivation::Nested,
        cx.listener(move |this, _e: &gpui::ClickEvent, _, cx| {
            if let Some(draft) = this.branch_status.as_mut() {
                if !draft.checked.remove(&owned) {
                    draft.checked.insert(owned.clone());
                }
                draft.confirm_open = false;
            }
            cx.notify();
        }),
    )
    .debug_selector({
        let name = name.to_owned();
        move || format!("branch_status_check_{name}")
    })
    .into_any_element()
}

fn neutral_dot_slot(theme: AppTheme, scale: ui_scale::UiScale) -> AnyElement {
    div()
        .w(scale.px(20.0))
        .h(scale.px(18.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(scale.px(5.0))
                .rounded_full()
                .border_1()
                .border_color(theme.colors.foreground.disabled),
        )
        .into_any_element()
}

fn tri_state_check_box(
    theme: AppTheme,
    id: SharedString,
    state: GroupCheckState,
    scale: ui_scale::UiScale,
) -> gpui::Stateful<gpui::Div> {
    let active = state != GroupCheckState::Unchecked;
    let icon = match state {
        GroupCheckState::Checked => Some("icons/check.svg"),
        GroupCheckState::Partial => Some("icons/minus.svg"),
        GroupCheckState::Unchecked => None,
    };
    div()
        .id(id)
        .w(scale.px(20.0))
        .h(scale.px(18.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(
            div()
                .size(scale.px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme.radii.control.min(4.0)))
                .border_1()
                .border_color(if active {
                    theme.colors.accent.foreground
                } else {
                    theme.colors.stroke.control
                })
                .when_some(icon, |box_div, icon_path| {
                    box_div
                        .bg(theme.colors.accent.foreground)
                        .child(crate::view::icons::svg_icon(
                            icon_path,
                            theme.colors.surface.canvas,
                            scale.px(10.0),
                        ))
                }),
        )
}

pub(super) fn tag(theme: AppTheme, label: &str) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .text_size(theme.ui_text(10.5))
        .text_color(theme.colors.foreground.secondary)
        .child(label.to_owned())
}

fn info_tag(theme: AppTheme, label: &str) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .bg(theme.colors.status.info.background)
        .border_1()
        .border_color(theme.colors.status.info.border)
        .text_size(theme.ui_text(10.5))
        .text_color(theme.colors.status.info.foreground)
        .child(label.to_owned())
}
