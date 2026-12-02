//! Branch status: every local branch measured against a chosen base, with
//! bulk deletion of the ones the base already contains.

use super::WorktreeFinishView;
use gitcomet_core::branch_status::BranchBaseState;
use gitcomet_core::services::CancellationToken;
use gitcomet_state::model::{Loadable, RepoId, RepositoryPreferenceUpdate};
use gitcomet_state::msg::Msg;
use std::collections::BTreeSet;

mod commits;
mod confirm;
mod inspector;
pub(in crate::view) mod model;
mod panel;
mod row_menu;
mod rows;

pub(in crate::view) use panel::panel;

/// View-local choices; the measurement itself lives in the store.
#[derive(Clone, Debug, Default)]
pub(in crate::view) struct BranchStatusDraft {
    /// Measurement identity for the current selection and confirmation.
    selection_key: Option<u64>,
    pub filter: Option<BranchBaseState>,
    pub collapsed: BTreeSet<BranchBaseState>,
    pub checked: BTreeSet<String>,
    pub selected: Option<String>,
    /// Reveal the keyboard selection once the list has its rendered child order.
    reveal_selection: bool,
    pub base_picker_anchor: Option<gpui::Point<gpui::Pixels>>,
    /// The branch whose context menu is open, and where it opened.
    pub row_menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    pub confirm_open: bool,
    /// Lets branches the base does not contain be checked. View-local and off
    /// by default, so every new visit starts from the safe set.
    pub allow_unmerged: bool,
    /// The request last sent, so an unchanged repository is not re-measured.
    pub requested_key: Option<u64>,
    /// The `(base tip, branch tip)` whose own commits were last requested.
    pub requested_commits: Option<(
        gitcomet_core::domain::CommitId,
        gitcomet_core::domain::CommitId,
    )>,
}

impl BranchStatusDraft {
    fn set_allow_unmerged(&mut self, allow: bool, contained: &BTreeSet<String>) {
        self.allow_unmerged = allow;
        self.confirm_open = false;
        if !allow {
            self.checked.retain(|name| contained.contains(name));
        }
    }

    fn reconcile_selection(&mut self, key: Option<u64>) {
        if self.selection_key != key {
            self.selection_key = key;
            self.checked.clear();
            self.confirm_open = false;
        }
    }
}

/// Follow the shared repository preference, falling back to a trunk default.
pub(in crate::view) fn current_base(
    this: &WorktreeFinishView,
    repo_id: RepoId,
) -> Option<model::BaseChoice> {
    let repo = model::repo_by_id(&this.state, repo_id)?;
    Some(model::choose_base(
        &model::base_options(repo),
        repo.branch_status_base(),
    ))
}

/// Loads missing inputs and re-measures whenever the base or any branch tip
/// changed since the last request.
pub(in crate::view) fn sync(this: &mut WorktreeFinishView, repo_id: RepoId, cx: &gpui::App) {
    let Some(repo) = model::repo_by_id(&this.state, repo_id) else {
        return;
    };
    // Only a list never requested is loaded here. A failed load stays failed
    // until Refresh: retrying on every model change would loop on the error.
    let reload_branches = matches!(repo.branches, Loadable::NotLoaded);
    let reload_worktrees = matches!(repo.worktrees, Loadable::NotLoaded);
    let reload_remote = matches!(repo.remote_branches, Loadable::NotLoaded);
    let reload_ref_metadata = matches!(repo.ref_metadata, Loadable::NotLoaded);
    let base = current_base(this, repo_id);
    let request = match base {
        Some(model::BaseChoice::Ready(base)) => {
            let tips = model::local_tips(repo);
            Some((model::request_key(&base, &tips), base, tips))
        }
        _ => None,
    };
    if let Some(draft) = this.branch_status.as_mut() {
        draft.reconcile_selection(request.as_ref().map(|(key, _, _)| *key));
    }
    if reload_branches {
        this.store.dispatch(Msg::RefreshBranches { repo_id });
    }
    if reload_remote {
        this.store.dispatch(Msg::RefreshRemoteBranches { repo_id });
    }
    if reload_worktrees {
        this.store.dispatch(Msg::LoadWorktrees { repo_id });
    }
    if reload_ref_metadata {
        this.store.dispatch(Msg::LoadRefMetadata { repo_id });
    }
    reconcile_selected_branch(this, repo_id, cx);
    let Some((key, base, tips)) = request else {
        return;
    };
    let Some(draft) = this.branch_status.as_mut() else {
        return;
    };
    if repo_is_unloaded(&this.state, repo_id) || draft.requested_key == Some(key) {
        commits::sync(this, repo_id);
        return;
    }
    draft.requested_key = Some(key);
    this.store.dispatch(Msg::LoadBranchStatus {
        repo_id,
        base_ref: base.refname,
        base_tip: base.tip,
        branches: tips,
        cancellation: CancellationToken::new(),
    });
}

