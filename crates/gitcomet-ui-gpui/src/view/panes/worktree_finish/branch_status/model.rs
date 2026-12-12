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

/// A remote-tracking branch that no local branch stands for. Its row is
/// named by `label` (`origin/topic`), which never equals a local name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct RemoteOnlyBranch {
    pub label: String,
    pub remote: String,
    pub branch: String,
    pub tip: CommitId,
}

impl RemoteOnlyBranch {
    pub fn refname(&self) -> String {
        format!("refs/remotes/{}", self.label)
    }
}

/// Remote-tracking branches shown as rows of their own. One is left out when
/// a local branch tracks it or has its branch name (the local row already
/// stands for it), when it is the symbolic `HEAD`, or when its label is also
/// a local branch name or another remote branch's label (possible with a
/// remote name containing `/`), so a row name always means exactly one ref.
pub(in crate::view) fn remote_only_branches(repo: &RepoState) -> Vec<RemoteOnlyBranch> {
    let locals = local_rows(repo);
    let local_names: BTreeSet<&str> = locals.iter().map(|branch| branch.name.as_str()).collect();
    let tracked: BTreeSet<(&str, &str)> = locals
        .iter()
        .filter_map(|branch| branch.upstream.as_ref())
        .map(|upstream| (upstream.remote.as_str(), upstream.branch.as_str()))
        .collect();
    let mut label_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for branch in remote_rows(repo)
        .iter()
        .filter(|branch| branch.name != "HEAD")
    {
        *label_counts
            .entry(format!("{}/{}", branch.remote, branch.name))
            .or_default() += 1;
    }
    remote_rows(repo)
        .iter()
        .filter(|branch| branch.name != "HEAD")
        .filter(|branch| !local_names.contains(branch.name.as_str()))
        .filter(|branch| !tracked.contains(&(branch.remote.as_str(), branch.name.as_str())))
        .map(remote_only_branch)
        .filter(|branch| !local_names.contains(branch.label.as_str()))
        .filter(|branch| label_counts.get(&branch.label) == Some(&1))
        .collect()
}

