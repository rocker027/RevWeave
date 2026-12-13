//! Revalidate the worktrees and refs behind an advisory Finish view before
//! and after background Git reads. This is separate from the mutation guard.

use gitcomet_core::domain::CommitId;
use gitcomet_core::services::{CancellationToken, GitRepository};
use gitcomet_core::worktree_identity::is_registered_worktree;
use gitcomet_state::model::{FinishSource, TargetHost};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Tip {
    worktree: PathBuf,
    pub(super) branch: String,
    pub(super) commit: CommitId,
}

impl Tip {
    pub(super) fn capture(source: &FinishSource) -> Option<Self> {
        Some(Self {
            branch: source.branch.clone(),
            commit: source.locked_head.clone()?,
            worktree: source.path.clone(),
        })
    }
}

pub(super) fn verify(
    repo: &dyn GitRepository,
    target: &(String, CommitId),
    host: Option<&TargetHost>,
    tips: &[Tip],
    cancel: &CancellationToken,
) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    let Some(common) = repo.common_dir() else {
        return false;
    };
    let Ok(trees) = repo.list_worktrees(cancel) else {
        return false;
    };
    let attached = |path: &Path, branch: &str, commit: &CommitId| {
        !cancel.is_cancelled()
            && trees.iter().any(|tree| {
                tree.path == path
                    && !tree.bare
                    && !tree.detached
                    && tree.branch.as_deref() == Some(branch)
                    && tree.head.as_ref() == Some(commit)
                    && is_registered_worktree(&common, tree)
            })
    };
    let target_matches = match host {
        Some(TargetHost::OpenTab { path, .. } | TargetHost::LinkedWorktree { path }) => {
            attached(path, &target.0, &target.1)
        }
        Some(TargetHost::Temporary { created: false, .. }) => !trees
            .iter()
            .any(|tree| tree.branch.as_ref() == Some(&target.0)),
        Some(_) => false,
        None => true,
    };
    target_matches
        && tips
            .iter()
            .all(|tip| attached(&tip.worktree, &tip.branch, &tip.commit))
        && !cancel.is_cancelled()
        && repo
            .resolve_ref_commit(&format!("refs/heads/{}", target.0))
            .is_ok_and(|id| id.as_ref() == Some(&target.1))
}