pub(in crate::view) fn reconcile_selected_branch(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    cx: &gpui::App,
) {
    let Some(measured) = rows::measured(this, repo_id) else {
        return;
    };
    let query = this.branch_status_filter_input.read(cx).text().to_owned();
    let Some(draft) = this.branch_status.as_mut() else {
        return;
    };
    let visible = model::visible_names(&measured.statuses, draft.filter, &query, &draft.collapsed);
    let still_visible = draft
        .selected
        .as_deref()
        .is_some_and(|name| visible.contains(&name));
    if !still_visible {
        draft.selected = visible.first().map(|name| (*name).to_owned());
        commits::sync(this, repo_id);
    }
}

pub(in crate::view) fn handle_key_down(
    this: &mut WorktreeFinishView,
    event: &gpui::KeyDownEvent,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let Some((repo_id, super::WorktreePopoverKind::BranchStatus)) = this.route.clone() else {
        return false;
    };
    let input_focused = is_any_filter_focused(this, window, cx);
    if is_find_shortcut(&event.keystroke) || (!input_focused && is_slash_shortcut(&event.keystroke))
    {
        let focus = this.branch_status_filter_input.read(cx).focus_handle();
        window.focus(&focus, cx);
        return true;
    }
    if event.keystroke.key == "escape" && event.keystroke.modifiers == gpui::Modifiers::default() {
        return handle_escape(this, window, cx);
    }
    if input_focused || event.keystroke.modifiers != gpui::Modifiers::default() {
        return false;
    }
    match event.keystroke.key.as_str() {
        "down" => step_row_selection(this, repo_id, true, cx),
        "up" => step_row_selection(this, repo_id, false, cx),
        "space" => toggle_selected_check(this, repo_id, cx),
        _ => false,
    }
}

fn is_any_filter_focused(this: &WorktreeFinishView, window: &gpui::Window, cx: &gpui::App) -> bool {
    this.branch_status_filter_input
        .read(cx)
        .focus_handle()
        .is_focused(window)
        || this
            .worktree_finish_target_filter_input
            .read(cx)
            .focus_handle()
            .is_focused(window)
}

fn is_find_shortcut(keystroke: &gpui::Keystroke) -> bool {
    let find_modifier = if cfg!(target_os = "macos") {
        keystroke.modifiers.platform && !keystroke.modifiers.control
    } else {
        keystroke.modifiers.control && !keystroke.modifiers.platform
    };
    find_modifier && !keystroke.modifiers.alt && !keystroke.modifiers.shift && keystroke.key == "f"
}

fn is_slash_shortcut(keystroke: &gpui::Keystroke) -> bool {
    keystroke.modifiers == gpui::Modifiers::default() && keystroke.key == "/"
}

fn handle_escape(
    this: &mut WorktreeFinishView,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let filter_focused = this
        .branch_status_filter_input
        .read(cx)
        .focus_handle()
        .is_focused(window);
    let has_query = !this
        .branch_status_filter_input
        .read(cx)
        .text()
        .trim()
        .is_empty();
    let Some(draft) = this.branch_status.as_mut() else {
        return false;
    };
    if draft.row_menu.take().is_some() || std::mem::take(&mut draft.confirm_open) {
        cx.notify();
        return true;
    }
    if has_query || filter_focused {
        this.branch_status_filter_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        window.focus(&this.focus, cx);
        cx.notify();
        return true;
    }
    false
}

fn step_row_selection(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    forward: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let Some(measured) = rows::measured(this, repo_id) else {
        return false;
    };
    let query = this.branch_status_filter_input.read(cx).text().to_owned();
    let Some(draft) = this.branch_status.as_mut() else {
        return false;
    };
    let visible = model::visible_names(&measured.statuses, draft.filter, &query, &draft.collapsed);
    let Some(next) = model::step_selection(&visible, draft.selected.as_deref(), forward) else {
        return false;
    };
    draft.selected = Some(next);
    draft.reveal_selection = true;
    commits::sync(this, repo_id);
    cx.notify();
    true
}

