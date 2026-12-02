//! What the branch status view shows, derived from repository state alone so
//! every rule can be tested without a window.

use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus, MeasuredBranchDeletion};
use gitcomet_core::domain::{CommitId, UpstreamDivergence};
use gitcomet_state::model::{AppState, RepoId, RepoState};
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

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
/// A branch held by a worktree this view can remove stays checkable; the
/// confirmation asks whether to remove that worktree too.
pub(in crate::view) fn row_lock(
    state: &AppState,
    repo: &RepoState,
    base_refname: &str,
    status: &BranchBaseStatus,
) -> Option<RowLock> {
    let name = status.name.as_str();
    if base_refname.strip_prefix("refs/heads/") == Some(name) {
        Some(RowLock::Base)
    } else if repo.head_branch.ready().is_none_or(|head| head == name) {
        Some(RowLock::Head)
    } else if holding_worktree(repo, name).is_some()
        && removable_worktree(state, repo, status).is_none()
    {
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

/// The one linked worktree holding the branch, when it may be removed with
/// it: Git lists the primary worktree first, and this checkout, a detached
/// or moved worktree, or one open in a tab is never removed from here.
pub(in crate::view) fn removable_worktree<'a>(
    state: &AppState,
    repo: &'a RepoState,
    status: &BranchBaseStatus,
) -> Option<&'a std::path::Path> {
    let worktrees = repo.worktrees.ready()?;
    let mut holding = worktrees
        .iter()
        .enumerate()
        .filter(|(_, tree)| !tree.bare && tree.branch.as_deref() == Some(status.name.as_str()));
    let (index, tree) = holding.next()?;
    let open_in_tab = state
        .repos
        .iter()
        .any(|open| open.spec.workdir == tree.path);
    (holding.next().is_none()
        && index != 0
        && !tree.detached
        && !open_in_tab
        && tree.head.as_ref() == Some(&status.tip))
    .then_some(tree.path.as_path())
}

/// Contained branches are always offered; the others only while the user
/// has turned on deleting unmerged branches.
pub(in crate::view) fn can_check(
    state: &AppState,
    repo: &RepoState,
    base_refname: &str,
    status: &BranchBaseStatus,
    allow_unmerged: bool,
) -> bool {
    (allow_unmerged || status.state().is_contained())
        && row_lock(state, repo, base_refname, status).is_none()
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
/// Only a branch not contained in the base skips the containment re-check.
pub(in crate::view) fn deletion_batch(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
    checked: &std::collections::BTreeSet<String>,
    allow_unmerged: bool,
) -> Vec<MeasuredBranchDeletion> {
    statuses
        .iter()
        .filter(|status| checked.contains(&status.name))
        .filter(|status| can_check(app, repo, base_refname, status, allow_unmerged))
        .map(|status| MeasuredBranchDeletion {
            name: status.name.clone(),
            tip: status.tip.clone(),
            allow_unmerged: !status.state().is_contained(),
            worktree: removable_worktree(app, repo, status).map(std::path::Path::to_path_buf),
        })
        .collect()
}

/// Every contained branch that may be checked for deletion.
pub(in crate::view) fn deletable_names(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
) -> Vec<String> {
    statuses
        .iter()
        .filter(|status| can_check(app, repo, base_refname, status, false))
        .map(|status| status.name.clone())
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::view) enum GroupCheckState {
    Unchecked,
    Partial,
    Checked,
}

pub(in crate::view) fn group_check_state(
    checkable: &[String],
    checked: &BTreeSet<String>,
) -> GroupCheckState {
    if checkable.is_empty() {
        return GroupCheckState::Unchecked;
    }
    let count = checkable
        .iter()
        .filter(|name| checked.contains(*name))
        .count();
    if count == 0 {
        GroupCheckState::Unchecked
    } else if count == checkable.len() {
        GroupCheckState::Checked
    } else {
        GroupCheckState::Partial
    }
}

pub(in crate::view) fn matches_query(name: &str, query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    name.to_lowercase().contains(&trimmed.to_lowercase())
}

pub(in crate::view) fn visible_names<'a>(
    statuses: &'a [BranchBaseStatus],
    filter: Option<BranchBaseState>,
    query: &str,
    collapsed: &BTreeSet<BranchBaseState>,
) -> Vec<&'a str> {
    let mut visible = Vec::new();
    for state in BranchBaseState::ALL {
        if filter.is_some_and(|active| active != state) || collapsed.contains(&state) {
            continue;
        }
        for status in statuses {
            if status.state() == state && matches_query(&status.name, query) {
                visible.push(status.name.as_str());
            }
        }
    }
    visible
}

pub(in crate::view) fn step_selection(
    visible: &[&str],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if visible.is_empty() {
        return None;
    }
    let next_index = match current.and_then(|name| visible.iter().position(|item| *item == name)) {
        Some(index) if forward => (index + 1).min(visible.len() - 1),
        Some(index) => index.saturating_sub(1),
        None if forward => 0,
        None => visible.len() - 1,
    };
    Some(visible[next_index].to_owned())
}

pub(in crate::view) fn upstream_info(
    repo: &RepoState,
    name: &str,
) -> Option<(String, Option<UpstreamDivergence>)> {
    let branch = repo
        .branches
        .ready()?
        .iter()
        .find(|branch| branch.name == name)?;
    let upstream = branch.upstream.as_ref()?;
    Some((
        format!("{}/{}", upstream.remote, upstream.branch),
        branch.divergence,
    ))
}

pub(in crate::view) fn finishable_worktree(
    state: &AppState,
    repo: &RepoState,
    base_refname: &str,
    status: &BranchBaseStatus,
) -> Option<PathBuf> {
    if !matches!(
        status.state(),
        BranchBaseState::Ahead | BranchBaseState::Diverged
    ) {
        return None;
    }
    if matches!(
        row_lock(state, repo, base_refname, status),
        Some(RowLock::Base | RowLock::Finishing)
    ) {
        return None;
    }
    holding_worktree(repo, &status.name).map(std::path::Path::to_path_buf)
}

#[cfg(test)]
mod tests;

pub(in crate::view) fn repo_by_id(state: &AppState, repo_id: RepoId) -> Option<&RepoState> {
    state.repos.iter().find(|repo| repo.id == repo_id)
}
