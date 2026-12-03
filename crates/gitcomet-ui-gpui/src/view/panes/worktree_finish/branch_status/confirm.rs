//! The deletion confirmation: what will be lost, which branches leave the
//! shared remote, and whether worktrees that hold checked branches are
//! removed with them.

use super::WorktreeFinishView;
use super::model::{self, BaseChoice};
use super::rows::Batch;
use crate::localization::Language;
use crate::view::*;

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
        .children(remote_warning(theme, language, batch))
        .children(unmerged_warning(this, repo_id, language, batch))
        .children(worktree_question(theme, language, batch))
        .child(
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(recheck_note(language, batch)),
        )
        .child(buttons(this, repo_id, language, batch.total(), held, cx))
}

/// What is checked again right before deleting, for the kinds in the batch.
fn recheck_note(language: Language, batch: &Batch) -> &'static str {
    match (batch.branches.is_empty(), batch.remote.is_empty()) {
        (false, true) => language.text(
            "Each branch is checked again first: it must still be at the measured commit, and a contained branch must still be in the base. Branches that changed are skipped. Their remote branches are not touched.",
            "刪除前會逐筆重新核對：分支仍在檢視時的提交，已併入的分支也仍在基準內。有變動的分支會跳過。這些分支在遠端的同名分支不受影響。",
        ),
        (true, false) => language.text(
            "A remote branch is deleted only while the remote still has it at the measured commit. One someone pushed to since the last fetch is kept; the push then reports a failure, but the other branches are still deleted.",
            "遠端分支只會在遠端仍停在檢視時的提交才刪除。上次拉取後有人推送過的分支會保留，此時推送會回報失敗，但其他分支仍會刪除。",
        ),
        _ => language.text(
            "Each local branch is checked again first: it must still be at the measured commit, and a contained branch must still be in the base; one that changed is skipped. A remote branch is deleted only while the remote still has it at the measured commit. One someone pushed to since the last fetch is kept; the push then reports a failure, but the other branches are still deleted.",
            "本機分支刪除前會逐筆重新核對：仍在檢視時的提交，已併入的分支也仍在基準內，有變動就跳過。遠端分支只會在遠端仍停在檢視時的提交才刪除。上次拉取後有人推送過的分支會保留，此時推送會回報失敗，但其他分支仍會刪除。",
        ),
    }
}

/// Deleting from the remote removes the branch for every collaborator, and
/// nothing local keeps its commits once the tracking ref is pruned.
fn remote_warning(theme: AppTheme, language: Language, batch: &Batch) -> Option<gpui::Div> {
    if batch.remote.is_empty() {
        return None;
    }
    let labels: Vec<String> = batch
        .remote
        .iter()
        .map(|deletion| deletion.branch.label.clone())
        .collect();
    let header = match language {
        Language::English => format!(
            "{} branch(es) will be deleted from the remote with git push --delete. Everyone using that remote loses them, and this cannot be undone locally:",
            labels.len()
        ),
        Language::TraditionalChinese => format!(
            "其中 {} 個分支會用 git push --delete 從遠端刪除。所有使用該遠端的人都會失去這些分支，且無法從本機復原：",
            labels.len()
        ),
    };
    Some(
        div()
            .debug_selector(|| "branch_status_confirm_remote".to_string())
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
            .child(gitcomet_state::name_summary::elide_names(&labels, "、")),
    )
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
        .chain(
            batch
                .remote
                .iter()
                .map(|deletion| deletion.branch.label.clone()),
        )
        .collect();
    let list = gitcomet_state::name_summary::elide_names(&names, ", ");
    let base = match super::current_base(this, repo_id) {
        Some(BaseChoice::Ready(base)) => base.label,
        _ => String::new(),
    };
    let (local, remote) = (batch.branches.len(), batch.remote.len());
    match (language, local, remote) {
        (Language::English, _, 0) => {
            format!("Delete {local} local branch(es) measured against {base}: {list}?")
        }
        (Language::English, 0, _) => {
            format!("Delete {remote} remote branch(es) measured against {base}: {list}?")
        }
        (Language::English, _, _) => format!(
            "Delete {local} local and {remote} remote branch(es) measured against {base}: {list}?"
        ),
        (Language::TraditionalChinese, _, 0) => {
            format!("要刪除 {local} 個以 {base} 為基準比對的本機分支嗎？{list}")
        }
        (Language::TraditionalChinese, 0, _) => {
            format!("要從遠端刪除 {remote} 個以 {base} 為基準比對的分支嗎？{list}")
        }
        (Language::TraditionalChinese, _, _) => format!(
            "要刪除 {local} 個本機分支，並從遠端刪除 {remote} 個分支嗎？兩者都以 {base} 為基準比對。{list}"
        ),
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
    let unmerged_names = batch
        .branches
        .iter()
        .filter(|branch| branch.allow_unmerged)
        .map(|branch| branch.name.as_str())
        .chain(
            batch
                .remote
                .iter()
                .filter(|deletion| deletion.unmerged)
                .map(|deletion| deletion.branch.label.as_str()),
        );
    let lines: Vec<String> = unmerged_names
        .map(|name| {
            let ahead = measured
                .statuses
                .iter()
                .find(|status| status.name == name)
                .map_or(0, |status| status.ahead);
            unmerged_line(language, name, ahead, model::unpushed(repo, name))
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

fn unmerged_line(language: Language, name: &str, ahead: usize, unpushed: usize) -> String {
    match (language, unpushed) {
        (Language::English, 0) => format!("{name} (+{ahead})"),
        (Language::English, _) => format!("{name} (+{ahead}, {unpushed} unpushed)"),
        (Language::TraditionalChinese, 0) => format!("{name}（+{ahead}）"),
        (Language::TraditionalChinese, _) => {
            format!("{name}（+{ahead}，未推送 {unpushed}）")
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
