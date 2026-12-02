//! What the branch status view shows, derived from repository state alone so
//! every rule can be tested without a window.

use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};
use gitcomet_core::domain::CommitId;
use gitcomet_state::model::{AppState, RepoId, RepoState};
use std::hash::{Hash, Hasher};

/// Tried in order when the repository has no saved base.
const DEFAULT_BASES: [&str; 5] = [
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
    "refs/heads/dev",
];

/// Trunk names that are never offered for bulk deletion, even when contained.
const PROTECTED_BRANCHES: [&str; 3] = ["main", "master", "dev"];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct BaseOption {
    pub refname: String,
    pub label: String,
    pub tip: CommitId,
}

/// Local branches first, then remote-tracking ones; symbolic `HEAD` entries
/// are left out because they only alias another listed branch.
pub(in crate::view) fn base_options(repo: &RepoState) -> Vec<BaseOption> {
    let local = repo
        .branches
        .ready()
        .into_iter()
        .flat_map(|rows| rows.iter());
    let remote = repo
        .remote_branches
        .ready()
        .into_iter()
        .flat_map(|rows| rows.iter())
        .filter(|branch| branch.name != "HEAD");
    local
        .map(|branch| BaseOption {
            refname: format!("refs/heads/{}", branch.name),
            label: branch.name.clone(),
            tip: branch.target.clone(),
        })
        .chain(remote.map(|branch| BaseOption {
            refname: format!("refs/remotes/{}/{}", branch.remote, branch.name),
            label: format!("{}/{}", branch.remote, branch.name),
            tip: branch.target.clone(),
        }))
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) enum BaseChoice {
    Ready(BaseOption),
    /// The saved base no longer exists; never silently replaced.
    Missing(String),
    /// Nothing saved and no default branch exists.
    Unset,
}

pub(in crate::view) fn choose_base(options: &[BaseOption], saved: Option<&str>) -> BaseChoice {
    let find = |refname: &str| options.iter().find(|option| option.refname == refname);
    if let Some(saved) = saved {
        return find(saved).map_or_else(
            || BaseChoice::Missing(saved.to_owned()),
            |option| BaseChoice::Ready(option.clone()),
        );
    }
    DEFAULT_BASES
        .iter()
        .find_map(|refname| find(refname))
        .map_or(BaseChoice::Unset, |option| {
            BaseChoice::Ready(option.clone())
        })
}

/// Local branch tips in name order: the measurement request and the
/// freshness check both use this list.
pub(in crate::view) fn local_tips(repo: &RepoState) -> Vec<(String, CommitId)> {
    let mut tips: Vec<(String, CommitId)> = repo
        .branches
        .ready()
        .into_iter()
        .flat_map(|rows| rows.iter())
        .map(|branch| (branch.name.clone(), branch.target.clone()))
        .collect();
    tips.sort_by(|left, right| left.0.cmp(&right.0));
    tips
}

pub(in crate::view) fn request_key(base: &BaseOption, tips: &[(String, CommitId)]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    base.refname.hash(&mut hasher);
    base.tip.hash(&mut hasher);
    tips.hash(&mut hasher);
    hasher.finish()
}

/// The statuses still describe the current base tip and every current
/// branch tip. Anything else is stale and must not drive a deletion.
pub(in crate::view) fn measurement_is_current(
    repo: &RepoState,
    base: &BaseOption,
    tips: &[(String, CommitId)],
) -> Option<std::sync::Arc<Vec<BranchBaseStatus>>> {
    let slot = repo.branch_status.as_ref()?;
    let statuses = slot.result.ready()?;
    let measured_tips = statuses
        .iter()
        .map(|status| (status.name.as_str(), &status.tip));
    let current = slot.base_ref == base.refname
        && slot.base_tip == base.tip
        && measured_tips.eq(tips.iter().map(|(name, tip)| (name.as_str(), tip)));
    current.then(|| std::sync::Arc::clone(statuses))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::view) enum RowLock {
    Base,
    Head,
    Worktree,
    Protected,
    Finishing,
}

/// Why a branch cannot be checked for deletion, regardless of its state.
pub(in crate::view) fn row_lock(
    state: &AppState,
    repo: &RepoState,
    base_refname: &str,
    name: &str,
) -> Option<RowLock> {
    if base_refname.strip_prefix("refs/heads/") == Some(name) {
        Some(RowLock::Base)
    } else if repo.head_branch.ready().is_none_or(|head| head == name) {
        Some(RowLock::Head)
    } else if holding_worktree(repo, name).is_some() {
        Some(RowLock::Worktree)
    } else if PROTECTED_BRANCHES.contains(&name) {
        Some(RowLock::Protected)
    } else if state.worktree_finish_protects_branch(repo.id, name) {
        Some(RowLock::Finishing)
    } else {
        None
    }
}

/// An unloaded worktree list counts as holding nothing; the backend
/// re-checks every worktree before deleting anyway.
pub(in crate::view) fn holding_worktree<'a>(
    repo: &'a RepoState,
    name: &str,
) -> Option<&'a std::path::Path> {
    repo.worktrees
        .ready()?
        .iter()
        .find(|tree| !tree.bare && tree.branch.as_deref() == Some(name))
        .map(|tree| tree.path.as_path())
}

pub(in crate::view) fn can_check(
    state: &AppState,
    repo: &RepoState,
    base_refname: &str,
    status: &BranchBaseStatus,
) -> bool {
    status.state().is_contained() && row_lock(state, repo, base_refname, &status.name).is_none()
}

/// Commits on the branch that its upstream does not have yet.
pub(in crate::view) fn unpushed(repo: &RepoState, name: &str) -> usize {
    repo.branches
        .ready()
        .and_then(|rows| rows.iter().find(|branch| branch.name == name))
        .and_then(|branch| branch.divergence.as_ref())
        .map_or(0, |divergence| divergence.ahead)
}

pub(in crate::view) fn count_by_state(
    statuses: &[BranchBaseStatus],
    state: BranchBaseState,
) -> usize {
    statuses
        .iter()
        .filter(|status| status.state() == state)
        .count()
}

/// The checked branches that are still deletable, with the tips measured.
pub(in crate::view) fn deletion_batch(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
    checked: &std::collections::BTreeSet<String>,
) -> Vec<(String, CommitId)> {
    statuses
        .iter()
        .filter(|status| checked.contains(&status.name))
        .filter(|status| can_check(app, repo, base_refname, status))
        .map(|status| (status.name.clone(), status.tip.clone()))
        .collect()
}

#[cfg(test)]
mod tests;

pub(in crate::view) fn repo_by_id(state: &AppState, repo_id: RepoId) -> Option<&RepoState> {
    state.repos.iter().find(|repo| repo.id == repo_id)
}
