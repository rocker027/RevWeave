//! Bringing a branch the base already contains up to the base, for a branch
//! kept to follow it. `git fetch . <base>:refs/heads/<branch>` only moves the
//! branch by fast-forward and refuses a branch any worktree has checked out.

use super::WorktreeFinishView;
use super::model::{self, RowLock};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};
use gitcomet_state::msg::FetchMsg;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) enum FastForward {
    /// The local fetch that moves the branch to the base.
    Ready { refspec: String },
    /// Checked out in a worktree, which has to update it itself.
    CheckedOut,
}

/// Only a local branch the base contains and has moved past; a remote-only
/// branch would need a push. Protected trunks may follow the base too: their
/// protection only keeps them from deletion.
pub(in crate::view) fn fast_forward(
    state: &AppState,
    repo: &RepoState,
    base: &model::BaseOption,
    status: &BranchBaseStatus,
) -> Option<FastForward> {
    if status.state() != BranchBaseState::Contained
        || model::remote_only(repo, &status.name).is_some()
        || !state.git_runtime.is_available()
        || state.worktree_finish_protects_branch(repo.id, &status.name)
        || model::row_lock(state, repo, &base.refname, status) == Some(RowLock::Base)
    {
        return None;
    }
    repo.worktrees.ready()?;
    if model::holding_worktree(repo, &status.name).is_some() {
        return Some(FastForward::CheckedOut);
    }
    Some(FastForward::Ready {
        refspec: format!("{}:refs/heads/{}", base.refname, status.name),
    })
}

/// The fast-forward button, or why the row cannot have one.
pub(in crate::view) fn button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    base: &model::BaseOption,
    status: &BranchBaseStatus,
    repo: &RepoState,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Option<AnyElement> {
    let theme = this.theme;
    let language = Language::current(cx);
    match fast_forward(&this.state, repo, base, status)? {
        FastForward::Ready { refspec } => {
            let label = format!(
                "{} {}",
                language.text("Fast-forward to", "快轉到"),
                base.label
            );
            let tooltip: SharedString = label.clone().into();
            Some(
                components::Button::new("branch_status_fast_forward", label)
                    .style(components::ButtonStyle::Outlined)
                    // 基準名可能很長，截斷後以提示顯示完整文字。
                    .truncate_label()
                    .on_click(theme, cx, move |this, _, _, cx| {
                        this.store.dispatch(Msg::Fetch(FetchMsg::Refspecs {
                            repo_id,
                            remote: ".".into(),
                            refspecs: vec![refspec.clone()],
                        }));
                        cx.notify();
                    })
                    .gitcomet_tooltip(theme, tooltip)
                    .debug_selector(|| "branch_status_fast_forward".to_string())
                    .into_any_element(),
            )
        }
        FastForward::CheckedOut => Some(
            div()
                .w_full()
                .text_size(theme.ui_text(11.5))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "Checked out in a worktree: pull or merge there to bring it up to the base.",
                    "已在工作樹簽出，請在該工作樹以拉取或合併跟上基準。",
                ))
                .into_any_element(),
        ),
    }
}

#[cfg(test)]
mod tests;
