use super::GixRepo;
use crate::refs::RootRef;
use crate::util::{
    command_output, git_command_failed_error, git_command_timeout, path_buf_from_git_bytes,
    push_literal_paths, run_command_with_timeout, run_git_capture_bytes_cancellable,
    run_git_with_output, validate_hex_commit_id, validate_ref_like_arg,
};
use gitcomet_core::conflict_session::reader_has_conflict_markers;
use gitcomet_core::domain::{CommitId, RepositoryMode};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::path_utils::canonicalize_or_original;
use gitcomet_core::services::{
    CancellationToken, CommandOutput, GitBackend as _, GitHooks, Result, SequencerState,
};
use gitcomet_core::worktree_finish::{
    ConflictOperation, FinishConflictStop, FinishOperation, FinishSnapshot,
    FinishStepCommandOutput, IgnoredFilesFingerprint, IntegrationPreview, TreeId,
    WorktreeEntryDigest,
};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};

pub(super) const NO_COLOR_CONFIG: [&str; 2] = ["-c", "color.ui=false"];
const MAX_PREVIEW_SUBJECTS: usize = 32;
const MAX_UNTRACKED_PATHS: usize = 512;
const MAX_IGNORED_SAMPLE: usize = 32;
const MAX_IGNORED_VERIFY_FILES: usize = 4096;
const MAX_IGNORED_VERIFY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_IGNORED_VERIFY_DEPTH: usize = 64;
const MAX_DIRTY_VERIFY_ENTRIES: usize = 2048;
const MAX_DIRTY_VERIFY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CONFLICT_MARKER_SCAN_FILES: usize = 256;
const MAX_CONFLICT_MARKER_SCAN_BYTES: u64 = 8 * 1024 * 1024;

