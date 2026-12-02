//! The deletion confirmation: what will be lost, and whether worktrees that
//! hold checked branches are removed with them.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice};
use super::rows::Batch;
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::MeasuredBranchDeletion;

pub(super) fn confirmation(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    batch: &Batch,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let held = batch
        .branches
        .iter()
        .filter(|branch| branch.worktree.is_some())
        .count();
    div()
        .debug_selector(|| "branch_status_confirm".to_string())
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2p5()
        .bg(theme.colors.surface.raised)
        .border_t_2()
        .border_color(theme.colors.status.danger.border)
        .child(
            div()
                .text_size(theme.ui_text(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child(question(this, repo_id, language, batch)),
        )
        .children(unmerged_warning(this, repo_id, language, batch))
        .children(worktree_question(theme, language, batch))
        .child(
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "Each branch is checked again first: it must still be at the measured commit, and a contained branch must still be in the base. Branches that changed are skipped. Remote branches are not touched.",
                    "刪除前會逐筆重新核對：分支仍在檢視時的提交，已併入的分支也仍在基準內。有變動的分支會跳過。遠端分支不受影響。",
                )),
        )
        .child(buttons(this, repo_id, language, batch.branches.len(), held, cx))
}

fn question(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    batch: &Batch,
) -> String {
    let names: Vec<String> = batch
        .branches
        .iter()
        .map(|branch| branch.name.clone())
        .collect();
    let count = names.len();
    let list = gitcomet_state::name_summary::elide_names(&names, ", ");
    let base = match super::current_base(this, repo_id) {
        Some(BaseChoice::Ready(base)) => base.label,
        _ => String::new(),
    };
    match language {
        Language::English => {
            format!("Delete {count} local branch(es) measured against {base}: {list}?")
        }
        Language::TraditionalChinese => {
            format!("要刪除 {count} 個以 {base} 為基準比對的本機分支嗎？{list}")
        }
    }
}

