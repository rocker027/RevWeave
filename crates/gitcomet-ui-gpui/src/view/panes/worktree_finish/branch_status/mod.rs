//! Branch status: every local branch measured against a chosen base, with
//! bulk deletion of the ones the base already contains.

use super::WorktreeFinishView;
use gitcomet_core::branch_status::BranchBaseState;
use gitcomet_core::services::CancellationToken;
use gitcomet_state::model::{Loadable, RepoId, RepositoryPreferenceUpdate};
use gitcomet_state::msg::Msg;
use std::collections::BTreeSet;

pub(in crate::view) mod model;
mod panel;
mod rows;

pub(in crate::view) use panel::panel;

/// View-local choices; the measurement itself lives in the store.
#[derive(Clone, Debug, Default)]
pub(in crate::view) struct BranchStatusDraft {
    /// Measurement identity for the current selection and confirmation.
    selection_key: Option<u64>,
    pub filter: Option<BranchBaseState>,
    pub checked: BTreeSet<String>,
    pub selected: Option<String>,
    pub base_picker_anchor: Option<gpui::Point<gpui::Pixels>>,
    pub confirm_open: bool,
    /// The request last sent, so an unchanged repository is not re-measured.
    pub requested_key: Option<u64>,
}

impl BranchStatusDraft {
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
pub(in crate::view) fn sync(this: &mut WorktreeFinishView, repo_id: RepoId) {
    let Some(repo) = model::repo_by_id(&this.state, repo_id) else {
        return;
    };
    // Only a list never requested is loaded here. A failed load stays failed
    // until Refresh: retrying on every model change would loop on the error.
    let reload_branches = matches!(repo.branches, Loadable::NotLoaded);
    let reload_worktrees = matches!(repo.worktrees, Loadable::NotLoaded);
    let reload_remote = matches!(repo.remote_branches, Loadable::NotLoaded);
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
    let Some((key, base, tips)) = request else {
        return;
    };
    let Some(draft) = this.branch_status.as_mut() else {
        return;
    };
    if repo_is_unloaded(&this.state, repo_id) || draft.requested_key == Some(key) {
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

/// Sends the checked branches with the tips they were measured at; the
/// backend refuses any that changed since.
pub(in crate::view) fn delete_checked(this: &mut WorktreeFinishView, repo_id: RepoId) {
    let Some(batch) = rows::current_batch(this, repo_id) else {
        return;
    };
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
}
