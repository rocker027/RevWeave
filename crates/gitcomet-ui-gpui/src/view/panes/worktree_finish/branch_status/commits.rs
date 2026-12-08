//! The selected branch's own commits: what deleting it would drop, and where
//! it left the base. Each commit opens in the graph.

use super::WorktreeFinishView;
use super::model;
use super::rows::Measured;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BRANCH_UNIQUE_COMMITS_LIMIT, BranchBaseStatus};
use gitcomet_core::services::CancellationToken;

/// The listing the selected branch needs: `(base tip, branch tip)`. None
/// when nothing is selected or the branch has no commits the base lacks.
fn wanted(this: &WorktreeFinishView, repo_id: RepoId) -> Option<(CommitId, CommitId)> {
    let measured = super::rows::measured(this, repo_id)?;
    let selected = this.branch_status.as_ref()?.selected.as_ref()?;
    let status = measured
        .statuses
        .iter()
        .find(|status| &status.name == selected)?;
    (status.ahead > 0).then(|| (measured.base.tip.clone(), status.tip.clone()))
}

/// Requests the listing once per `(base tip, branch tip)`. A failed listing
/// is not retried on every model change; Refresh or selecting another branch
/// and back requests it again.
pub(super) fn sync(this: &mut WorktreeFinishView, repo_id: RepoId) {
    let Some(key) = wanted(this, repo_id) else {
        return;
    };
    let Some(draft) = this.branch_status.as_mut() else {
        return;
    };
    if draft.requested_commits.as_ref() == Some(&key) {
        return;
    }
    draft.requested_commits = Some(key.clone());
    let (base_tip, tip) = key;
    this.store.dispatch(Msg::LoadBranchCommits {
        repo_id,
        base_tip,
        tip,
        cancellation: CancellationToken::new(),
    });
}

fn short(id: &CommitId) -> String {
    id.as_ref().chars().take(10).collect()
}

pub(super) fn section(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    status: &BranchBaseStatus,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let title = match language {
        Language::English => format!("Commits not in the base ({})", status.ahead),
        Language::TraditionalChinese => format!("分支獨有提交（{}）", status.ahead),
    };
    let section = div()
        .debug_selector(|| "branch_status_commits".to_string())
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .text_size(theme.ui_text(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        );
    if status.ahead == 0 {
        return section.child(note(
            theme,
            language.text(
                "None. Every commit of this branch is already in the base.",
                "沒有。這個分支的提交都已在基準內。",
            ),
        ));
    }
    let slot = model::repo_by_id(&this.state, repo_id)
        .and_then(|repo| repo.branch_commits.as_ref())
        .filter(|slot| slot.base_tip == measured.base.tip && slot.tip == status.tip);
    match slot.map(|slot| &slot.result) {
        Some(Loadable::Ready(listed)) => {
            let mut section = section;
            for commit in &listed.commits {
                section = section.child(commit_row(theme, repo_id, commit, cx));
            }
            if listed.commits.len() < status.ahead {
                section = section.child(note(theme, &truncated(language, status.ahead)));
            }
            section.child(merge_base_row(this, repo_id, listed.merge_base.clone(), cx))
        }
        Some(Loadable::Error(error)) => section.child(note(theme, error)),
        _ => section.child(note(
            theme,
            language.text("Loading commits…", "正在讀取提交…"),
        )),
    }
}

fn truncated(language: Language, total: usize) -> String {
    match language {
        Language::English => {
            format!("Showing the newest {BRANCH_UNIQUE_COMMITS_LIMIT} of {total}.")
        }
        Language::TraditionalChinese => {
            format!("僅列出最新 {BRANCH_UNIQUE_COMMITS_LIMIT} 筆，共 {total} 筆。")
        }
    }
}

fn note(theme: AppTheme, text: &str) -> gpui::Div {
    div()
        .text_size(theme.ui_text(11.0))
        .text_color(theme.colors.foreground.secondary)
        .child(text.to_owned())
}

/// One clickable line: short id, then the text. Clicking reveals `target`.
fn reveal_line(
    theme: AppTheme,
    repo_id: RepoId,
    target: CommitId,
    text: String,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let id = short(&target);
    div()
        .id(SharedString::from(format!("branch_status_commit_{id}")))
        .debug_selector({
            let id = id.clone();
            move || format!("branch_status_commit_{id}")
        })
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .py_0p5()
        .rounded(px(theme.radii.row))
        .text_size(theme.ui_text(12.0))
        .control_interaction(
            controls::InteractionStyle::new(theme),
            controls::InteractionState::default(),
        )
        .on_activate(
            false,
            controls::ControlActivation::Composite,
            cx.listener(move |this, _e: &gpui::ClickEvent, _, cx| {
                super::row_menu::reveal(this, repo_id, target.clone(), cx);
            }),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme.colors.foreground.secondary)
                .child(id),
        )
        .child(div().flex_1().min_w_0().truncate().child(text))
}

fn commit_row(
    theme: AppTheme,
    repo_id: RepoId,
    commit: &gitcomet_core::domain::Commit,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    reveal_line(
        theme,
        repo_id,
        commit.id.clone(),
        commit.summary.to_string(),
        cx,
    )
    .child(
        div()
            .flex_shrink_0()
            .text_size(theme.ui_text(11.0))
            .text_color(theme.colors.foreground.secondary)
            .child(commit.author.to_string()),
    )
}

fn merge_base_row(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    merge_base: Option<CommitId>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    let theme = this.theme;
    let language = Language::current(cx);
    match merge_base {
        Some(id) => {
            let text = language
                .text(
                    "Fork point: where the branch left the base",
                    "分岔點：分支離開基準的提交",
                )
                .to_owned();
            reveal_line(theme, repo_id, id, text, cx).into_any_element()
        }
        None => note(
            theme,
            language.text("No common ancestor with the base.", "與基準沒有共同祖先。"),
        )
        .into_any_element(),
    }
}