impl GixRepo {
    pub(super) fn integration_preview_impl(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<IntegrationPreview> {
        cancellation.check_cancelled()?;
        let kind = self.repo().object_hash();
        if [target, source]
            .into_iter()
            .any(|id| super::object_id_from_commit_id(id, kind).is_none())
        {
            return Err(Error::new(ErrorKind::Unsupported(
                "Merge previews require full commit IDs.",
            )));
        }

        let (behind, ahead) = self.rev_list_left_right_count(target, source, cancellation)?;
        cancellation.check_cancelled()?;

        let source_is_ancestor_of_target =
            self.is_commit_ancestor_cancellable(source, target, cancellation)?;
        let target_is_ancestor_of_source =
            self.is_commit_ancestor_cancellable(target, source, cancellation)?;
        cancellation.check_cancelled()?;

        let target_tree = self.commit_tree_id(target, cancellation)?;
        let (tree, conflicts) = self.merge_tree_result(target, source, cancellation)?;
        let merged_tree = conflicts.is_none().then_some(tree);
        let conflict_paths = conflicts.unwrap_or_default();
        cancellation.check_cancelled()?;

        let linear = self.range_is_linear(target, source, cancellation)?;
        let commit_subjects = self.range_commit_subjects(target, source, cancellation)?;
        let touched_paths = self.range_touched_paths(target, source, cancellation)?;
        cancellation.check_cancelled()?;

        let likely_previously_squashed = ahead > 0
            && !source_is_ancestor_of_target
            && conflict_paths.is_empty()
            && merged_tree.is_some()
            && merged_tree == target_tree;

        Ok(IntegrationPreview {
            ahead,
            behind,
            source_is_ancestor_of_target,
            target_is_ancestor_of_source,
            merged_tree,
            target_tree,
            conflict_paths,
            linear,
            commit_subjects,
            likely_previously_squashed,
            touched_paths,
        })
    }

    pub(super) fn finish_snapshot_impl(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<FinishSnapshot> {
        cancellation.check_cancelled()?;
        let workdir = &self.spec.workdir;
        if !workdir.exists() {
            return Ok(FinishSnapshot {
                worktree_exists: false,
                ..Default::default()
            });
        }

        let is_bare = self.repository_mode_impl()? == RepositoryMode::Bare;
        let (is_primary_worktree, locked) = self.worktree_primary_and_locked(cancellation)?;
        cancellation.check_cancelled()?;

        let (head, head_tree, head_parents) = self.head_commit_metadata(cancellation)?;
        let (branch, detached) = self.head_branch_state(head.is_some(), cancellation)?;
        cancellation.check_cancelled()?;

        let repo = self.repo();
        let git_dir = repo.git_dir();
        // Ref-dependent state goes through the refs storage adapter. A rebase or cherry-pick
        // outranks a merge there, and `classify_operation` reports those first as well.
        let repo_operation = crate::refs::operation_state(&repo)?;
        let has_merge_head = repo_operation == Some(gix::state::InProgress::Merge);
        let bisect = repo_operation == Some(gix::state::InProgress::Bisect);
        let has_squash_msg = git_dir.join("SQUASH_MSG").is_file();
        let sequencer = self.sequencer_state_impl()?;

        if is_bare {
            let operation = classify_operation(sequencer, has_merge_head, bisect, false);
            return Ok(FinishSnapshot {
                worktree_exists: true,
                is_primary_worktree,
                is_bare: true,
                head,
                head_parents,
                head_tree,
                branch,
                detached,
                operation,
                has_merge_head,
                has_squash_msg,
                locked,
                ..Default::default()
            });
        }

        let status_summary = self.porcelain_v2_status_summary(cancellation)?;
        cancellation.check_cancelled()?;

        let operation = classify_operation(
            sequencer,
            has_merge_head,
            bisect,
            !status_summary.unmerged.is_empty(),
        );

        let conflict_stop = head
            .as_ref()
            .and_then(|head| finish_conflict_stop(&repo, head, &operation, has_squash_msg));

        let conflict_marker_paths = if operation != FinishOperation::None || has_squash_msg {
            let mut paths = scan_conflict_markers(workdir, &status_summary.candidate_marker_paths);
            for (path, id) in &status_summary.staged_marker_blobs {
                cancellation.check_cancelled()?;
                if self.staged_blob_has_markers(*id, cancellation)? {
                    paths.push(path.clone());
                }
            }
            paths.sort();
            paths.dedup();
            paths
        } else {
            Vec::new()
        };

        let ignored_fingerprint = Some(compute_ignored_fingerprint(
            workdir,
            &status_summary.ignored_all_paths,
            status_summary.ignored_paths_truncated,
            cancellation,
        )?);
        cancellation.check_cancelled()?;

        let untracked_fingerprint = if conflict_stop.is_some() {
            Some(compute_ignored_fingerprint(
                workdir,
                &status_summary.untracked_paths,
                status_summary.untracked_paths.len() != status_summary.untracked_count,
                cancellation,
            )?)
        } else {
            None
        };
        let dirty_entries = build_dirty_entries(
            workdir,
            &status_summary.raw_dirty_entries,
            status_summary.dirty_entries_truncated,
            cancellation,
        )?;
        cancellation.check_cancelled()?;

        let has_initialized_submodules = self.has_initialized_submodules_impl(cancellation)?;
        cancellation.check_cancelled()?;

        Ok(FinishSnapshot {
            worktree_exists: true,
            is_primary_worktree,
            is_bare: false,
            head,
            head_parents,
            head_tree,
            branch,
            detached,
            operation,
            has_merge_head,
            has_squash_msg,
            conflict_stop,
            unmerged: status_summary.unmerged,
            conflict_marker_paths,
            staged_count: status_summary.staged_count,
            unstaged_count: status_summary.unstaged_count,
            untracked_count: status_summary.untracked_count,
            untracked_paths: status_summary.untracked_paths,
            untracked_fingerprint,
            ignored_count: status_summary.ignored_count,
            ignored_sample: status_summary.ignored_sample,
            ignored_fingerprint,
            dirty_entries,
            has_initialized_submodules,
            locked,
        })
    }

    pub(super) fn merge_commit_at_impl(
        &self,
        reference: &CommitId,
        message: &str,
    ) -> Result<FinishStepCommandOutput> {
        self.check_merge_ignored_collisions_impl(reference)?;
        let label = format!(
            "git merge --ff --no-edit -m <message> -- {}",
            reference.as_ref()
        );
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .arg("merge")
            .arg("--no-overwrite-ignore")
            .arg("--ff")
            .arg("--no-edit")
            .arg("-m")
            .arg(message)
            .arg("--")
            .arg(reference.as_ref());
        run_step_preserving_auth_error(cmd, &label)
    }

    pub(super) fn squash_merge_at_impl(
        &self,
        reference: &CommitId,
    ) -> Result<FinishStepCommandOutput> {
        self.check_merge_ignored_collisions_impl(reference)?;
        let label = format!("git merge --squash --no-commit -- {}", reference.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .arg("merge")
            .arg("--no-overwrite-ignore")
            .arg("--squash")
            .arg("--no-commit")
            .arg("--")
            .arg(reference.as_ref());
        run_step_preserving_auth_error(cmd, &label)
    }

    pub(super) fn rebase_onto_at_impl(&self, target: &CommitId) -> Result<FinishStepCommandOutput> {
        validate_hex_commit_id(target)?;
        let label = format!(
            "git rebase --no-rebase-merges --no-update-refs --no-autosquash --no-autostash -- {}",
            target.as_ref()
        );
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .env("GIT_EDITOR", "true")
            .arg("rebase")
            .arg("--no-rebase-merges")
            .arg("--no-update-refs")
            .arg("--no-autosquash")
            .arg("--no-autostash")
            .arg("--")
            .arg(target.as_ref());
        run_step_preserving_auth_error(cmd, &label)
    }

    pub(super) fn rebase_continue_step_impl(&self) -> Result<FinishStepCommandOutput> {
        let label = "git rebase --continue";
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .env("GIT_EDITOR", "true")
            .arg("rebase")
            .arg("--continue");
        run_step_preserving_auth_error(cmd, label)
    }

    pub(super) fn abort_squash_merge_impl(&self) -> Result<CommandOutput> {
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .arg("reset")
            .arg("--merge");
        let output = run_git_with_output(cmd, "git reset --merge")?;

        let squash_msg = self.repo().path().join("SQUASH_MSG");
        if squash_msg.is_file() {
            let _ = std::fs::remove_file(&squash_msg);
        }
        Ok(output)
    }

    fn check_squash_restore_target(&self) -> Result<()> {
        // Git -C sets the working directory, but inherited repository settings
        // can still send the restore to a different worktree or index.
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
        ] {
            if std::env::var_os(key).is_some() {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Scoped squash abort refused: {key} can redirect Git. Check the worktree and retry without this environment variable."
                ))));
            }
        }

        if super::bare::native_path(&self.spec.workdir, "--show-toplevel")? != self.spec.workdir {
            return Err(Error::new(ErrorKind::Backend(
                "Scoped squash abort refused: Git resolves a different worktree. Check core.worktree before retrying."
                    .to_string(),
            )));
        }
        Ok(())
    }

    fn squash_restore_command(&self, args: &[&str], paths: &[PathBuf]) -> std::process::Command {
        let mut cmd = self.git_workdir_cmd();
        // Pin all four commands to the checkout used for the filesystem checks,
        // even if core.worktree changes between the preflight and a write.
        cmd.env("GIT_DIR", self.repo().path())
            .env("GIT_WORK_TREE", &self.spec.workdir);
        // These inherited settings conflict with Git's literal path mode.
        cmd.env_remove("GIT_GLOB_PATHSPECS")
            .env_remove("GIT_NOGLOB_PATHSPECS")
            .env_remove("GIT_ICASE_PATHSPECS");
        cmd.args(NO_COLOR_CONFIG).arg("--no-pager").args(args);
        push_literal_paths(&mut cmd, paths);
        cmd
    }

    pub(super) fn abort_squash_merge_paths_impl(
        &self,
        owned_paths: &[PathBuf],
    ) -> Result<CommandOutput> {
        let unique_path_set: BTreeSet<PathBuf> = owned_paths.iter().cloned().collect();
        if unique_path_set.is_empty() {
            return Err(Error::new(ErrorKind::Backend(
                "Refusing scoped squash abort with empty owned path list; preserving index and working tree."
                    .to_string(),
            )));
        }
        for path in &unique_path_set {
            if !is_safe_literal_repo_file_path(path) {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Refusing scoped squash abort for non-literal or unsafe path '{}'; preserving index and working tree.",
                    path.display()
                ))));
            }
        }
        self.check_squash_restore_target()?;
        let unique_paths: Vec<PathBuf> = unique_path_set.iter().cloned().collect();

        let mut combined_stdout = String::new();
        let mut combined_stderr = String::new();

        // F4: every query and write MUST use literal pathspecs so filenames such as `*`, `?`,
        // `[...]`, `:(glob)*`, `:(icase)...`, or `:!...` never expand to unrelated files.
        let ls_cmd = self.squash_restore_command(&["ls-tree", "-r", "-z", "HEAD"], &unique_paths);
        let ls_bytes = run_git_capture_bytes_cancellable(
            ls_cmd,
            "git ls-tree -r -z HEAD",
            &CancellationToken::new(),
        )?;
        let mut in_head_set = BTreeSet::new();
        for raw in ls_bytes.split(|b| *b == 0) {
            if raw.is_empty() {
                continue;
            }
            let Some(tab_pos) = raw.iter().position(|b| *b == b'\t') else {
                return Err(Error::new(ErrorKind::Backend(
                    "Scoped squash abort refused: unexpected HEAD ls-tree record format; preserving index and working tree."
                        .to_string(),
                )));
            };
            let meta = std::str::from_utf8(&raw[..tab_pos]).map_err(|_| {
                Error::new(ErrorKind::Backend(
                    "Scoped squash abort refused: invalid UTF-8 in HEAD ls-tree metadata; preserving index and working tree."
                        .to_string(),
                ))
            })?;
            let mut parts = meta.split_ascii_whitespace();
            let _mode = parts.next();
            let obj_type = parts.next();
            let _oid = parts.next();
            if obj_type != Some("blob") || parts.next().is_some() {
                return Err(Error::new(ErrorKind::Backend(
                    "Scoped squash abort refused: HEAD entry is not a regular blob file; preserving index and working tree."
                        .to_string(),
                )));
            }
            let matched = path_buf_from_git_bytes(&raw[tab_pos + 1..], "git ls-tree HEAD path")?;
            if !unique_path_set.contains(&matched) {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Scoped squash abort refused: HEAD lookup matched unowned path '{}'; preserving index and working tree.",
                    matched.display()
                ))));
            }
            in_head_set.insert(matched);
        }

        // Verify the index query matches ONLY exact owned literal file paths before any write.
        let ls_files_cmd = self.squash_restore_command(&["ls-files", "-z"], &unique_paths);
        let ls_files_bytes = run_git_capture_bytes_cancellable(
            ls_files_cmd,
            "git ls-files -z",
            &CancellationToken::new(),
        )?;
        for raw in ls_files_bytes.split(|b| *b == 0) {
            if raw.is_empty() {
                continue;
            }
            let matched = path_buf_from_git_bytes(raw, "git ls-files index path")?;
            if !unique_path_set.contains(&matched) {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Scoped squash abort refused: index lookup matched unowned path '{}'; preserving index and working tree.",
                    matched.display()
                ))));
            }
        }

        let mut in_head = Vec::new();
        let mut not_in_head = Vec::new();
        for path in unique_paths {
            if in_head_set.contains(&path) {
                in_head.push(path);
            } else {
                not_in_head.push(path);
            }
        }

        // Refuse disk directory collisions before mutating the index, working tree, or SQUASH_MSG.
        for path in &not_in_head {
            if let Ok(meta) = std::fs::symlink_metadata(self.spec.workdir.join(path))
                && meta.file_type().is_dir()
            {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Scoped squash abort refused: '{}' is a directory on disk; preserving index and working tree.",
                    path.display()
                ))));
            }
        }
        // Restoring an owned HEAD file replaces whatever occupies its path or its parent
        // directories, including ignored and untracked data `git status` never reports. Prove
        // every such entry is a squash-added owned path (removed by `git rm` below) before the
        // first write; otherwise refuse the whole abort so nothing is partially restored.
        let owned_removals: BTreeSet<&Path> = not_in_head.iter().map(PathBuf::as_path).collect();
        for path in &in_head {
            if let Ok(meta) = std::fs::symlink_metadata(self.spec.workdir.join(path))
                && meta.file_type().is_dir()
                && let Some(unowned) =
                    first_unowned_entry_in_dir(&self.spec.workdir, path, &owned_removals)
            {
                return Err(Error::new(ErrorKind::Backend(format!(
                    "Scoped squash abort refused: restoring '{}' as a file would delete '{}', which this squash does not own; preserving index, working tree and conflict state for manual recovery.",
                    path.display(),
                    unowned.display()
                ))));
            }
            for ancestor in path.ancestors().skip(1) {
                if ancestor.as_os_str().is_empty() {
                    break;
                }
                if let Ok(meta) = std::fs::symlink_metadata(self.spec.workdir.join(ancestor))
                    && !meta.file_type().is_dir()
                    && !owned_removals.contains(ancestor)
                {
                    return Err(Error::new(ErrorKind::Backend(format!(
                        "Scoped squash abort refused: restoring '{}' would replace '{}', which this squash does not own; preserving index, working tree and conflict state for manual recovery.",
                        path.display(),
                        ancestor.display()
                    ))));
                }
            }
        }

        if !not_in_head.is_empty() {
            let rm_cmd =
                self.squash_restore_command(&["rm", "-f", "--ignore-unmatch"], &not_in_head);
            let out = run_git_with_output(rm_cmd, "git rm -f --ignore-unmatch -- <squash-added>")?;
            if !out.stdout.is_empty() {
                combined_stdout.push_str(&out.stdout);
            }
            if !out.stderr.is_empty() {
                combined_stderr.push_str(&out.stderr);
            }
        }

        if !in_head.is_empty() {
            let checkout_cmd = self.squash_restore_command(&["checkout", "HEAD"], &in_head);
            let out = run_git_with_output(checkout_cmd, "git checkout HEAD -- <owned>")?;
            if !out.stdout.is_empty() {
                combined_stdout.push_str(&out.stdout);
            }
            if !out.stderr.is_empty() {
                combined_stderr.push_str(&out.stderr);
            }
        }

        let squash_msg = self.repo().path().join("SQUASH_MSG");
        if squash_msg.is_file() {
            let _ = std::fs::remove_file(&squash_msg);
        }

        Ok(CommandOutput {
            command: "abort squash merge (owned paths)".to_string(),
            stdout: combined_stdout,
            stderr: combined_stderr,
            exit_code: Some(0),
        })
    }

    pub(super) fn conclude_merge_impl(&self, message: Option<&str>) -> Result<CommandOutput> {
        if let Some(msg) = message {
            self.commit_with_identity_impl(msg, None, false, GitHooks::Run)?;
            let squash_msg = self.repo().path().join("SQUASH_MSG");
            if squash_msg.is_file() {
                let _ = std::fs::remove_file(&squash_msg);
            }
            return Ok(CommandOutput::empty_success("git commit"));
        }
        let mut cmd = self.git_workdir_cmd();
        cmd.args(NO_COLOR_CONFIG)
            .arg("--no-pager")
            .arg("commit")
            .arg("--no-edit");
        run_git_with_output(cmd, "git commit --no-edit")
    }

    pub(super) fn remove_worktree_checked_impl(
        &self,
        path: &Path,
        expected_head: &CommitId,
        expected_branch: &str,
        expected_ignored: &IgnoredFilesFingerprint,
    ) -> Result<CommandOutput> {
        self.remove_worktree_verified(path, expected_head, expected_branch, Some(expected_ignored))
    }

    /// Every check of [`Self::remove_worktree_checked_impl`]. Without
    /// `expected_ignored`, Git-ignored files are not compared and are deleted
    /// with the worktree, as a plain `git worktree remove` does; the caller
    /// must have told the user so.
    pub(super) fn remove_worktree_verified(
        &self,
        path: &Path,
        expected_head: &CommitId,
        expected_branch: &str,
        expected_ignored: Option<&IgnoredFilesFingerprint>,
    ) -> Result<CommandOutput> {
        self.remove_worktree_guarded(
            path,
            expected_head,
            expected_branch,
            expected_ignored,
            &|| Ok(()),
        )
    }

    pub(super) fn remove_worktree_guarded(
        &self,
        path: &Path,
        expected_head: &CommitId,
        expected_branch: &str,
        expected_ignored: Option<&IgnoredFilesFingerprint>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<CommandOutput> {
        validate_hex_commit_id(expected_head)?;
        let target_repo = crate::GixBackend.open(path)?;
        if target_repo.common_dir().map(canonicalize_or_original)
            != Some(canonicalize_or_original(self.common_dir_impl()))
        {
            return Err(Error::new(ErrorKind::Backend(
                "worktree repository changed".into(),
            )));
        }
        let snapshot = target_repo.finish_snapshot(&CancellationToken::new())?;
        if !snapshot.worktree_exists {
            return Err(Error::new(ErrorKind::Backend(
                "worktree directory no longer exists".to_string(),
            )));
        }
        if snapshot.is_primary_worktree {
            return Err(Error::new(ErrorKind::Backend(
                "cannot remove primary worktree".to_string(),
            )));
        }
        if snapshot.is_bare {
            return Err(Error::new(ErrorKind::Backend(
                "cannot remove bare worktree".to_string(),
            )));
        }
        if snapshot.locked {
            return Err(Error::new(ErrorKind::Backend(
                "worktree is locked".to_string(),
            )));
        }
        if snapshot.has_initialized_submodules {
            return Err(Error::new(ErrorKind::Backend(
                "worktree contains initialized submodules".to_string(),
            )));
        }
        if snapshot.operation != FinishOperation::None || snapshot.has_squash_msg {
            return Err(Error::new(ErrorKind::Backend(
                "worktree has an in-progress Git operation".to_string(),
            )));
        }
        if snapshot.detached {
            return Err(Error::new(ErrorKind::Backend(
                "worktree HEAD is detached".to_string(),
            )));
        }
        if snapshot.head.as_ref() != Some(expected_head)
            || snapshot.branch.as_deref() != Some(expected_branch)
        {
            return Err(Error::new(ErrorKind::Backend(
                "worktree HEAD or branch changed since integration completed".to_string(),
            )));
        }
        if !snapshot.is_completely_clean() {
            return Err(Error::new(ErrorKind::Backend(
                "worktree has uncommitted or untracked changes".to_string(),
            )));
        }
        refuse_hidden_index_paths(path)?;
        if let Some(expected_ignored) = expected_ignored
            && (!matches!(expected_ignored, IgnoredFilesFingerprint::Verified { .. })
                || snapshot.ignored_fingerprint.as_ref() != Some(expected_ignored))
        {
            return Err(Error::new(ErrorKind::Backend(
                "Git-ignored files changed or could not be verified before removal.".into(),
            )));
        }
        // Git can recursively remove a registered child inside an ignored directory.
        let root = canonicalize_or_original(path.to_path_buf());
        if let Some(child) = self
            .list_worktrees_impl()?
            .into_iter()
            .find(|worktree| worktree.path != root && worktree.path.starts_with(&root))
        {
            return Err(Error::new(ErrorKind::Backend(format!(
                "Cannot remove worktree '{}': it contains registered worktree '{}'.",
                root.display(),
                child.path.display()
            ))));
        }
        check()?;
        // Never passes `--force` and never deletes the branch ref.
        self.remove_worktree_with_output_impl(path)
    }

    pub(super) fn resolve_ref_commit_impl(&self, reference: &str) -> Result<Option<CommitId>> {
        validate_ref_like_arg(reference, "reference")?;
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-parse")
            .arg("--verify")
            .arg("--quiet")
            .arg(format!("{reference}^{{commit}}"));
        let output =
            run_command_with_timeout(cmd, "git rev-parse --verify", git_command_timeout(), None)?;
        if !output.status.success() {
            return Ok(None);
        }
        let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if sha.is_empty() {
            Ok(None)
        } else {
            Ok(Some(CommitId(sha.into())))
        }
    }

    pub(super) fn linear_range_after_impl(
        &self,
        base: &CommitId,
        head: &CommitId,
    ) -> Result<Option<(CommitId, usize)>> {
        validate_hex_commit_id(base)?;
        validate_hex_commit_id(head)?;
        let range = format!("{}..{}", base.as_ref(), head.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-list")
            .arg("--first-parent")
            .arg("--reverse")
            .arg(&range);
        let bytes = run_git_capture_bytes_cancellable(
            cmd,
            "git rev-list --first-parent --reverse",
            &CancellationToken::new(),
        )?;
        let text = String::from_utf8_lossy(&bytes);
        let commits: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let Some(oldest) = commits.first() else {
            return Ok(None);
        };
        Ok(Some((CommitId((*oldest).into()), commits.len())))
    }

    pub(super) fn is_commit_ancestor_impl(
        &self,
        ancestor: &CommitId,
        descendant: &CommitId,
    ) -> Result<bool> {
        self.is_commit_ancestor_cancellable(ancestor, descendant, &CancellationToken::new())
    }

    fn is_commit_ancestor_cancellable(
        &self,
        ancestor: &CommitId,
        descendant: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        validate_hex_commit_id(ancestor)?;
        validate_hex_commit_id(descendant)?;
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("merge-base")
            .arg("--is-ancestor")
            .arg(ancestor.as_ref())
            .arg(descendant.as_ref());
        let output = run_command_with_timeout(
            cmd,
            "git merge-base --is-ancestor",
            git_command_timeout(),
            Some(cancellation),
        )?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(git_command_failed_error(
                "git merge-base --is-ancestor",
                output,
            )),
        }
    }

    pub(super) fn rev_list_left_right_count(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<(usize, usize)> {
        let range = format!("{}...{}", target.as_ref(), source.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-list")
            .arg("--left-right")
            .arg("--count")
            .arg(&range);
        let bytes = run_git_capture_bytes_cancellable(
            cmd,
            "git rev-list --left-right --count",
            cancellation,
        )?;
        let text = String::from_utf8_lossy(&bytes);
        let mut parts = text.split_whitespace();
        let behind = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let ahead = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        Ok((behind, ahead))
    }

    pub(super) fn commit_tree_id(
        &self,
        commit: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TreeId>> {
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-parse")
            .arg("--verify")
            .arg(format!("{}^{{tree}}", commit.as_ref()));
        let bytes = run_git_capture_bytes_cancellable(cmd, "git rev-parse tree", cancellation)?;
        let sha = String::from_utf8_lossy(&bytes).trim().to_string();
        Ok((!sha.is_empty()).then(|| TreeId::from(sha)))
    }

    pub(super) fn check_merge_ignored_collisions_impl(&self, source: &CommitId) -> Result<()> {
        // The guard immediately before a real Git operation must use the same
        // checkout, attributes and options as the operation itself.
        self.check_ignored_destinations(source, false)
    }

    pub(super) fn preview_merge_ignored_collisions(&self, source: &CommitId) -> Result<()> {
        self.check_ignored_destinations(source, true)
    }

    fn check_ignored_destinations(&self, source: &CommitId, preview: bool) -> Result<()> {
        validate_hex_commit_id(source)?;
        let token = CancellationToken::new();
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ]);
        if run_git_capture_bytes_cancellable(cmd, "git ls-files ignored paths", &token)?.is_empty()
        {
            return Ok(());
        }
        // ort can overwrite ignored files in a non-fast-forward merge even with
        // --no-overwrite-ignore. Its result tree accounts for directory renames
        // and paths relocated by file/directory conflicts. Use the same ref
        // spellings as the merge so the conflict filenames match.
        let scratch = preview
            .then(|| super::merge_preview::MergeSandbox::at_head(self, &token))
            .transpose()?;
        let command = || match &scratch {
            Some(dir) => dir.command(),
            None => self.git_workdir_cmd(),
        };
        let (tree, _) = super::merge_preview::merge_tree(command(), "HEAD", source, &token)?;
        let mut cmd = command();
        cmd.args([
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--diff-filter=AMT",
            "--name-only",
            "-z",
            "HEAD",
            tree.as_ref(),
            "--",
        ]);
        let changed = run_git_capture_bytes_cancellable(cmd, "git diff merged tree paths", &token)?;
        let paths = changed
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| path_buf_from_git_bytes(p, "merge destination path"))
            .collect::<Result<Vec<_>>>()?;
        self.refuse_untracked_restore_paths("Merge", &paths)
    }

    pub(super) fn range_is_linear(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        let range = format!("{}..{}", target.as_ref(), source.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-list")
            .arg("--merges")
            .arg("--count")
            .arg(&range);
        let bytes =
            run_git_capture_bytes_cancellable(cmd, "git rev-list --merges --count", cancellation)?;
        let count = String::from_utf8_lossy(&bytes)
            .trim()
            .parse::<usize>()
            .unwrap_or(0);
        Ok(count == 0)
    }

    fn range_commit_subjects(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<String>> {
        let range = format!("{}..{}", target.as_ref(), source.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("log")
            .arg("--no-show-signature")
            .arg("--reverse")
            .arg(format!("--max-count={MAX_PREVIEW_SUBJECTS}"))
            .arg("--format=%s")
            .arg(&range);
        let bytes = run_git_capture_bytes_cancellable(cmd, "git log --format=%s", cancellation)?;
        let text = String::from_utf8_lossy(&bytes);
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect())
    }

    fn range_touched_paths(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<PathBuf>> {
        let range = format!("{}...{}", target.as_ref(), source.as_ref());
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "-z",
            &range,
            "--",
        ]);
        let bytes =
            run_git_capture_bytes_cancellable(cmd, "git diff --name-only -z", cancellation)?;
        let mut paths = Vec::new();
        for raw in bytes.split(|b| *b == 0) {
            if raw.is_empty() {
                continue;
            }
            paths.push(path_buf_from_git_bytes(raw, "git diff --name-only -z")?);
        }
        Ok(paths)
    }

    fn worktree_primary_and_locked(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<(bool, bool)> {
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("worktree").arg("list").arg("--porcelain").arg("-z");
        let bytes = run_git_capture_bytes_cancellable(
            cmd,
            "git worktree list --porcelain -z",
            cancellation,
        )?;
        let self_path = canonicalize_or_original(self.spec.workdir.clone());

        let mut is_first = true;
        let mut current_path: Option<PathBuf> = None;
        let mut current_locked = false;

        let check_record =
            |path: Option<PathBuf>, locked: bool, primary: bool| -> Option<(bool, bool)> {
                let path = path?;
                if canonicalize_or_original(path) == self_path {
                    Some((primary, locked))
                } else {
                    None
                }
            };

        for field in bytes.split(|b| *b == 0) {
            if field.is_empty() {
                if let Some(found) = check_record(current_path.take(), current_locked, is_first) {
                    return Ok(found);
                }
                is_first = false;
                current_locked = false;
                continue;
            }
            if let Some(rest) = field.strip_prefix(b"worktree ") {
                current_path = Some(path_buf_from_git_bytes(rest, "git worktree list")?);
            } else if field == b"locked" || field.starts_with(b"locked ") {
                current_locked = true;
            }
        }
        if let Some(found) = check_record(current_path.take(), current_locked, is_first) {
            return Ok(found);
        }
        Ok((false, false))
    }

    fn head_commit_metadata(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<(Option<CommitId>, Option<TreeId>, Vec<CommitId>)> {
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("log")
            .arg("-1")
            .arg("--format=%H%n%T%n%P")
            .arg("HEAD");
        let output = run_command_with_timeout(
            cmd,
            "git log -1 HEAD metadata",
            git_command_timeout(),
            Some(cancellation),
        )?;
        if !output.status.success() {
            return Ok((None, None, Vec::new()));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        let head = lines
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| CommitId(s.into()));
        let tree = lines
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(TreeId::from);
        let parents = lines
            .next()
            .map(|line| {
                line.split_whitespace()
                    .filter(|s| !s.is_empty())
                    .map(|s| CommitId(s.into()))
                    .collect()
            })
            .unwrap_or_default();
        Ok((head, tree, parents))
    }

    fn head_branch_state(
        &self,
        has_head: bool,
        cancellation: &CancellationToken,
    ) -> Result<(Option<String>, bool)> {
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("symbolic-ref")
            .arg("--quiet")
            .arg("--short")
            .arg("HEAD");
        let output = run_command_with_timeout(
            cmd,
            "git symbolic-ref --short HEAD",
            git_command_timeout(),
            Some(cancellation),
        )?;
        if output.status.success() {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !name.is_empty() {
                return Ok((Some(name), false));
            }
        }
        Ok((None, has_head))
    }

    fn staged_blob_has_markers(
        &self,
        id: gix::ObjectId,
        cancellation: &CancellationToken,
    ) -> Result<bool> {
        let repo = self.repo();
        let header = repo
            .find_header(id)
            .map_err(|e| Error::new(ErrorKind::Backend(format!("read staged blob {id}: {e}"))))?;
        if header.size() <= MAX_CONFLICT_MARKER_SCAN_BYTES {
            let blob = repo.find_blob(id).map_err(|e| {
                Error::new(ErrorKind::Backend(format!("read staged blob {id}: {e}")))
            })?;
            return Ok(reader_has_conflict_markers(
                blob.data.as_slice(),
                header.size() + 1,
            )?);
        }
        // Stream large blobs through Git to inspect the entire index version
        // while bounding memory independently of blob and line size.
        let mut cmd = self.git_workdir_cmd();
        cmd.args(["cat-file", "blob", &id.to_string()]);
        crate::util::run_git_parsed_stdout_cancellable(
            cmd,
            "git cat-file staged blob",
            false,
            cancellation,
            |stdout| {
                let mut reader = BufReader::new(stdout);
                let flagged = reader_has_conflict_markers(&mut reader, u64::MAX)?;
                std::io::copy(&mut reader, &mut std::io::sink())?;
                Ok(flagged)
            },
        )
    }

    fn porcelain_v2_status_summary(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<StatusSummary> {
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("status")
            .arg("--porcelain=v2")
            .arg("-z")
            .arg("--ignored=traditional")
            .arg("--untracked-files=all");
        let bytes = run_git_capture_bytes_cancellable(
            cmd,
            "git status --porcelain=v2 -z --ignored=traditional",
            cancellation,
        )?;
        parse_porcelain_v2_status(&bytes)
    }

    /// Sync only snapshots edits it might autostash. Ignored trees can be very
    /// large; exact destination collision checks belong to the requested write.
    pub(super) fn worktree_sync_changes(
        &self,
        token: &CancellationToken,
    ) -> Result<super::worktree_sync::SyncChanges> {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--no-branch",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ]);
        let bytes = run_git_capture_bytes_cancellable(cmd, "git status for worktree sync", token)?;
        let status = parse_porcelain_v2_status(&bytes)?;
        let state = crate::refs::operation_state(&self.repo())?;
        let operation = classify_operation(
            self.sequencer_state_impl()?,
            state == Some(gix::state::InProgress::Merge),
            state == Some(gix::state::InProgress::Bisect),
            !status.unmerged.is_empty(),
        );
        let tracked =
            status.staged_count > 0 || status.unstaged_count > 0 || !status.unmerged.is_empty();
        let verified = build_dirty_entries(
            &self.spec.workdir,
            &status.raw_dirty_entries,
            status.dirty_entries_truncated,
            token,
        )?;
        let fingerprint = verified.map(|entries| {
            let mut fingerprint = DefaultHasher::new();
            bytes.hash(&mut fingerprint);
            entries.hash(&mut fingerprint);
            format!("{:016x}", fingerprint.finish())
        });
        Ok(super::worktree_sync::SyncChanges {
            tracked,
            dirty: tracked || status.untracked_count > 0,
            operation,
            fingerprint,
        })
    }

    fn has_initialized_submodules_impl(&self, cancellation: &CancellationToken) -> Result<bool> {
        if !self.spec.workdir.join(".gitmodules").is_file() {
            return Ok(false);
        }
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("submodule").arg("status");
        let output = run_command_with_timeout(
            cmd,
            "git submodule status",
            git_command_timeout(),
            Some(cancellation),
        )?;
        if !output.status.success() {
            // Conservatively report initialized if gitmodules exists and status failed.
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.lines().any(|line| {
            let trimmed = line.trim_end();
            !trimmed.is_empty() && !trimmed.starts_with('-')
        }))
    }
}

struct RawDirtyEntry {
    path: PathBuf,
    orig_path: Option<PathBuf>,
    status_code: String,
    index_identity: String,
}

struct StatusSummary {
    unmerged: Vec<PathBuf>,
    staged_count: usize,
    unstaged_count: usize,
    untracked_count: usize,
    untracked_paths: Vec<PathBuf>,
    ignored_count: usize,
    ignored_sample: Vec<PathBuf>,
    ignored_all_paths: Vec<PathBuf>,
    ignored_paths_truncated: bool,
    raw_dirty_entries: Vec<RawDirtyEntry>,
    dirty_entries_truncated: bool,
    candidate_marker_paths: Vec<PathBuf>,
    staged_marker_blobs: Vec<(PathBuf, gix::ObjectId)>,
}

/// Git status and worktree removal both trust these flags, even when a tracked
/// file was edited on disk. Refuse destructive writes when cleanliness is unknown.
pub(super) fn refuse_hidden_index_paths(workdir: &Path) -> Result<()> {
    let mut cmd = crate::util::git_workdir_cmd_for(workdir);
    cmd.args(["ls-files", "-v", "-z"]);
    let records = crate::util::run_git_capture_bytes(cmd, "git ls-files -v")?;
    for record in records.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        if record[0] == b'S' || record[0].is_ascii_lowercase() {
            let path = path_buf_from_git_bytes(&record[2..], "hidden index path")?;
            return Err(Error::new(ErrorKind::Backend(format!(
                "Cannot verify tracked contents of '{}': skip-worktree or assume-unchanged is set.",
                path.display()
            ))));
        }
    }
    Ok(())
}

fn finish_conflict_stop(
    repo: &gix::Repository,
    head: &CommitId,
    operation: &FinishOperation,
    has_squash_msg: bool,
) -> Option<FinishConflictStop> {
    fn read_metadata(path: &Path, limit: u64) -> Option<Vec<u8>> {
        let size = std::fs::symlink_metadata(path).ok()?;
        if !size.is_file() || size.len() > limit {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        ((bytes.len() as u64) <= limit).then_some(bytes)
    }
    fn read_oid(path: &Path) -> Option<CommitId> {
        let bytes = read_metadata(path, 128)?;
        let oid = gix::ObjectId::from_hex(bytes.trim_ascii()).ok()?;
        Some(CommitId(oid.to_string().into()))
    }
    let git_dir = repo.git_dir();
    let operation = match operation {
        FinishOperation::Other(SequencerState::CherryPick) => ConflictOperation::CherryPick {
            source: RootRef::CherryPick.conflict_source(repo)?,
        },
        FinishOperation::Other(SequencerState::Revert) => ConflictOperation::Revert {
            source: RootRef::Revert.conflict_source(repo)?,
        },
        FinishOperation::Merge => ConflictOperation::Merge {
            source: RootRef::Merge.conflict_source(repo)?,
        },
        FinishOperation::Rebase => {
            let (state_dir, stopped) = if git_dir.join("rebase-merge").is_dir() {
                (git_dir.join("rebase-merge"), "stopped-sha")
            } else {
                (git_dir.join("rebase-apply"), "original-commit")
            };
            let name = read_metadata(&state_dir.join("head-name"), 4096)?;
            ConflictOperation::Rebase {
                branch_ref: std::str::from_utf8(name.trim_ascii_end()).ok()?.to_owned(),
                original: read_oid(&state_dir.join("orig-head"))?,
                onto: read_oid(&state_dir.join("onto"))?,
                stopped_commit: read_oid(&state_dir.join(stopped))?,
            }
        }
        FinishOperation::SquashMergeConflict | FinishOperation::None if has_squash_msg => {
            // Squash does not write MERGE_HEAD. Git's generated commit list remains in
            // SQUASH_MSG while the user resolves and stages files.
            let bytes = read_metadata(&git_dir.join("SQUASH_MSG"), 8 * 1024 * 1024)?;
            let first_commit = bytes
                .split(|b| *b == b'\n')
                .find_map(|line| line.strip_prefix(b"commit "))?;
            let source = gix::ObjectId::from_hex(first_commit.trim_ascii()).ok()?;
            let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha256);
            hasher.update(&bytes);
            ConflictOperation::Squash {
                source: CommitId(source.to_string().into()),
                message_digest: hasher.try_finalize().ok()?.to_string(),
            }
        }
        _ => return None,
    };
    Some(FinishConflictStop {
        head: head.clone(),
        operation,
    })
}

fn classify_operation(
    sequencer: SequencerState,
    has_merge_head: bool,
    bisect: bool,
    has_unmerged: bool,
) -> FinishOperation {
    match sequencer {
        SequencerState::RebaseOrApply => FinishOperation::Rebase,
        SequencerState::CherryPick | SequencerState::Revert => FinishOperation::Other(sequencer),
        SequencerState::None => {
            if has_merge_head {
                FinishOperation::Merge
            } else if bisect {
                FinishOperation::Bisect
            } else if has_unmerged {
                FinishOperation::SquashMergeConflict
            } else {
                FinishOperation::None
            }
        }
    }
}

fn run_step_preserving_auth_error(
    cmd: std::process::Command,
    label: &str,
) -> Result<FinishStepCommandOutput> {
    let output = run_command_with_timeout(cmd, label, git_command_timeout(), None)?;
    if output.status.success() {
        return Ok(FinishStepCommandOutput::from_output(command_output(
            label, &output,
        )));
    }
    let cmd_out = command_output(label, &output);
    let classified = git_command_failed_error(label, output);
    if let ErrorKind::Git(failure) = classified.kind()
        && matches!(
            failure.auth_outcome(),
            Some(
                gitcomet_core::auth::AuthOutcome::NeedsInput(_)
                    | gitcomet_core::auth::AuthOutcome::Rejected(_)
            )
        )
    {
        return Err(classified);
    }
    Ok(FinishStepCommandOutput::from_output(cmd_out))
}

pub(super) fn parse_merge_tree_conflict_paths(stdout: &[u8]) -> Result<Vec<PathBuf>> {
    // Format of `git merge-tree --write-tree -z --name-only` on conflict (exit 1):
    // <tree-oid>\0<conflict-path-1>\0<conflict-path-2>\0\0<informational-messages...>
    let mut fields = stdout.split(|b| *b == 0);
    // First token is the synthesized tree OID.
    let _tree_oid = fields.next();
    let mut paths = Vec::new();
    for field in fields {
        if field.is_empty() {
            // Empty NUL-delimited record marks the end of the conflicted file list.
            break;
        }
        let path = path_buf_from_git_bytes(field, "git merge-tree conflict path")?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn parse_porcelain_v2_status(bytes: &[u8]) -> Result<StatusSummary> {
    let mut summary = StatusSummary {
        unmerged: Vec::new(),
        staged_count: 0,
        unstaged_count: 0,
        untracked_count: 0,
        untracked_paths: Vec::new(),
        ignored_count: 0,
        ignored_sample: Vec::new(),
        ignored_all_paths: Vec::new(),
        ignored_paths_truncated: false,
        raw_dirty_entries: Vec::new(),
        dirty_entries_truncated: false,
        candidate_marker_paths: Vec::new(),
        staged_marker_blobs: Vec::new(),
    };

    let mut fields = bytes.split(|b| *b == 0).peekable();
    while let Some(record) = fields.next() {
        if record.is_empty() {
            continue;
        }
        match record[0] {
            b'1' => {
                // `1 XY sub mH mI mW hH hI path` -> path starts after 8 spaces.
                if record.len() >= 4 {
                    if record[2] != b'.' {
                        summary.staged_count += 1;
                    }
                    if record[3] != b'.' {
                        summary.unstaged_count += 1;
                    }
                }
                if let Some((prefix, path_bytes)) = split_after_nth_space(record, 8) {
                    let path = path_buf_from_git_bytes(path_bytes, "git status path")?;
                    collect_staged_marker_blob(&mut summary, prefix, &path)?;
                    if summary.candidate_marker_paths.len() < MAX_CONFLICT_MARKER_SCAN_FILES {
                        summary.candidate_marker_paths.push(path.clone());
                    }
                    if summary.raw_dirty_entries.len() < MAX_DIRTY_VERIFY_ENTRIES {
                        let cols: Vec<&str> = std::str::from_utf8(prefix)
                            .unwrap_or_default()
                            .split(' ')
                            .collect();
                        let xy = cols.get(1).copied().unwrap_or("..");
                        let index_identity = format!(
                            "{}:{}:{}:{}",
                            cols.get(3).copied().unwrap_or(""),
                            cols.get(4).copied().unwrap_or(""),
                            cols.get(6).copied().unwrap_or(""),
                            cols.get(7).copied().unwrap_or(""),
                        );
                        summary.raw_dirty_entries.push(RawDirtyEntry {
                            path,
                            orig_path: None,
                            status_code: format!("1 {xy}"),
                            index_identity,
                        });
                    } else {
                        summary.dirty_entries_truncated = true;
                    }
                } else {
                    summary.dirty_entries_truncated = true;
                }
            }
            b'2' => {
                // `2 XY sub mH mI mW hH hI Xscore path\0origPath` -> consumes one extra NUL field.
                if record.len() >= 4 {
                    if record[2] != b'.' {
                        summary.staged_count += 1;
                    }
                    if record[3] != b'.' {
                        summary.unstaged_count += 1;
                    }
                }
                let orig_path_bytes = fields.next();
                if let Some((prefix, path_bytes)) = split_after_nth_space(record, 9)
                    && let Some(raw_orig) = orig_path_bytes.filter(|raw| !raw.is_empty())
                {
                    let path = path_buf_from_git_bytes(path_bytes, "git status rename path")?;
                    collect_staged_marker_blob(&mut summary, prefix, &path)?;
                    let orig_path =
                        Some(path_buf_from_git_bytes(raw_orig, "git status orig path")?);
                    if summary.candidate_marker_paths.len() < MAX_CONFLICT_MARKER_SCAN_FILES {
                        summary.candidate_marker_paths.push(path.clone());
                    }
                    if summary.raw_dirty_entries.len() < MAX_DIRTY_VERIFY_ENTRIES {
                        let cols: Vec<&str> = std::str::from_utf8(prefix)
                            .unwrap_or_default()
                            .split(' ')
                            .collect();
                        let xy = cols.get(1).copied().unwrap_or("..");
                        let index_identity = format!(
                            "{}:{}:{}:{}:{}",
                            cols.get(3).copied().unwrap_or(""),
                            cols.get(4).copied().unwrap_or(""),
                            cols.get(6).copied().unwrap_or(""),
                            cols.get(7).copied().unwrap_or(""),
                            cols.get(8).copied().unwrap_or(""),
                        );
                        summary.raw_dirty_entries.push(RawDirtyEntry {
                            path,
                            orig_path,
                            status_code: format!("2 {xy}"),
                            index_identity,
                        });
                    } else {
                        summary.dirty_entries_truncated = true;
                    }
                } else {
                    summary.dirty_entries_truncated = true;
                }
            }
            b'u' => {
                // `u XY sub m1 m2 m3 mW h1 h2 h3 path` -> path starts after 10 spaces.
                if let Some((prefix, path_bytes)) = split_after_nth_space(record, 10) {
                    let path = path_buf_from_git_bytes(path_bytes, "git status unmerged path")?;
                    if summary.candidate_marker_paths.len() < MAX_CONFLICT_MARKER_SCAN_FILES {
                        summary.candidate_marker_paths.push(path.clone());
                    }
                    summary.unmerged.push(path.clone());
                    if summary.raw_dirty_entries.len() < MAX_DIRTY_VERIFY_ENTRIES {
                        let cols: Vec<&str> = std::str::from_utf8(prefix)
                            .unwrap_or_default()
                            .split(' ')
                            .collect();
                        let xy = cols.get(1).copied().unwrap_or("UU");
                        let index_identity = format!(
                            "{}:{}:{}:{}:{}:{}",
                            cols.get(3).copied().unwrap_or(""),
                            cols.get(4).copied().unwrap_or(""),
                            cols.get(5).copied().unwrap_or(""),
                            cols.get(7).copied().unwrap_or(""),
                            cols.get(8).copied().unwrap_or(""),
                            cols.get(9).copied().unwrap_or(""),
                        );
                        summary.raw_dirty_entries.push(RawDirtyEntry {
                            path,
                            orig_path: None,
                            status_code: format!("u {xy}"),
                            index_identity,
                        });
                    } else {
                        summary.dirty_entries_truncated = true;
                    }
                } else {
                    summary.dirty_entries_truncated = true;
                }
            }
            b'?' => {
                summary.untracked_count += 1;
                if summary.untracked_paths.len() < MAX_UNTRACKED_PATHS
                    && let Some(path_bytes) = record.strip_prefix(b"? ")
                {
                    summary.untracked_paths.push(path_buf_from_git_bytes(
                        path_bytes,
                        "git status untracked path",
                    )?);
                }
            }
            b'!' => {
                summary.ignored_count += 1;
                if let Some(path_bytes) = record.strip_prefix(b"! ") {
                    let path = path_buf_from_git_bytes(path_bytes, "git status ignored path")?;
                    if summary.ignored_sample.len() < MAX_IGNORED_SAMPLE {
                        summary.ignored_sample.push(path.clone());
                    }
                    if summary.ignored_all_paths.len() < MAX_IGNORED_VERIFY_FILES {
                        summary.ignored_all_paths.push(path);
                    } else {
                        summary.ignored_paths_truncated = true;
                    }
                }
            }
            _ => {
                if record[0] != b'#' {
                    summary.dirty_entries_truncated = true;
                }
            }
        }
    }

    Ok(summary)
}

// Both ordinary and rename records contain mI and hI at columns 4 and 7.
// hI identifies the exact stage-zero contents that Git will commit.
fn collect_staged_marker_blob(
    summary: &mut StatusSummary,
    prefix: &[u8],
    path: &Path,
) -> Result<()> {
    let cols: Vec<_> = prefix.split(|b| *b == b' ').collect();
    if cols[1].starts_with(b".") || !matches!(cols[4], b"100644" | b"100755") {
        return Ok(());
    }
    let oid = gix::ObjectId::from_hex(cols[7])
        .map_err(|e| Error::new(ErrorKind::Backend(format!("invalid staged blob ID: {e}"))))?;
    summary.staged_marker_blobs.push((path.to_path_buf(), oid));
    Ok(())
}

fn split_after_nth_space(bytes: &[u8], spaces: usize) -> Option<(&[u8], &[u8])> {
    let mut count = 0;
    for (idx, byte) in bytes.iter().enumerate() {
        if *byte == b' ' {
            count += 1;
            if count == spaces {
                return Some((&bytes[..idx], &bytes[idx + 1..]));
            }
        }
    }
    None
}

fn compute_ignored_fingerprint(
    workdir: &Path,
    ignored_paths: &[PathBuf],
    truncated: bool,
    cancellation: &CancellationToken,
) -> Result<IgnoredFilesFingerprint> {
    if truncated {
        return Ok(IgnoredFilesFingerprint::Unverifiable(
            "ignored file count exceeded verification budget".to_string(),
        ));
    }
    if ignored_paths.is_empty() {
        return Ok(IgnoredFilesFingerprint::empty_verified());
    }

    // Components discard trailing directory separators while preserving native
    // bytes and literal backslashes on Unix.
    let mut roots: Vec<PathBuf> = ignored_paths
        .iter()
        .map(|p| p.components().collect())
        .collect();
    roots.sort();
    roots.dedup();

    let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha256);
    let mut entry_count = 0usize;
    let mut bytes_hashed = 0u64;

    for root in &roots {
        if let Err(reason) = hash_ignored_tree(
            workdir,
            root,
            0,
            &mut entry_count,
            &mut bytes_hashed,
            &mut hasher,
            cancellation,
        )? {
            return Ok(IgnoredFilesFingerprint::Unverifiable(reason));
        }
    }

    let digest = hasher
        .try_finalize()
        .map_err(|err| Error::new(ErrorKind::Backend(err.to_string())))?
        .to_string();
    Ok(IgnoredFilesFingerprint::Verified {
        entry_count,
        digest,
    })
}

fn hash_ignored_tree(
    workdir: &Path,
    relative: &Path,
    depth: usize,
    entry_count: &mut usize,
    bytes_hashed: &mut u64,
    hasher: &mut gix::hash::Hasher,
    cancellation: &CancellationToken,
) -> Result<std::result::Result<(), String>> {
    cancellation.check_cancelled()?;
    if depth > MAX_IGNORED_VERIFY_DEPTH {
        return Ok(Err("ignored directory nesting exceeded depth limit".into()));
    }
    *entry_count = entry_count.saturating_add(1);
    if *entry_count > MAX_IGNORED_VERIFY_FILES {
        return Ok(Err("ignored file count exceeded verification budget".into()));
    }

    let full_path = workdir.join(relative);
    let metadata = match std::fs::symlink_metadata(&full_path) {
        Ok(meta) => meta,
        Err(err) => {
            return Ok(Err(format!(
                "could not inspect ignored path '{}': {err}",
                relative.display()
            )));
        }
    };

    let rel_bytes = relative.as_os_str().as_encoded_bytes();
    hasher.update(&(rel_bytes.len() as u64).to_le_bytes());
    hasher.update(rel_bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        hasher.update(&metadata.permissions().mode().to_le_bytes());
    }
    #[cfg(not(unix))]
    hasher.update(&[u8::from(metadata.permissions().readonly())]);

    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        hasher.update(b"symlink");
        match std::fs::read_link(&full_path) {
            Ok(target) => {
                let bytes = target.as_os_str().as_encoded_bytes();
                hasher.update(&(bytes.len() as u64).to_le_bytes());
                hasher.update(bytes);
                return Ok(Ok(()));
            }
            Err(err) => {
                return Ok(Err(format!(
                    "could not read ignored symlink '{}': {err}",
                    relative.display()
                )));
            }
        }
    }

    if file_type.is_file() {
        hasher.update(b"file");
        let len = metadata.len();
        hasher.update(&len.to_le_bytes());
        if bytes_hashed.saturating_add(len) > MAX_IGNORED_VERIFY_BYTES {
            return Ok(Err(
                "ignored file total size exceeded verification budget".into()
            ));
        }
        let mut file = match File::open(&full_path) {
            Ok(f) => f,
            Err(err) => {
                return Ok(Err(format!(
                    "could not read ignored file '{}': {err}",
                    relative.display()
                )));
            }
        };
        let mut buf = [0u8; 64 * 1024];
        loop {
            cancellation.check_cancelled()?;
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    *bytes_hashed = bytes_hashed.saturating_add(n as u64);
                    if *bytes_hashed > MAX_IGNORED_VERIFY_BYTES {
                        return Ok(Err(
                            "ignored file total size exceeded verification budget".into()
                        ));
                    }
                    hasher.update(&buf[..n]);
                }
                Err(err) => {
                    return Ok(Err(format!(
                        "failed reading ignored file '{}': {err}",
                        relative.display()
                    )));
                }
            }
        }
        return Ok(Ok(()));
    }

    if file_type.is_dir() {
        hasher.update(b"dir");
        let read_dir = match std::fs::read_dir(&full_path) {
            Ok(rd) => rd,
            Err(err) => {
                return Ok(Err(format!(
                    "could not read ignored directory '{}': {err}",
                    relative.display()
                )));
            }
        };
        let mut children = Vec::new();
        for entry in read_dir {
            match entry {
                Ok(e) => children.push(e.file_name()),
                Err(err) => {
                    return Ok(Err(format!(
                        "failed enumerating ignored directory '{}': {err}",
                        relative.display()
                    )));
                }
            }
        }
        children.sort();
        for child_name in children {
            if let Err(reason) = hash_ignored_tree(
                workdir,
                &relative.join(child_name),
                depth + 1,
                entry_count,
                bytes_hashed,
                hasher,
                cancellation,
            )? {
                return Ok(Err(reason));
            }
        }
        return Ok(Ok(()));
    }

    Ok(Err(format!(
        "ignored path '{}' is not a regular file, symlink, or directory",
        relative.display()
    )))
}

fn build_dirty_entries(
    workdir: &Path,
    raw: &[RawDirtyEntry],
    truncated: bool,
    cancellation: &CancellationToken,
) -> Result<Option<Vec<WorktreeEntryDigest>>> {
    if truncated {
        return Ok(None);
    }
    if raw.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut entries = Vec::with_capacity(raw.len());
    let mut bytes_hashed = 0u64;
    for item in raw {
        cancellation.check_cancelled()?;
        let worktree_digest =
            match hash_single_worktree_entry(&workdir.join(&item.path), &mut bytes_hashed)? {
                SingleEntryHash::Missing => None,
                SingleEntryHash::Digest(d) => Some(d),
                SingleEntryHash::Unverifiable => return Ok(None),
            };
        entries.push(WorktreeEntryDigest {
            path: item.path.clone(),
            orig_path: item.orig_path.clone(),
            status_code: item.status_code.clone(),
            index_identity: item.index_identity.clone(),
            worktree_digest,
        });
    }
    entries.sort_by(|a, b| (&a.path, &a.orig_path).cmp(&(&b.path, &b.orig_path)));
    Ok(Some(entries))
}

enum SingleEntryHash {
    Missing,
    Digest(String),
    Unverifiable,
}

fn hash_single_worktree_entry(path: &Path, bytes_hashed: &mut u64) -> Result<SingleEntryHash> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SingleEntryHash::Missing);
        }
        Err(_) => return Ok(SingleEntryHash::Unverifiable),
    };
    let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha256);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        hasher.update(&metadata.permissions().mode().to_le_bytes());
    }
    #[cfg(not(unix))]
    hasher.update(&[u8::from(metadata.permissions().readonly())]);

    let ft = metadata.file_type();
    if ft.is_symlink() {
        hasher.update(b"symlink");
        let Ok(target) = std::fs::read_link(path) else {
            return Ok(SingleEntryHash::Unverifiable);
        };
        hasher.update(target.as_os_str().as_encoded_bytes());
    } else if ft.is_file() {
        hasher.update(b"file");
        let len = metadata.len();
        if bytes_hashed.saturating_add(len) > MAX_DIRTY_VERIFY_BYTES {
            return Ok(SingleEntryHash::Unverifiable);
        }
        hasher.update(&len.to_le_bytes());
        let Ok(mut file) = File::open(path) else {
            return Ok(SingleEntryHash::Unverifiable);
        };
        let mut buf = [0u8; 64 * 1024];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    *bytes_hashed = bytes_hashed.saturating_add(n as u64);
                    if *bytes_hashed > MAX_DIRTY_VERIFY_BYTES {
                        return Ok(SingleEntryHash::Unverifiable);
                    }
                    hasher.update(&buf[..n]);
                }
                Err(_) => return Ok(SingleEntryHash::Unverifiable),
            }
        }
    } else if ft.is_dir() {
        // Gitlink / submodule directory; cannot safely prove unmodified without deep check.
        return Ok(SingleEntryHash::Unverifiable);
    } else {
        return Ok(SingleEntryHash::Unverifiable);
    }

    let digest = hasher
        .try_finalize()
        .map_err(|err| Error::new(ErrorKind::Backend(err.to_string())))?
        .to_string();
    Ok(SingleEntryHash::Digest(digest))
}

