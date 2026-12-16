//! Measures local branches against a base commit for the branch status view.

use super::GixRepo;
use crate::util::{
    run_git_capture_bytes_cancellable, unix_seconds_to_system_time_or_epoch, validate_hex_commit_id,
};
use gitcomet_core::branch_status::{BranchBaseStatus, BranchUniqueCommits, LocalBranchActivity};
use gitcomet_core::domain::{Commit, CommitId, CommitParentIds};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::services::{CancellationToken, Result};
use std::sync::Arc;

/// Fields of one `git log -z` record. With `-z`, fields and records are both
/// NUL-terminated, and NUL is the one byte a summary or name cannot hold.
const UNIQUE_COMMIT_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ct%x00%s";
const UNIQUE_COMMIT_FIELDS: usize = 5;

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
        // A metadata failure must not invent an upstream state or break
        // containment checks. Cancellation still stops the whole measurement.
        let activity = self.local_branch_activity(cancellation).unwrap_or_default();
        cancellation.check_cancelled()?;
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
                local_activity: activity
                    .get(name)
                    .filter(|(observed, _)| observed == tip)
                    .map(|(_, record)| record.clone()),
            });
        }
        Ok(statuses)
    }

    /// Read local tips and the exact upstream refnames Git maps them to in one
    /// pass. A missing ref on this machine does not establish remote deletion.
    fn local_branch_activity(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<std::collections::HashMap<String, (CommitId, LocalBranchActivity)>> {
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(committerdate:unix)%00%(upstream)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ]);
        let bytes = run_git_capture_bytes_cancellable(
            cmd,
            "git for-each-ref (branch activity)",
            cancellation,
        )?;
        let mut remote_refs = std::collections::HashSet::new();
        let mut local = Vec::new();
        for row in bytes.split(|b| *b == b'\n').filter(|r| !r.is_empty()) {
            cancellation.check_cancelled()?;
            let mut fields = row.split(|b| *b == 0);
            let Some(name) = fields.next() else {
                continue;
            };
            if name.starts_with(b"refs/remotes/") {
                remote_refs.insert(name);
                continue;
            }
            let Some(name) = name.strip_prefix(b"refs/heads/") else {
                continue;
            };
            let (Some(oid), Some(ts), Some(upstream), Some(b"")) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (Ok(name), Ok(oid), Some(committed_at)) = (
                std::str::from_utf8(name),
                std::str::from_utf8(oid),
                std::str::from_utf8(ts)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok()),
            ) else {
                continue;
            };
            local.push((name, oid, committed_at, upstream));
        }
        Ok(local
            .into_iter()
            .map(|(name, oid, committed_at, upstream)| {
                let missing_tracking_ref = upstream
                    .strip_prefix(b"refs/remotes/")
                    .filter(|s| !s.is_empty() && !remote_refs.contains(upstream))
                    .and_then(|s| std::str::from_utf8(s).ok())
                    .map(str::to_owned);
                (
                    name.to_owned(),
                    (
                        CommitId(oid.into()),
                        LocalBranchActivity {
                            committed_at,
                            missing_tracking_ref,
                        },
                    ),
                )
            })
            .collect())
    }

    pub(super) fn branch_unique_commits_impl(
        &self,
        base: &CommitId,
        tip: &CommitId,
        limit: usize,
        cancellation: &CancellationToken,
    ) -> Result<BranchUniqueCommits> {
        validate_hex_commit_id(base)?;
        validate_hex_commit_id(tip)?;
        let merge_base = self.merge_base_impl(base, tip)?;
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "log",
            "-z",
            "--encoding=UTF-8",
            "--no-show-signature",
            "--no-color",
            UNIQUE_COMMIT_FORMAT,
        ])
        .arg(format!("--max-count={limit}"))
        .arg(format!("{}..{}", base.as_ref(), tip.as_ref()))
        .arg("--");
        let bytes = run_git_capture_bytes_cancellable(cmd, "git log base..branch", cancellation)?;
        Ok(BranchUniqueCommits {
            merge_base,
            commits: parse_unique_commits(&bytes)?,
        })
    }

    /// A conflicting merge, or one that changes the base tree, is not squash-landed.
    fn merge_leaves_tree_unchanged(
        &self,
        base: &CommitId,
        tip: &CommitId,
        base_tree: Option<&gitcomet_core::worktree_finish::TreeId>,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        match self.merge_tree_result(base, tip, cancellation) {
            Ok((tree, conflicts)) => Ok(conflicts.is_none() && base_tree == Some(&tree)),
            // A custom merge driver disables the optional squash hint. Keep
            // the independent ancestry and tracking measurements available.
            Err(error) if matches!(error.kind(), ErrorKind::Unsupported(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn parse_unique_commits(bytes: &[u8]) -> Result<Vec<Commit>> {
    let body = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<&[u8]> = body.split(|byte| *byte == 0).collect();
    let (records, remainder) = fields.as_chunks::<UNIQUE_COMMIT_FIELDS>();
    if !remainder.is_empty() {
        return Err(Error::new(ErrorKind::Backend(
            "git log returned an incomplete commit record".into(),
        )));
    }
    Ok(records.iter().map(parse_unique_commit).collect())
}

fn parse_unique_commit(fields: &[&[u8]; UNIQUE_COMMIT_FIELDS]) -> Commit {
    let text = |ix: usize| String::from_utf8_lossy(fields[ix]);
    let parent_ids: CommitParentIds = text(1)
        .split_whitespace()
        .map(|parent| CommitId(parent.into()))
        .collect();
    Commit {
        id: CommitId(text(0).trim_start_matches('\n').into()),
        parent_ids,
        author: Arc::from(text(2).as_ref()),
        // `%ct` is always an integer; the view does not show time anyway.
        time: unix_seconds_to_system_time_or_epoch(text(3).parse().unwrap_or(0)),
        summary: Arc::from(text(4).as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_split_into_commits_newest_first() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let output =
            format!("{a}\0{b} {c}\0Ann\0100\0Merge topic\0{b}\0\0Bo\090\0fix: keep \x1e intact\0");

        let commits = parse_unique_commits(output.as_bytes()).unwrap();

        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].id.as_ref(), a);
        assert_eq!(commits[0].parent_ids.len(), 2);
        assert_eq!(commits[0].author.as_ref(), "Ann");
        assert_eq!(commits[0].summary.as_ref(), "Merge topic");
        assert_eq!(commits[1].id.as_ref(), b);
        assert!(commits[1].parent_ids.is_empty());
        assert_eq!(commits[1].summary.as_ref(), "fix: keep \x1e intact");
    }

    #[test]
    fn no_output_means_no_commits() {
        assert!(parse_unique_commits(b"").unwrap().is_empty());
    }

    #[test]
    fn a_truncated_record_is_an_error() {
        assert!(parse_unique_commits(b"abc\0def\0").is_err());
    }
}
