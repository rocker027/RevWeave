//! Compute tracking status once per pair of tips on large, loose branch sets.
use super::{
    Branch, CancellationToken, FxHashMap, GixRepo, Result, UpstreamDivergence,
    parse_local_branches_for_each_ref,
};
use crate::util::run_git_capture_cancellable;
use gix::bstr::ByteSlice as _;
use rustc_hash::FxHashSet;

// For packed refs and small trees one Git query beats extra process starts.
// Never turn a repository with high fan-out into a command per branch.
const MANY_LOOSE_REFS: usize = 512;
const MAX_UPSTREAMS: usize = 16;
const MAX_WALKS: usize = 3;

// Predict when the short query would need an immediate full retry. This
// snapshot and the sample are only a cost hint. Git resolves current refspecs
// for every row and the bounds are checked again against its actual output.
fn may_share_tracking(repo: &gix::Repository, cancellation: &CancellationToken) -> Option<()> {
    const SAMPLE: usize = 16;
    let mut entries = std::fs::read_dir(repo.common_dir().join("refs/heads")).ok()?;
    let sample: Vec<_> = entries.by_ref().take(SAMPLE).collect();
    entries.nth(MANY_LOOSE_REFS - SAMPLE - 1)?.ok()?;

    let config = repo.config_snapshot();
    let mut merges = FxHashSet::default();
    for section in config.plumbing().sections_by_name("branch")? {
        if cancellation.is_cancelled() {
            return None;
        }
        if let (Some(remote), Some(merge)) = (section.value("remote"), section.value("merge")) {
            merges.insert((remote, merge));
            if merges.len() > MAX_UPSTREAMS {
                return None;
            }
        }
    }
    if merges.is_empty() {
        return None;
    }
    let refs = crate::refs::view(repo).ok()?;
    let mut upstream_tips = FxHashSet::default();
    for (remote, merge) in merges {
        let upstream = super::parse_upstream_identity(remote.to_str().ok()?, merge.to_str().ok()?)?;
        let names = super::tracking_refs_for_remote_branch(repo, &upstream).ok()?;
        let [name] = names.as_slice() else {
            return None;
        };
        let target = refs.find(name).ok()??;
        upstream_tips.insert(target.try_id()?.detach());
    }
    let mut changed = FxHashSet::default();
    for entry in sample {
        let name = entry.ok()?.file_name();
        let branch = refs.find(format!("refs/heads/{}", name.to_str()?)).ok()??;
        let tip = branch.try_id()?.detach();
        if !upstream_tips.contains(&tip) && changed.insert(tip) && changed.len() > MAX_WALKS {
            return None;
        }
    }
    Some(())
}

impl GixRepo {
    pub(super) fn tracked_branches(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<(gix::Repository, Vec<Branch>)> {
        cancellation.check_cancelled()?;
        if may_share_tracking(&self.repo(), cancellation).is_some()
            && let Ok(raw) = self.branch_query("", cancellation)
        {
            cancellation.check_cancelled()?;
            let repo = self.reopen_repo()?;
            if let Some(rows) = self.shared_branch_status(&repo, &raw, cancellation) {
                return Ok((repo, rows));
            }
        }
        let raw = self.branch_query("%(upstream:track)", cancellation)?;
        let rows = parse_local_branches_for_each_ref(&raw)?;
        Ok((self.reopen_repo()?, rows))
    }

    fn branch_query(&self, track: &str, cancellation: &CancellationToken) -> Result<String> {
        cancellation.check_cancelled()?;
        let mut cmd = self.git_workdir_cmd();
        // Strip exactly refs/heads/ to avoid ambiguous shorthand. Retain the
        // full tracking ref for exact lookup. Git localizes the track column.
        cmd.env("LC_ALL", "C")
            .arg("for-each-ref")
            .arg(format!("--format=%(refname:lstrip=2)\t%(objectname)\t%(upstream)\t{track}\t%(upstream:remotename)\t%(upstream:remoteref)"))
            .arg("refs/heads");
        run_git_capture_cancellable(cmd, "git for-each-ref local branch tracking", cancellation)
    }

    fn shared_branch_status(
        &self,
        repo: &gix::Repository,
        raw: &str,
        cancellation: &CancellationToken,
    ) -> Option<Vec<Branch>> {
        // The empty track column means zero only after checking every live
        // upstream. Missing, symbolic or ambiguous refs need Git's full query.
        if raw.contains(char::REPLACEMENT_CHARACTER) {
            return None;
        }
        let mut branches = parse_local_branches_for_each_ref(raw).ok()?;
        let refs = crate::refs::view(repo).ok()?;
        let mut targets = FxHashMap::default();
        let mut counts = FxHashMap::default();
        let mut pending = Vec::new();
        for (i, row) in raw.lines().filter(|r| !r.is_empty()).enumerate() {
            if cancellation.is_cancelled() {
                return None;
            }
            let branch = branches.get(i)?;
            if branch.upstream.is_none() {
                continue;
            }
            let name = row.split('\t').nth(2)?;
            let tip = if let Some(tip) = targets.get(name) {
                *tip
            } else {
                if targets.len() == MAX_UPSTREAMS {
                    return None;
                }
                let target = refs.find(name).ok()??;
                if target.name().as_bstr().as_bytes() != name.as_bytes() {
                    return None;
                }
                let tip = target.try_id()?.detach();
                if repo.find_header(tip).ok()?.kind() != gix::object::Kind::Commit {
                    return None;
                }
                targets.insert(name, tip);
                tip
            };
            let local = super::super::object_id_from_commit_id(&branch.target, repo.object_hash())?;
            if local != tip {
                counts.insert((local, tip), UpstreamDivergence::default());
                if counts.len() > MAX_WALKS {
                    return None;
                }
                pending.push((i, (local, tip)));
            }
        }
        // Only start history walks after checking the whole fan-out. Object
        // IDs keep every row in a group on the same pair even during a fetch.
        for ((local, remote), status) in &mut counts {
            cancellation.check_cancelled().ok()?;
            let mut cmd = self.git_workdir_cmd();
            cmd.args([
                "rev-list",
                "--left-right",
                "--count",
                &format!("{local}...{remote}"),
                "--",
            ]);
            let result =
                run_git_capture_cancellable(cmd, "git rev-list --left-right --count", cancellation)
                    .ok()?;
            let (ahead, behind) = result.trim().split_once('\t')?;
            *status = UpstreamDivergence {
                ahead: ahead.parse().ok()?,
                behind: behind.parse().ok()?,
            };
        }
        for (i, key) in pending {
            branches[i].divergence = Some(counts[&key]);
        }
        Some(branches)
    }
}

#[cfg(test)]
mod tests;
