//! How each local branch relates to a chosen base branch.

use crate::domain::CommitId;
use std::path::PathBuf;

/// A successful ref deletion can still leave its branch configuration behind.
#[derive(Debug, Eq, PartialEq)]
pub enum BranchDeletionOutcome {
    Deleted,
    ConfigurationCleanupFailed(String),
}

/// One branch a user confirmed for deletion from a measurement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MeasuredBranchDeletion {
    pub name: String,
    /// The tip that was measured; the branch is kept if it moved since.
    pub tip: CommitId,
    /// Skip the containment re-check: the user accepted losing the commits
    /// the base lacks. The tip, symbolic-ref and worktree checks still apply.
    pub allow_unmerged: bool,
    /// A linked worktree holding the branch, removed first without `--force`.
    pub worktree: Option<PathBuf>,
}

/// How many of a branch's own commits the branch status view lists.
pub const BRANCH_UNIQUE_COMMITS_LIMIT: usize = 50;

/// The commits a branch has that the base lacks, newest first, and where the
/// branch left the base.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchUniqueCommits {
    /// `None` for unrelated histories.
    pub merge_base: Option<CommitId>,
    /// At most the requested limit; the measured `ahead` count is the total.
    pub commits: Vec<crate::domain::Commit>,
}

/// Local ref data observed in the same measurement. A missing tracking ref
/// does not prove that the remote branch was deleted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalBranchActivity {
    pub committed_at: i64,
    pub missing_tracking_ref: Option<String>,
}

/// A local branch measured against the base commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchBaseStatus {
    pub name: String,
    /// The tip the counts were measured from; deletion requires it unchanged.
    pub tip: CommitId,
    /// Commits reachable from the branch but not from the base.
    pub ahead: usize,
    /// Commits reachable from the base but not from the branch.
    pub behind: usize,
    /// Merging the branch into the base would leave the base tree unchanged.
    /// Only measured for diverged branches; it is an inference, not ancestry.
    pub likely_squashed: bool,
    /// None for remote-only rows, stale tips or unavailable local data.
    pub local_activity: Option<LocalBranchActivity>,
}

/// The relation shown to the user, in display order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BranchBaseState {
    SameAsBase,
    Contained,
    LikelySquashed,
    Ahead,
    Diverged,
}

impl BranchBaseState {
    pub const ALL: [Self; 5] = [
        Self::SameAsBase,
        Self::Contained,
        Self::LikelySquashed,
        Self::Ahead,
        Self::Diverged,
    ];

    /// Every commit of the branch is already in the base, so deleting the
    /// branch ref loses nothing.
    pub fn is_contained(self) -> bool {
        matches!(self, Self::SameAsBase | Self::Contained)
    }
}

impl BranchBaseStatus {
    pub fn state(&self) -> BranchBaseState {
        match (self.ahead, self.behind) {
            (0, 0) => BranchBaseState::SameAsBase,
            (0, _) => BranchBaseState::Contained,
            (_, 0) => BranchBaseState::Ahead,
            _ if self.likely_squashed => BranchBaseState::LikelySquashed,
            _ => BranchBaseState::Diverged,
        }
    }
}

/// Full ref names a base may use: a local or a remote-tracking branch.
pub fn is_branch_base_ref(refname: &str) -> bool {
    ["refs/heads/", "refs/remotes/"].iter().any(|prefix| {
        refname
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(ahead: usize, behind: usize, likely_squashed: bool) -> BranchBaseStatus {
        BranchBaseStatus {
            name: "topic".into(),
            tip: CommitId("a".repeat(40).into()),
            ahead,
            behind,
            likely_squashed,
            local_activity: None,
        }
    }

    #[test]
    fn counts_classify_into_the_five_states() {
        assert_eq!(status(0, 0, false).state(), BranchBaseState::SameAsBase);
        assert_eq!(status(0, 7, false).state(), BranchBaseState::Contained);
        assert_eq!(status(3, 0, false).state(), BranchBaseState::Ahead);
        assert_eq!(status(3, 5, false).state(), BranchBaseState::Diverged);
        assert_eq!(status(3, 5, true).state(), BranchBaseState::LikelySquashed);
    }

    #[test]
    fn squash_inference_never_overrides_ancestry() {
        assert_eq!(status(0, 7, true).state(), BranchBaseState::Contained);
        assert_eq!(status(3, 0, true).state(), BranchBaseState::Ahead);
    }

    #[test]
    fn only_same_and_contained_branches_are_safe_to_delete() {
        let safe: Vec<_> = BranchBaseState::ALL
            .into_iter()
            .filter(|state| state.is_contained())
            .collect();
        assert_eq!(
            safe,
            [BranchBaseState::SameAsBase, BranchBaseState::Contained]
        );
    }

    #[test]
    fn base_refs_must_name_a_local_or_remote_branch() {
        assert!(is_branch_base_ref("refs/heads/master"));
        assert!(is_branch_base_ref("refs/remotes/origin/master"));
        assert!(!is_branch_base_ref("refs/heads/"));
        assert!(!is_branch_base_ref("refs/tags/v1"));
        assert!(!is_branch_base_ref("master"));
        assert!(!is_branch_base_ref("HEAD"));
    }
}
