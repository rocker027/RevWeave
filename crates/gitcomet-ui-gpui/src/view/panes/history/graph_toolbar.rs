//! Navigation and comparison actions for both commit history renderers.
use super::*;
use crate::view::caches::{HistoryBranchSteps, short_commit_sha};

mod controls;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GraphAction {
    Head,
    GoTo,
    Find,
    Newer,
    Older,
    Mark,
    Base,
    Compare,
    Clear,
}

/// Keep both ends distinguishable if the usual history abbreviations collide.
fn target_sha<'a>(base: &CommitId, target: &'a CommitId) -> &'a str {
    let sha = target.as_ref();
    let short = short_commit_sha(sha);
    if short != short_commit_sha(base.as_ref()) {
        return short;
    }
    let common = sha
        .bytes()
        .zip(base.as_ref().bytes())
        .take_while(|(a, b)| a == b)
        .count();
    sha.get(..=common).unwrap_or(sha)
}

impl HistoryView {
    /// A range may span the entire index. Check the pending intent without
    /// materializing it while the store catches up with the user's input.
    fn graph_multi_selection(&self, repo: &RepoState) -> bool {
        match self.pending_history_selections.back() {
            Some(pending) => match &pending.multi_selection {
                PendingHistoryMembers::Commits(selection) => selection.is_multi(),
                PendingHistoryMembers::IndexedRange { rows, .. } => rows.start() != rows.end(),
            },
            None => repo.history_state.multi_selection.is_multi(),
        }
    }

    fn graph_selection(&mut self) -> Option<(CommitId, HistoryBranchSteps)> {
        let show_worktree = if self.indexed.presentation.is_some() {
            self.indexed.plan.show_working_tree_summary_row()
        } else {
            self.ensure_history_list_plan()
                .show_working_tree_summary_row()
        };
        let repo = self.active_repo()?;
        if self.graph_multi_selection(repo) {
            return None;
        }
        let HistoryPrimarySelection::Commit(id) =
            self.history_navigation_selection(repo, show_worktree)?
        else {
            return None;
        };
        let repo_id = repo.id;
        let steps = if self.indexed.presentation.is_some() {
            self.indexed.branch_steps(repo_id, &id)?
        } else {
            let cache = &self.history_cache.as_ref()?.base;
            if cache.request.repo_id != repo_id {
                return None;
            }
            *cache
                .paged_branch_steps
                .get(*cache.visible_ix_by_commit.get(&id)?)?
        };
        Some((id, steps))
    }

    pub(super) fn graph_comparison_key(
        &mut self,
        compare: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(repo) = self.active_repo() else {
            return false;
        };
        let action = if compare {
            GraphAction::Compare
        } else if repo.navigation.comparison_mark.is_some() {
            GraphAction::Clear
        } else {
            GraphAction::Mark
        };
        self.activate_graph_action(action, window, cx);
        true
    }

    fn graph_compare(&mut self, action: GraphAction, repo_id: RepoId, base: Option<CommitId>) {
        let Some((commit_id, _)) = self.graph_selection() else {
            return;
        };
        let msg = match (action, base) {
            (GraphAction::Mark, None) => Msg::MarkForComparison {
                repo_id,
                label: short_commit_sha(commit_id.as_ref()).to_owned(),
                commit_id,
            },
            (GraphAction::Compare, Some(id)) if id != commit_id => Msg::CompareWithMarked {
                repo_id,
                label: target_sha(&id, &commit_id).to_owned(),
                commit_id,
            },
            _ => return,
        };
        self.store.dispatch(msg);
    }

    fn activate_graph_action(
        &mut self,
        action: GraphAction,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self.active_repo() else {
            return;
        };
        let repo_id = repo.id;
        let base = repo
            .navigation
            .comparison_mark
            .as_ref()
            .map(|mark| mark.commit_id.clone());
        window.focus(&self.history_panel_focus_handle, cx);
        match action {
            GraphAction::Head => {
                self.jump_to_head(window, cx);
            }
            GraphAction::GoTo => {
                let _ = self
                    .root_view
                    .update(cx, |root, cx| root.toggle_reveal_commit(window, cx));
            }
            GraphAction::Find => self.open_history_find(window, cx),
            GraphAction::Newer | GraphAction::Older => {
                let direction = if action == GraphAction::Older { 1 } else { -1 };
                self.history_select_on_branch(direction, cx);
            }
            GraphAction::Base => {
                if let Some(id) = base {
                    self.reveal_graph_commit(repo_id, id, window, cx);
                }
            }
            GraphAction::Clear => self.store.dispatch(Msg::ClearComparisonMark { repo_id }),
            GraphAction::Mark | GraphAction::Compare => self.graph_compare(action, repo_id, base),
        }
        cx.notify();
    }
}
