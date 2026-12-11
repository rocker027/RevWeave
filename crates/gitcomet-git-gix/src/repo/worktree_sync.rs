//! Integrate a captured local revision into the one linked checkout owning this handle.
use super::GixRepo;
use super::bare::canonical_path;
use super::worktree_finish::refuse_hidden_index_paths;
use crate::util::{
    command_output, git_command_failed_error, git_workdir_cmd_for, path_buf_from_git_bytes,
    run_git_capture, run_git_capture_bytes, run_git_raw_output,
};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::services::{CancellationToken, Result};
use gitcomet_core::worktree_finish::FinishOperation;
use gitcomet_core::worktree_identity::registered_git_dir;
use gitcomet_core::worktree_sync::{
    WorktreeSyncBase as Base, WorktreeSyncOutcome as Outcome, WorktreeSyncPreview as Preview,
    WorktreeSyncStrategy as Strategy,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(super) struct SyncChanges {
    pub(super) tracked: bool,
    pub(super) dirty: bool,
    pub(super) operation: FinishOperation,
    pub(super) fingerprint: Option<String>,
}

fn refused(reason: &str) -> Error {
    Error::new(ErrorKind::Backend(reason.to_owned()))
}

fn primary_upstream(workdir: &Path, branch_ref: &str) -> Result<Option<String>> {
    let mut cmd = git_workdir_cmd_for(workdir);
    cmd.args(["for-each-ref", "--format=%(upstream)", "--", branch_ref]);
    let upstream = run_git_capture(cmd, "git for-each-ref primary upstream")?;
    Ok((!upstream.trim().is_empty()).then(|| upstream.trim().to_owned()))
}

impl GixRepo {
    pub(super) fn preview_worktree_sync_impl(&self, base: Base) -> Result<Preview> {
        self.require_working_tree()?;
        let token = CancellationToken::new();
        let worktree = canonical_path(&self.spec.workdir)?;
        let common_dir = self.common_dir_impl();
        let trees = self.list_worktrees_cancellable_impl(&token)?;
        let (primary, linked) = trees
            .split_first()
            .ok_or_else(|| refused("No primary worktree"))?;
        let tree = linked
            .iter()
            .find(|tree| tree.path == worktree)
            .ok_or_else(|| refused("Sync requires a registered linked checkout"))?;
        let git_dir = registered_git_dir(&common_dir, tree)
            .filter(|dir| self.repo().git_dir().canonicalize().ok().as_ref() == Some(dir))
            .ok_or_else(|| refused("The linked checkout registration changed"))?;
        if registered_git_dir(&common_dir, primary).is_none() {
            return Err(refused("The primary worktree registration changed"));
        }
        let branch = tree
            .branch
            .clone()
            .ok_or_else(|| refused("Switch to a local branch before syncing"))?;
        let head = tree
            .head
            .clone()
            .filter(|id| !id.is_uncommitted())
            .ok_or_else(|| refused("Commit a worktree revision before syncing"))?;
        let mut symbolic = self.git_workdir_cmd();
        symbolic.args(["symbolic-ref", "--quiet", "HEAD"]);
        if tree.bare
            || run_git_capture(symbolic, "git symbolic-ref HEAD")?.trim()
                != format!("refs/heads/{branch}")
            || self.resolve_ref_commit_impl("HEAD")?.as_ref() != Some(&head)
            || trees
                .iter()
                .filter(|tree| tree.branch.as_ref() == Some(&branch))
                .count()
                != 1
        {
            return Err(refused(
                "The worktree branch is not exclusively checked out here",
            ));
        }
        let primary_branch = primary
            .branch
            .clone()
            .ok_or_else(|| refused("The primary worktree needs a local branch"))?;
        let primary_ref = format!("refs/heads/{primary_branch}");
        let primary_head = primary
            .head
            .clone()
            .filter(|id| !id.is_uncommitted())
            .ok_or_else(|| refused("The primary branch has no commit"))?;
        let upstream_ref = primary_upstream(&primary.path, &primary_ref)?;
        let base_ref = match base {
            Base::Primary => primary_ref,
            Base::Upstream => upstream_ref
                .clone()
                .ok_or_else(|| refused("The primary branch has no upstream"))?,
        };
        let base_head = self
            .resolve_ref_commit_impl(&base_ref)?
            .ok_or_else(|| refused("The selected base ref has no locally available commit"))?;
        if base == Base::Primary && primary_head != base_head {
            return Err(refused("The primary branch moved. Refresh the preview"));
        }
        let (behind, ahead) = self.rev_list_left_right_count(&base_head, &head, &token)?;
        let changes = self.worktree_sync_changes(&token)?;
        let mut blocked = None;
        let mut available = Vec::new();
        if changes.operation != FinishOperation::None || git_dir.join("SQUASH_MSG").is_file() {
            blocked = Some("Finish the current Git operation first");
        } else if git_dir.join("locked").is_file()
            || self.spec.workdir.metadata()?.permissions().readonly()
            || git_dir.metadata()?.permissions().readonly()
        {
            blocked = Some("The linked worktree is locked or read-only");
        } else if changes.fingerprint.is_none() {
            blocked = Some("The local edits could not be verified");
        } else if behind > 0 {
            if !changes.tracked {
                if ahead == 0 {
                    available.push(Strategy::FastForward);
                }
                available.push(Strategy::Merge);
            }
            if ahead == 0 || self.range_is_linear(&base_head, &head, &token)? {
                available.push(Strategy::Rebase);
            }
            if available.is_empty() {
                blocked = Some("Save local edits before merging a branch with merge commits");
            }
        }
        Ok(Preview {
            base,
            worktree,
            common_dir,
            git_dir,
            branch,
            head,
            primary_branch,
            primary_head,
            upstream_ref,
            base_ref,
            base_head,
            ahead,
            behind,
            dirty: changes.dirty,
            operation: changes.operation,
            recommended: available.first().copied(),
            available,
            blocked_reason: blocked.map(str::to_owned),
            status_fingerprint: changes.fingerprint.unwrap_or_default(),
        })
    }

    pub(super) fn sync_worktree_impl(
        &self,
        expected: &Preview,
        strategy: Strategy,
    ) -> Result<Outcome> {
        let current = self.preview_worktree_sync_impl(expected.base)?;
        if &current != expected {
            return Err(refused("The preview changed. Review the worktree again"));
        }
        if let Some(reason) = &current.blocked_reason {
            return Err(refused(reason));
        }
        if current.behind == 0 {
            return Ok(Outcome::UpToDate);
        }
        if !current.available.contains(&strategy) {
            return Err(refused(
                "The selected strategy is unavailable for this worktree",
            ));
        }
        refuse_hidden_index_paths(&current.worktree)?;
        self.check_merge_ignored_collisions_impl(&current.base_head)?;
        if strategy == Strategy::Rebase {
            self.check_replay_destinations(&current)?;
        }
        self.verify_sync_tips(&current)?;
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("--git-dir")
            .arg(&current.git_dir)
            .arg("--work-tree")
            .arg(&current.worktree)
            .env("GIT_EDITOR", "true")
            .env("GIT_MERGE_AUTOEDIT", "no")
            .args([
                "-c",
                "submodule.recurse=false",
                "-c",
                "rerere.enabled=false",
            ]);
        let label = match strategy {
            Strategy::FastForward | Strategy::Merge => {
                cmd.arg("-c")
                    .arg(format!("branch.{}.mergeoptions=", current.branch))
                    .args([
                        "merge",
                        "--no-overwrite-ignore",
                        "--no-autostash",
                        "--no-edit",
                        "--commit",
                        "--no-squash",
                        "-s",
                        "ort",
                    ]);
                if strategy == Strategy::FastForward {
                    cmd.arg("--ff-only");
                    "git merge --ff-only"
                } else {
                    cmd.arg("--no-ff");
                    "git merge --no-ff"
                }
            }
            Strategy::Rebase => {
                cmd.args([
                    "rebase",
                    "--merge",
                    "--strategy=ort",
                    "--no-update-refs",
                    "--no-rebase-merges",
                    "--no-fork-point",
                    "--no-reapply-cherry-picks",
                    "--no-autosquash",
                    "--autostash",
                ]);
                "git rebase --autostash"
            }
        };
        cmd.arg("--").arg(current.base_head.as_ref());
        let raw = run_git_raw_output(cmd, label)?;
        // Applying an autostash may leave unmerged entries even after exit 0.
        let mut unmerged = self.git_workdir_cmd();
        unmerged.args([
            "diff",
            "--no-ext-diff",
            "--name-only",
            "--diff-filter=U",
            "-z",
            "--",
        ]);
        let paths = run_git_capture_bytes(unmerged, "git diff --diff-filter=U")?;
        let output = command_output(label, &raw);
        if let Some(path) = paths.split(|b| *b == 0).find(|p| !p.is_empty()) {
            return Ok(Outcome::Conflicted {
                output,
                first_unmerged_path: path_buf_from_git_bytes(path, "sync conflict")?,
            });
        }
        if !raw.status.success() {
            return Err(git_command_failed_error(label, raw));
        }
        Ok(Outcome::Applied(output))
    }

    /// Collision checks can walk a long replay. Recheck both registrations
    /// and refs immediately before writing without another working-tree scan.
    fn verify_sync_tips(&self, preview: &Preview) -> Result<()> {
        self.opened_topology.validate(&self.spec.workdir)?;
        let trees = self.list_worktrees_impl()?;
        let (primary, linked) = trees
            .split_first()
            .ok_or_else(|| refused("The worktrees changed"))?;
        let tree = linked
            .iter()
            .find(|tree| tree.path == preview.worktree)
            .ok_or_else(|| refused("The linked checkout registration changed"))?;
        if registered_git_dir(&preview.common_dir, tree).as_ref() != Some(&preview.git_dir)
            || registered_git_dir(&preview.common_dir, primary).is_none()
            || preview.git_dir.join("locked").exists()
            || tree.head.as_ref() != Some(&preview.head)
            || tree.branch.as_ref() != Some(&preview.branch)
            || trees
                .iter()
                .filter(|tree| tree.branch.as_ref() == Some(&preview.branch))
                .count()
                != 1
            || primary.head.as_ref() != Some(&preview.primary_head)
            || primary.branch.as_ref() != Some(&preview.primary_branch)
            || self.resolve_ref_commit_impl(&preview.base_ref)?.as_ref() != Some(&preview.base_head)
            || self.operation_state_on_disk()?
            || preview.git_dir.join("BISECT_START").exists()
            || (preview.base == Base::Upstream
                && primary_upstream(
                    &primary.path,
                    &format!("refs/heads/{}", preview.primary_branch),
                )? != preview.upstream_ref)
        {
            return Err(refused(
                "The checkout or base changed. Review the worktree again",
            ));
        }
        Ok(())
    }

    fn check_replay_destinations(&self, preview: &Preview) -> Result<()> {
        // Rebase first checks out the base, then writes each replayed commit.
        // An intermediate commit can add a file the last commit deleted again.
        let mut local = self.git_workdir_cmd();
        local.args(["ls-files", "--others", "--directory", "-z"]);
        let local = run_git_capture_bytes(local, "git ls-files untracked and ignored")?;
        if local.is_empty() {
            return Ok(());
        }
        let mut base = self.git_workdir_cmd();
        base.args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--diff-filter=AMT",
            "--name-only",
            "-z",
            preview.head.as_ref(),
            preview.base_head.as_ref(),
            "--",
        ]);
        let mut files = run_git_capture_bytes(base, "git diff rebase destinations")?;
        // Creating an autostash also resets to the old HEAD. A staged removal
        // may have left an untracked replacement file at that old tracked path.
        let mut index = self.git_workdir_cmd();
        index.args([
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-renames",
            "--diff-filter=D",
            "--name-only",
            "-z",
            preview.head.as_ref(),
            "--",
        ]);
        files.extend(run_git_capture_bytes(
            index,
            "git diff autostash reset paths",
        )?);
        let mut history = self.git_workdir_cmd();
        history
            .args([
                "log",
                "--no-notes",
                "--no-decorate",
                "--format=",
                "--no-renames",
                "--name-only",
                "-z",
            ])
            .arg(format!("{}..{}", preview.base_head, preview.head))
            .arg("--");
        files.extend(run_git_capture_bytes(history, "git log replay paths")?);
        let mut paths: BTreeSet<PathBuf> = files
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| path_buf_from_git_bytes(p, "rebase destination"))
            .collect::<Result<_>>()?;
        if preview.ahead > 0 && local_may_overlap_replay(&local, &files) {
            self.project_replay_paths(preview, &mut paths)?;
        }
        self.refuse_untracked_restore_paths("Rebase", &paths.into_iter().collect::<Vec<_>>())
    }

    /// Replaying an addition across a directory rename can write a destination
    /// absent from *both* tips. Model ort's successive three-way merges up to
    /// its first conflict, where native rebase hands control back to the user.
    fn project_replay_paths(&self, preview: &Preview, paths: &mut BTreeSet<PathBuf>) -> Result<()> {
        let mut revisions = self.git_workdir_cmd();
        revisions
            .args(["rev-list", "--reverse", "--right-only", "--cherry-pick"])
            .arg(format!("{}...{}", preview.base_head, preview.head));
        let revisions = run_git_capture(revisions, "git rev-list worktree sync replay")?;
        let mut onto = preview.base_head.to_string();
        for revision in revisions.split_ascii_whitespace() {
            let mut merge = self.git_workdir_cmd();
            merge
                .args(["merge-tree", "--write-tree", "-z", "--name-only"])
                .arg(format!("--merge-base={revision}^"))
                .arg(&onto)
                .arg(revision);
            let result = run_git_raw_output(merge, "git merge-tree replay destinations")?;
            let conflicted = match result.status.code() {
                Some(0) => false,
                Some(1) => true,
                _ => {
                    return Err(git_command_failed_error(
                        "git merge-tree replay destinations",
                        result,
                    ));
                }
            };
            let mut fields = result.stdout.split(|byte| *byte == 0);
            let tree = gix::ObjectId::from_hex(fields.next().unwrap_or_default())
                .map_err(|_| refused("Cannot verify intermediate rebase destinations"))?
                .to_string();
            let mut diff = self.git_workdir_cmd();
            diff.args([
                "diff",
                "--no-ext-diff",
                "--no-renames",
                "--diff-filter=AMT",
                "--name-only",
                "-z",
                &onto,
                &tree,
                "--",
            ]);
            for path in run_git_capture_bytes(diff, "git diff intermediate rebase destinations")?
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
            {
                paths.insert(path_buf_from_git_bytes(
                    path,
                    "intermediate rebase destination",
                )?);
            }
            if conflicted {
                // File/directory conflicts add a "~<side>" suffix. Git's real
                // rebase uses different side labels from the projected tree.
                for conflict in fields.take_while(|f| !f.is_empty()) {
                    if let Some(tilde) = conflict.iter().rposition(|b| *b == b'~') {
                        let prefix =
                            path_buf_from_git_bytes(&conflict[..=tilde], "rebase conflict path")?;
                        let parent = prefix.parent().unwrap_or(Path::new(""));
                        let Some(name) = prefix.file_name() else {
                            continue;
                        };
                        match std::fs::read_dir(preview.worktree.join(parent)) {
                            Ok(entries) => {
                                for entry in entries {
                                    let candidate = entry?.file_name();
                                    if candidate
                                        .as_encoded_bytes()
                                        .starts_with(name.as_encoded_bytes())
                                    {
                                        paths.insert(parent.join(candidate));
                                    }
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                }
                break;
            }
            onto = tree;
        }
        Ok(())
    }
}

/// Moving a path across a directory rename recombines components present in
/// the two histories. An unrelated top-level build/cache directory is enough
/// to skip the per-commit proof for that local entry.
fn local_may_overlap_replay(local: &[u8], changed: &[u8]) -> bool {
    let components: BTreeSet<_> = changed
        .split(|b| *b == 0 || *b == b'/')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_ascii_lowercase())
        .collect();
    if components.iter().any(|part| !part.is_ascii()) {
        return true;
    }
    local.split(|b| *b == 0).filter(|p| !p.is_empty()).any(|p| {
        let top = p
            .split(|b| *b == b'/')
            .next()
            .unwrap_or(p)
            .to_ascii_lowercase();
        // Avoid assumptions about filesystem-specific Unicode normalization.
        !top.is_ascii()
            || components.contains(&top)
            || top
                .iter()
                .enumerate()
                .any(|(index, byte)| *byte == b'~' && components.contains(&top[..index]))
    })
}
