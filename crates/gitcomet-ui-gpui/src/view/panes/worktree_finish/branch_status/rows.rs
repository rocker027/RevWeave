//! The branch list and the selected branch's details.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice, BaseOption, RowLock};
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};
use gitcomet_core::domain::CommitId;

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
    let statuses = model::measurement_is_current(repo, &base, &model::local_tips(repo))?;
    Some(Measured { base, statuses })
}

pub(super) struct Batch {
    pub base_ref: String,
    pub branches: Vec<(String, CommitId)>,
}

pub(super) fn current_batch(this: &WorktreeFinishView, repo_id: RepoId) -> Option<Batch> {
    let measured = measured(this, repo_id)?;
    let repo = model::repo_by_id(&this.state, repo_id)?;
    let checked = &this.branch_status.as_ref()?.checked;
    let branches = model::deletion_batch(
        &this.state,
        repo,
        &measured.base.refname,
        &measured.statuses,
        checked,
    );
    Some(Batch {
        base_ref: measured.base.refname,
        branches,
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

fn verdict(language: Language, state: BranchBaseState) -> &'static str {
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
            "Some commits are not in the base, but merging the branch would not change the base's files. This is an inference, not proof, so it is not offered for bulk deletion.",
            "有提交不在基準內，但合併後的檔案內容和基準相同。這是推論，不是 Git 證明，所以不提供批次刪除。",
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

fn counts(language: Language, status: &BranchBaseStatus) -> String {
    match (status.state(), language) {
        (BranchBaseState::SameAsBase, _) => "—".to_owned(),
        (BranchBaseState::Contained, Language::English) => format!("{} behind", status.behind),
        (BranchBaseState::Contained, Language::TraditionalChinese) => {
            format!("落後 {}", status.behind)
        }
        (BranchBaseState::Ahead, Language::English) => format!("{} ahead", status.ahead),
        (BranchBaseState::Ahead, Language::TraditionalChinese) => format!("領先 {}", status.ahead),
        _ => format!("+{} / −{}", status.ahead, status.behind),
    }
}

/// Groups in display order, each with its own header, honoring the filter.
pub(super) fn list(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let filter = this.branch_status.as_ref().and_then(|draft| draft.filter);
    let mut list = div()
        .id("branch_status_list")
        .debug_selector(|| "branch_status_list".to_string())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_1()
        .py_1();
    for state in BranchBaseState::ALL {
        if filter.is_some_and(|filter| filter != state) {
            continue;
        }
        let group: Vec<&BranchBaseStatus> = measured
            .statuses
            .iter()
            .filter(|status| status.state() == state)
            .collect();
        if group.is_empty() {
            continue;
        }
        list = list.child(group_header(this, repo_id, measured, state, &group, cx));
        for status in group {
            list = list.child(row(this, repo_id, &measured.base.refname, status, cx));
        }
    }
    list
}

fn group_header(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    state: BranchBaseState,
    group: &[&BranchBaseStatus],
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let checkable: Vec<String> = model::repo_by_id(&this.state, repo_id)
        .map(|repo| {
            group
                .iter()
                .filter(|status| {
                    model::can_check(&this.state, repo, &measured.base.refname, status)
                })
                .map(|status| status.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let checked = this.branch_status.as_ref().map(|draft| &draft.checked);
    let all_on = !checkable.is_empty()
        && checked.is_some_and(|checked| checkable.iter().all(|name| checked.contains(name)));
    let mut header = div()
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .pt_2()
        .pb_0p5()
        .text_size(theme.ui_text(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.colors.foreground.secondary);
    if !checkable.is_empty() {
        header = header.child(
            components::Button::new(
                format!("branch_status_group_{state:?}"),
                if all_on { "☑" } else { "☐" },
            )
            .style(components::ButtonStyle::Subtle)
            .on_click(theme, cx, move |this, _, _, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    for name in &checkable {
                        if all_on {
                            draft.checked.remove(name);
                        } else {
                            draft.checked.insert(name.clone());
                        }
                    }
                }
                cx.notify();
            })
            .gitcomet_tooltip(
                theme,
                language
                    .text("Check or uncheck this group", "勾選或取消此群組")
                    .into(),
            )
            .debug_selector(move || format!("branch_status_group_{state:?}")),
        );
    }
    header
        .child(
            div()
                .size(px(7.0))
                .rounded_full()
                .bg(state_color(theme, state)),
        )
        .child(match language {
            Language::English => format!("{} ({})", state_label(language, state), group.len()),
            Language::TraditionalChinese => {
                format!("{}（{}）", state_label(language, state), group.len())
            }
        })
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
    let repo = model::repo_by_id(&this.state, repo_id);
    let lock = repo.and_then(|repo| model::row_lock(&this.state, repo, base_refname, &status.name));
    let checkable =
        repo.is_some_and(|repo| model::can_check(&this.state, repo, base_refname, status));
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
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .py_0p5()
        .rounded(px(theme.radii.row))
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
                    cx.notify();
                }
            }),
        );
    line = line.child(checkbox(this, &name, is_checked, checkable, lock, cx));
    line = line.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(theme.ui_text(12.0))
            .child(name.clone()),
    );
    if let Some(lock) = lock {
        line = line.child(tag(theme, lock_label(language, lock)));
    }
    let unpushed = repo.map_or(0, |repo| model::unpushed(repo, &status.name));
    if unpushed > 0 {
        line = line.child(tag(
            theme,
            &match language {
                Language::English => format!("{unpushed} unpushed"),
                Language::TraditionalChinese => format!("未推送 {unpushed}"),
            },
        ));
    }
    line.child(
        div()
            .flex_shrink_0()
            .text_size(theme.ui_text(11.0))
            .text_color(theme.colors.foreground.secondary)
            .child(counts(language, status)),
    )
}