/// Remote-tracking branches whose `remote/branch` label is `name`.
fn label_matches<'a>(
    repo: &'a RepoState,
    name: &'a str,
) -> impl Iterator<Item = &'a gitcomet_core::domain::RemoteBranch> + 'a {
    remote_rows(repo).iter().filter(move |branch| {
        branch.name != "HEAD"
            && name
                .strip_prefix(branch.remote.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                == Some(branch.name.as_str())
    })
}

/// The remote-only branch a row stands for; `None` for a local branch row.
/// Every rule that treats remote rows differently asks this one function.
/// Called per row while rendering, so it checks only the one candidate
/// instead of building the whole list.
pub(in crate::view) fn remote_only(repo: &RepoState, name: &str) -> Option<RemoteOnlyBranch> {
    let locals = local_rows(repo);
    if locals.iter().any(|branch| branch.name == name) {
        return None;
    }
    let mut matches = label_matches(repo, name);
    let candidate = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let stood_for = locals.iter().any(|local| {
        local.name == candidate.name
            || local.upstream.as_ref().is_some_and(|upstream| {
                upstream.remote == candidate.remote && upstream.branch == candidate.name
            })
    });
    (!stood_for).then(|| remote_only_branch(candidate))
}

fn local_rows(repo: &RepoState) -> &[gitcomet_core::domain::Branch] {
    repo.branches
        .ready()
        .map(|rows| rows.as_slice())
        .unwrap_or_default()
}

fn remote_rows(repo: &RepoState) -> &[gitcomet_core::domain::RemoteBranch] {
    repo.remote_branches
        .ready()
        .map(|rows| rows.as_slice())
        .unwrap_or_default()
}

fn remote_only_branch(branch: &gitcomet_core::domain::RemoteBranch) -> RemoteOnlyBranch {
    RemoteOnlyBranch {
        label: format!("{}/{}", branch.remote, branch.name),
        remote: branch.remote.clone(),
        branch: branch.name.clone(),
        tip: branch.target.clone(),
    }
}

/// Every row's tip in name order, local branches and remote-only ones alike:
/// the measurement request and the freshness check both use this list.
pub(in crate::view) fn measured_tips(repo: &RepoState) -> Vec<(String, CommitId)> {
    let local = repo
        .branches
        .ready()
        .into_iter()
        .flat_map(|rows| rows.iter())
        .map(|branch| (branch.name.clone(), branch.target.clone()));
    let remote = remote_only_branches(repo)
        .into_iter()
        .map(|branch| (branch.label, branch.tip));
    let mut tips: Vec<(String, CommitId)> = local.chain(remote).collect();
    tips.sort_by(|left, right| left.0.cmp(&right.0));
    tips
}

/// Also covers which rows are remote: a local branch named like a remote
/// label (`origin/topic`) can be replaced by that remote row at the same tip,
/// and a check made on the local row must not carry over to a remote delete.
pub(in crate::view) fn request_key(
    repo: &RepoState,
    base: &BaseOption,
    tips: &[(String, CommitId)],
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    base.refname.hash(&mut hasher);
    base.tip.hash(&mut hasher);
    tips.hash(&mut hasher);
    for branch in remote_only_branches(repo) {
        branch.label.hash(&mut hasher);
    }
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
    if let Some(remote) = remote_only(repo, name) {
        return remote_row_lock(base_refname, &remote);
    }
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

/// Only the base and protected trunks lock a remote row: it has no HEAD,
/// worktree or finish of its own.
fn remote_row_lock(base_refname: &str, remote: &RemoteOnlyBranch) -> Option<RowLock> {
    if base_refname == remote.refname() {
        Some(RowLock::Base)
    } else if PROTECTED_BRANCHES.contains(&remote.branch.as_str()) {
        Some(RowLock::Protected)
    } else {
        None
    }
}

/// Where a row's branch lives, shown as the icon before its name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) enum RowKind {
    Local,
    /// A local branch checked out in this or a linked worktree.
    Worktree(PathBuf),
    RemoteOnly,
}

pub(in crate::view) fn row_kind(repo: &RepoState, name: &str) -> RowKind {
    if remote_only(repo, name).is_some() {
        RowKind::RemoteOnly
    } else if let Some(path) = holding_worktree(repo, name) {
        RowKind::Worktree(path.to_path_buf())
    } else {
        RowKind::Local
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lifecycle {
    Contained,
    OldTip,
    MissingUpstream,
}

pub(super) fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub(super) fn old_tip(status: &BranchBaseStatus, now: i64) -> bool {
    status.local_activity.as_ref().is_some_and(|activity| {
        activity.committed_at > 0 && now.saturating_sub(activity.committed_at) >= 30 * 86400
    })
}

pub(super) fn missing_tracking_ref(status: &BranchBaseStatus) -> Option<&str> {
    status
        .local_activity
        .as_ref()?
        .missing_tracking_ref
        .as_deref()
}

/// Limit suggestions to local, unused, unprotected branches. In particular a
/// linked checkout that a user *could* remove is still in use. Nothing here
/// grants permission to delete or to treat squash similarity as containment.
pub(super) fn lifecycle_matches(
    state: &AppState,
    repo: &RepoState,
    base_ref: &str,
    status: &BranchBaseStatus,
    filter: Lifecycle,
    now: i64,
) -> bool {
    if repo.worktrees.ready().is_none()
        || !local_rows(repo)
            .iter()
            .any(|local| local.name == status.name && local.target == status.tip)
        || holding_worktree(repo, &status.name).is_some()
        || row_lock(state, repo, base_ref, status).is_some()
    {
        return false;
    }
    match filter {
        Lifecycle::Contained => status.state().is_contained(),
        Lifecycle::OldTip => old_tip(status, now),
        Lifecycle::MissingUpstream => missing_tracking_ref(status).is_some(),
    }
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

/// The checked statuses that are still deletable.
fn checked_deletable<'a>(
    app: &'a AppState,
    repo: &'a RepoState,
    base_refname: &'a str,
    statuses: &'a [BranchBaseStatus],
    checked: &'a BTreeSet<String>,
    allow_unmerged: bool,
) -> impl Iterator<Item = &'a BranchBaseStatus> + 'a {
    statuses
        .iter()
        .filter(|status| checked.contains(&status.name))
        .filter(move |status| can_check(app, repo, base_refname, status, allow_unmerged))
}

/// The checked local branches that are still deletable, with the tips
/// measured. Only a branch not contained in the base skips the containment
/// re-check.
pub(in crate::view) fn deletion_batch(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
    checked: &BTreeSet<String>,
    allow_unmerged: bool,
) -> Vec<MeasuredBranchDeletion> {
    checked_deletable(app, repo, base_refname, statuses, checked, allow_unmerged)
        .filter(|status| remote_only(repo, &status.name).is_none())
        .map(|status| MeasuredBranchDeletion {
            name: status.name.clone(),
            tip: status.tip.clone(),
            allow_unmerged: !status.state().is_contained(),
            worktree: removable_worktree(app, repo, status).map(std::path::Path::to_path_buf),
        })
        .collect()
}

/// A checked remote-only branch, deleted from its remote only while the
/// remote still has it at the measured tip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct RemoteBranchDeletion {
    pub branch: RemoteOnlyBranch,
    /// Has commits the base lacks; the user accepted losing them.
    pub unmerged: bool,
}

/// The checked remote-only branches that are still deletable. The measured
/// tip, not the current tracking ref, guards the delete.
pub(in crate::view) fn remote_deletion_batch(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
    checked: &BTreeSet<String>,
    allow_unmerged: bool,
) -> Vec<RemoteBranchDeletion> {
    checked_deletable(app, repo, base_refname, statuses, checked, allow_unmerged)
        .filter_map(|status| {
            let branch = remote_only(repo, &status.name)?;
            Some(RemoteBranchDeletion {
                branch: RemoteOnlyBranch {
                    tip: status.tip.clone(),
                    ..branch
                },
                unmerged: !status.state().is_contained(),
            })
        })
        .collect()
}

/// Every contained local branch that may be checked for deletion. Remote
/// rows are left out: deleting from a shared remote is always picked one by
/// one or by group, never swept up by the one-click cleanup.
pub(in crate::view) fn deletable_names(
    app: &AppState,
    repo: &RepoState,
    base_refname: &str,
    statuses: &[BranchBaseStatus],
) -> Vec<String> {
    statuses
        .iter()
        .filter(|status| can_check(app, repo, base_refname, status, false))
        .filter(|status| remote_only(repo, &status.name).is_none())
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

#[cfg(test)]
mod tests;

pub(in crate::view) fn repo_by_id(state: &AppState, repo_id: RepoId) -> Option<&RepoState> {
    state.repos.iter().find(|repo| repo.id == repo_id)
}
