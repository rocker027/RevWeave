//! Measures local branches against a base commit for the branch status view.

use super::GixRepo;
use crate::util::validate_hex_commit_id;
use gitcomet_core::branch_status::BranchBaseStatus;
use gitcomet_core::domain::CommitId;
use gitcomet_core::services::{CancellationToken, Result};

impl GixRepo {
    pub(super) fn branch_base_statuses_impl(
        &self,
        base: &CommitId,
        branches: &[(String, CommitId)],
        cancellation: &CancellationToken,
    ) -> Result<Vec<BranchBaseStatus>> {
        validate_hex_commit_id(base)?;
        // Resolved once: the squash check compares every merge against it.
        let mut base_tree = None;
        let mut statuses = Vec::with_capacity(branches.len());
        for (name, tip) in branches {
            cancellation.check_cancelled()?;
            validate_hex_commit_id(tip)?;
            let (behind, ahead) = self.rev_list_left_right_count(base, tip, cancellation)?;
            // Only a diverged branch can be squash-landed: an ancestor of the
            // base is already contained, and a branch with nothing behind
            // still adds its own changes. Unrelated histories (an orphan
            // branch) cannot be merged at all, so they are never squash-landed.
            let likely_squashed =
                ahead > 0 && behind > 0 && self.merge_base_impl(base, tip)?.is_some() && {
                    if base_tree.is_none() {
                        base_tree = self.commit_tree_id(base, cancellation)?;
                    }
                    self.merge_leaves_tree_unchanged(base, tip, base_tree.as_ref(), cancellation)?
                };
            statuses.push(BranchBaseStatus {
                name: name.clone(),
                tip: tip.clone(),
                ahead,
                behind,
                likely_squashed,
            });
        }
        Ok(statuses)
    }

    /// A conflicting merge, or one that changes the base tree, is not squash-landed.
    fn merge_leaves_tree_unchanged(
        &self,
        base: &CommitId,
        tip: &CommitId,
        base_tree: Option<&gitcomet_core::worktree_finish::TreeId>,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        let (merged_tree, conflicts) = self.merge_tree_result(base.as_ref(), tip, cancellation)?;
        Ok(conflicts.is_none() && base_tree == Some(&merged_tree))
    }
}