fn toggle_selected_check(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let Some(measured) = rows::measured(this, repo_id) else {
        return false;
    };
    let Some(repo) = model::repo_by_id(&this.state, repo_id) else {
        return false;
    };
    let query = this.branch_status_filter_input.read(cx).text().to_owned();
    let Some(draft) = this.branch_status.as_mut() else {
        return false;
    };
    let visible = model::visible_names(&measured.statuses, draft.filter, &query, &draft.collapsed);
    let Some(selected) = draft.selected.as_ref() else {
        return false;
    };
    if !visible.contains(&selected.as_str()) {
        return false;
    }
    let Some(status) = measured.statuses.iter().find(|item| &item.name == selected) else {
        return false;
    };
    if !model::can_check(
        &this.state,
        repo,
        &measured.base.refname,
        status,
        draft.allow_unmerged,
    ) {
        return false;
    }
    if !draft.checked.remove(&status.name) {
        draft.checked.insert(status.name.clone());
    }
    draft.confirm_open = false;
    cx.notify();
    true
}

fn repo_is_unloaded(state: &gitcomet_state::model::AppState, repo_id: RepoId) -> bool {
    model::repo_by_id(state, repo_id).is_none_or(|repo| repo.branches.ready().is_none())
}

/// Saves the pick for every worktree of the repository and re-measures.
pub(in crate::view) fn choose_base(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    refname: String,
) {
    if let Some(draft) = this.branch_status.as_mut() {
        draft.checked.clear();
        draft.confirm_open = false;
        draft.base_picker_anchor = None;
    }
    this.store.dispatch(Msg::UpdateRepositoryPreference {
        repo_id,
        update: RepositoryPreferenceUpdate::BranchStatusBase(Some(refname)),
    });
}

/// Turning the switch off drops the checks it alone allowed.
pub(in crate::view) fn set_allow_unmerged(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    allow: bool,
) {
    let contained: BTreeSet<String> = rows::measured(this, repo_id)
        .map(|measured| {
            measured
                .statuses
                .iter()
                .filter(|status| status.state().is_contained())
                .map(|status| status.name.clone())
                .collect()
        })
        .unwrap_or_default();
    if let Some(draft) = this.branch_status.as_mut() {
        draft.set_allow_unmerged(allow, &contained);
    }
}

/// Sends the checked branches with the tips they were measured at; the
/// backend refuses any that changed since. Without `remove_worktrees`, a
/// branch held by a worktree is left out: Git cannot delete it.
pub(in crate::view) fn delete_checked(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    remove_worktrees: bool,
) {
    let Some(mut batch) = rows::current_batch(this, repo_id) else {
        return;
    };
    if !remove_worktrees {
        batch.branches.retain(|branch| branch.worktree.is_none());
    }
    if let Some(draft) = this.branch_status.as_mut() {
        draft.checked.clear();
        draft.confirm_open = false;
    }
    if batch.branches.is_empty() {
        return;
    }
    this.store.dispatch(Msg::DeleteBranchesContainedIn {
        repo_id,
        base_ref: batch.base_ref,
        branches: batch.branches,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_measurement_invalidates_the_open_confirmation() {
        let mut draft = BranchStatusDraft::default();
        draft.reconcile_selection(Some(1));
        draft.checked.insert("topic".into());
        draft.confirm_open = true;
        draft.reconcile_selection(Some(1));
        assert!(draft.confirm_open);
        draft.reconcile_selection(Some(2));
        assert!(draft.checked.is_empty());
        assert!(!draft.confirm_open);
    }

    #[test]
    fn turning_the_unmerged_switch_off_keeps_only_contained_checks() {
        let mut draft = BranchStatusDraft::default();
        let contained: BTreeSet<String> = ["old".to_owned()].into();
        draft.set_allow_unmerged(true, &contained);
        draft.checked = ["old".to_owned(), "diverged".to_owned()].into();
        draft.confirm_open = true;

        draft.set_allow_unmerged(false, &contained);

        assert!(!draft.allow_unmerged);
        assert!(!draft.confirm_open);
        assert_eq!(draft.checked, contained);
    }
}