fn checkbox(
    this: &WorktreeFinishView,
    name: &str,
    is_checked: bool,
    checkable: bool,
    lock: Option<RowLock>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    let theme = this.theme;
    // A locked row explains itself with its lock tag; it keeps only the column.
    if lock.is_some() || !checkable {
        return div().w(px(22.0)).flex_shrink_0().into_any_element();
    }
    let owned = name.to_owned();
    components::Button::new(
        SharedString::from(format!("branch_status_check_{name}")),
        if is_checked { "☑" } else { "☐" },
    )
    .style(components::ButtonStyle::Subtle)
    .on_click(theme, cx, move |this, _, _, cx| {
        if let Some(draft) = this.branch_status.as_mut()
            && !draft.checked.remove(&owned)
        {
            draft.checked.insert(owned.clone());
        }
        cx.notify();
    })
    .debug_selector({
        let name = name.to_owned();
        move || format!("branch_status_check_{name}")
    })
    .into_any_element()
}

fn tag(theme: AppTheme, label: &str) -> gpui::Div {
    div()
        .flex_shrink_0()
        .px_1()
        .rounded(px(theme.radii.row))
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .text_size(theme.ui_text(10.0))
        .text_color(theme.colors.foreground.secondary)
        .child(label.to_owned())
}

/// The selected branch, or a hint to select one.
pub(super) fn detail(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let pane = div()
        .id("branch_status_detail")
        .debug_selector(|| "branch_status_detail".to_string())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap_2();
    let selected = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.selected.as_ref());
    let Some(status) = selected.and_then(|name| measured.statuses.iter().find(|s| &s.name == name))
    else {
        return pane.child(
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "Select a branch to see its details.",
                    "選擇左側分支查看詳情。",
                )),
        );
    };
    let repo = model::repo_by_id(&this.state, repo_id);
    let state = status.state();
    let mut pane = pane
        .child(
            div()
                .text_size(theme.ui_text(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(status.name.clone()),
        )
        .child(
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(state_color(theme, state))
                .child(state_label(language, state)),
        )
        .child(
            div()
                .text_size(theme.ui_text(12.0))
                .p_2()
                .rounded(px(theme.radii.row))
                .bg(theme.colors.surface.raised)
                .child(verdict(language, state)),
        );
    for (label, value) in facts(language, measured, status, repo) {
        pane = pane.child(fact_row(theme, label, value));
    }
    pane
}

fn facts(
    language: Language,
    measured: &Measured,
    status: &BranchBaseStatus,
    repo: Option<&RepoState>,
) -> Vec<(&'static str, String)> {
    let mut facts = vec![
        (language.text("Base", "基準"), measured.base.label.clone()),
        (
            language.text("Ahead / behind", "領先／落後"),
            format!("{} / {}", status.ahead, status.behind),
        ),
        (
            language.text("Tip", "頂端提交"),
            status.tip.as_ref().chars().take(10).collect(),
        ),
    ];
    let Some(repo) = repo else {
        return facts;
    };
    let unpushed = model::unpushed(repo, &status.name);
    if unpushed > 0 {
        facts.push((
            language.text("Unpushed", "未推送"),
            match language {
                Language::English => format!("{unpushed} commit(s) not on the upstream"),
                Language::TraditionalChinese => format!("{unpushed} 個提交不在 upstream"),
            },
        ));
    }
    if let Some(path) = model::holding_worktree(repo, &status.name) {
        facts.push((
            language.text("Worktree", "工作樹"),
            path.display().to_string(),
        ));
    }
    facts
}

fn fact_row(theme: AppTheme, label: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .gap_2()
        .text_size(theme.ui_text(12.0))
        .child(
            div()
                .w(px(96.0))
                .flex_shrink_0()
                .text_color(theme.colors.foreground.secondary)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}