fn is_safe_literal_repo_file_path(path: &Path) -> bool {
    let raw = path.as_os_str().as_encoded_bytes();
    if raw.is_empty() || path.is_absolute() || raw.ends_with(b"/") || raw.ends_with(b"\\") {
        return false;
    }
    let mut has_normal = false;
    for component in path.components() {
        match component {
            std::path::Component::Normal(_) => has_normal = true,
            _ => return false,
        }
    }
    has_normal
}

fn scan_conflict_markers(workdir: &Path, paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut flagged = Vec::new();
    for rel in paths {
        let full = workdir.join(rel);
        if !std::fs::symlink_metadata(&full).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let Ok(file) = File::open(&full) else {
            continue;
        };
        let reader = BufReader::new(file);
        if matches!(
            reader_has_conflict_markers(reader, MAX_CONFLICT_MARKER_SCAN_BYTES),
            Ok(true)
        ) {
            flagged.push(rel.clone());
        }
    }
    flagged
}

/// First entry under `dir` (relative to `workdir`) that an abort may not delete.
///
/// Walks without following symlinks, so ignored and untracked entries are seen too. A file or
/// symlink is allowed only when it is one of `owned_removals`; a directory only when it holds
/// some owned removal (an empty or unowned directory is user data). Unreadable directories count
/// as unprovable and are returned as the blocking entry.
pub(super) fn first_unowned_entry_in_dir(
    workdir: &Path,
    dir: &Path,
    owned_removals: &BTreeSet<&Path>,
) -> Option<PathBuf> {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(workdir.join(&current)) else {
            return Some(current);
        };
        let mut entries = entries.peekable();
        if entries.peek().is_none() {
            return Some(current);
        }
        for entry in entries {
            let Ok(entry) = entry else {
                return Some(current);
            };
            let relative = current.join(entry.file_name());
            let Ok(file_type) = entry.file_type() else {
                return Some(relative);
            };
            let allowed = if file_type.is_dir() {
                owned_removals
                    .iter()
                    .any(|owned| owned.starts_with(&relative) && *owned != relative)
            } else {
                owned_removals.contains(relative.as_path())
            };
            if !allowed {
                return Some(relative);
            }
            if file_type.is_dir() {
                pending.push(relative);
            }
        }
    }
    None
}