/// Unmerged branches lose the commits the base lacks; unpushed ones exist
/// nowhere else, so each count is shown per branch.
fn unmerged_warning(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    batch: &Batch,
) -> Option<gpui::Div> {
    let repo = model::repo_by_id(&this.state, repo_id)?;
    let measured = super::rows::measured(this, repo_id)?;
    let lines: Vec<String> = batch
        .branches
        .iter()
        .filter(|branch| branch.allow_unmerged)
        .map(|branch| {
            let ahead = measured
                .statuses
                .iter()
                .find(|status| status.name == branch.name)
                .map_or(0, |status| status.ahead);
            unmerged_line(language, branch, ahead, model::unpushed(repo, &branch.name))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let theme = this.theme;
    let header = match language {
        Language::English => format!(
            "{} branch(es) have commits the base lacks. Deleting them can lose those commits for good:",
            lines.len()
        ),
        Language::TraditionalChinese => format!(
            "其中 {} 個分支有基準沒有的提交，刪除後這些提交可能無法找回：",
            lines.len()
        ),
    };
    Some(
        div()
            .debug_selector(|| "branch_status_confirm_unmerged".to_string())
            .flex()
            .flex_col()
            .gap_0p5()
            .p_2()
            .rounded(px(theme.radii.row))
            .bg(theme.colors.status.danger.background)
            .border_1()
            .border_color(theme.colors.status.danger.border)
            .text_size(theme.ui_text(11.5))
            .text_color(theme.colors.status.danger.foreground)
            .child(header)
            .child(lines.join("、")),
    )
}

fn unmerged_line(
    language: Language,
    branch: &MeasuredBranchDeletion,
    ahead: usize,
    unpushed: usize,
) -> String {
    match (language, unpushed) {
        (Language::English, 0) => format!("{} (+{ahead})", branch.name),
        (Language::English, _) => format!("{} (+{ahead}, {unpushed} unpushed)", branch.name),
        (Language::TraditionalChinese, 0) => format!("{}（+{ahead}）", branch.name),
        (Language::TraditionalChinese, _) => {
            format!("{}（+{ahead}，未推送 {unpushed}）", branch.name)
        }
    }
}

/// Git cannot delete a branch a worktree has checked out, so keeping the
/// worktree means skipping that branch.
fn worktree_question(theme: AppTheme, language: Language, batch: &Batch) -> Option<gpui::Div> {
    let paths: Vec<String> = batch
        .branches
        .iter()
        .filter_map(|branch| {
            let path = branch.worktree.as_ref()?;
            Some(format!("{} → {}", branch.name, path.display()))
        })
        .collect();
    if paths.is_empty() {
        return None;
    }
    let question = match language {
        Language::English => format!(
            "{} checked branch(es) are used by a worktree. Remove those worktrees too? Git cannot delete a branch a worktree uses, so keeping a worktree skips its branch. A worktree is kept when it has uncommitted or untracked changes, an operation in progress, or no longer has the branch at the checked commit. Git-ignored files in a removed worktree (build outputs, .env and the like) are deleted with it.",
            paths.len()
        ),
        Language::TraditionalChinese => format!(
            "已勾選的分支中有 {} 個由工作樹使用中。要一併刪除這些工作樹嗎？Git 不能刪除工作樹使用中的分支，保留工作樹就會跳過該分支。工作樹有未提交或未追蹤變更、有進行中的 Git 操作，或已不在檢視時的分支與提交時，會保留不刪。被刪除的工作樹內，被 Git 忽略的檔案（例如 build 輸出、.env）會一起刪除。",
            paths.len()
        ),
    };
    Some(
        div()
            .debug_selector(|| "branch_status_confirm_worktrees".to_string())
            .flex()
            .flex_col()
            .gap_0p5()
            .p_2()
            .rounded(px(theme.radii.row))
            .bg(theme.colors.status.warning.background)
            .border_1()
            .border_color(theme.colors.status.warning.border)
            .text_size(theme.ui_text(11.5))
            .text_color(theme.colors.status.warning.foreground)
            .child(question)
            .children(paths.into_iter().map(|line| {
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(line)
            })),
    )
}

fn buttons(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    language: Language,
    total: usize,
    held: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let cancel = components::Button::new(
        "branch_status_confirm_cancel",
        language.text("Cancel", "取消"),
    )
    .style(components::ButtonStyle::Outlined)
    .on_click(theme, cx, |this, _, _, cx| {
        if let Some(draft) = this.branch_status.as_mut() {
            draft.confirm_open = false;
        }
        cx.notify();
    });
    let row = div().flex().justify_end().gap_2().child(cancel);
    let danger = components::ButtonStyle::Danger;
    if held == 0 {
        let label = language.text("Delete", "確認刪除").to_owned();
        let go = DeleteChoice::new("branch_status_confirm_go", label, danger);
        return row.child(go.button(theme, repo_id, false, cx));
    }
    let skip = match language {
        Language::English => format!("Keep worktrees, skip {held}"),
        Language::TraditionalChinese => format!("保留工作樹，跳過 {held} 個"),
    };
    let keep = DeleteChoice {
        disabled: held == total,
        ..DeleteChoice::new(
            "branch_status_confirm_keep_worktrees",
            skip,
            components::ButtonStyle::Outlined,
        )
    };
    let label = language
        .text("Delete with worktrees", "一併刪除工作樹")
        .to_owned();
    let with = DeleteChoice::new("branch_status_confirm_with_worktrees", label, danger);
    row.child(keep.button(theme, repo_id, false, cx))
        .child(with.button(theme, repo_id, true, cx))
}

/// One way to confirm the deletion.
struct DeleteChoice {
    id: &'static str,
    label: String,
    style: components::ButtonStyle,
    disabled: bool,
}

impl DeleteChoice {
    fn new(id: &'static str, label: String, style: components::ButtonStyle) -> Self {
        Self {
            id,
            label,
            style,
            disabled: false,
        }
    }

    fn button(
        self,
        theme: AppTheme,
        repo_id: RepoId,
        remove_worktrees: bool,
        cx: &mut gpui::Context<WorktreeFinishView>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = self.id;
        components::Button::new(id, self.label)
            .style(self.style)
            .disabled(self.disabled)
            .on_click(theme, cx, move |this, _, _, cx| {
                super::delete_checked(this, repo_id, remove_worktrees);
                cx.notify();
            })
            .debug_selector(move || id.to_string())
    }
}
