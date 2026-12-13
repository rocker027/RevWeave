//! Read-only Git merge projections. All synthesized trees, blobs and commits
//! live in a private bare repository, never in the checkout being inspected.

use super::comparison::quoted_alternate;
use super::worktree_finish::parse_merge_tree_conflict_paths;
use super::{GixRepo, object_id_from_commit_id};
use crate::refs::files::TemporaryRepository;
use crate::util::{
    GitOutput, git_command_failed_error, git_workdir_cmd_for, run_git_preview_output,
};
use gitcomet_core::domain::CommitId;
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::services::{CancellationToken, Result};
use gitcomet_core::worktree_finish::{MergePrediction, TreeId};
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub(super) struct MergeSandbox {
    dir: TemporaryRepository,
    alternate: OsString,
    kind: gix::hash::Kind,
}

fn unsupported(reason: &'static str) -> Error {
    Error::new(ErrorKind::Unsupported(reason))
}

impl MergeSandbox {
    fn new(origin: &GixRepo, cancel: &CancellationToken) -> Result<Self> {
        cancel.check_cancelled()?;
        // Refuse a known mismatch rather than silently predicting Git's built-in
        // text merge. The commands below never read the original config, even
        // if someone installs a driver after this check.
        let mut config = origin.git_workdir_cmd();
        config.args([
            "config",
            "--name-only",
            "--get-regexp",
            r"^merge\..*\.driver$|^merge\.default$",
        ]);
        let output = run_git_preview_output(config, "git config merge drivers", cancel)?;
        match output.status.code() {
            Some(1) if output.stderr.is_empty() => {}
            Some(0) => {
                return Err(unsupported(
                    "Merge previews cannot run custom merge drivers.",
                ));
            }
            _ => return Err(git_command_failed_error("git config merge drivers", output)),
        }
        let repo = origin.repo();
        let kind = repo.object_hash();
        let alternate = quoted_alternate(&repo.objects.store_ref().path().canonicalize()?)?;
        let dir = TemporaryRepository::new(kind)?;
        let shallow = repo
            .shallow_file()
            .map_err(|_| unsupported("Cannot check shallow history."))?;
        if shallow.try_exists()? {
            let metadata = shallow.symlink_metadata()?;
            if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
                return Err(unsupported("Cannot verify the shallow history boundary."));
            }
            let data = fs::read(shallow)?;
            if data
                .split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .any(|line| !gix::ObjectId::from_hex(line).is_ok_and(|id| id.kind() == kind))
            {
                return Err(unsupported("Invalid shallow history boundary."));
            }
            fs::write(dir.path().join("shallow"), data)?;
        }
        Ok(Self {
            dir,
            alternate,
            kind,
        })
    }

    pub(super) fn at_head(origin: &GixRepo, cancel: &CancellationToken) -> Result<Self> {
        let sandbox = Self::new(origin, cancel)?;
        let head = origin
            .head_commit_id_impl()?
            .ok_or_else(|| unsupported("Missing target HEAD."))?;
        sandbox.check_commit(&head, cancel)?;
        // Keep the literal HEAD spelling used for file/directory conflict names.
        sandbox.set_attribute_source(&head)?;
        Ok(sandbox)
    }

    fn set_attribute_source(&self, target: &CommitId) -> Result<()> {
        // A bare repository has no checked-out .gitattributes. Project the
        // current target, including attributes from previous virtual merges.
        let id = object_id_from_commit_id(target, self.kind)
            .ok_or_else(|| unsupported("Invalid projected target commit."))?;
        self.dir.set_detached_head(id)
    }

    fn merge(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancel: &CancellationToken,
    ) -> Result<(TreeId, Option<Vec<PathBuf>>)> {
        self.set_attribute_source(target)?;
        merge_tree(self.command(), target.as_ref(), source, cancel)
    }

    pub(super) fn command(&self) -> Command {
        let path = self.dir.path();
        let mut cmd = git_workdir_cmd_for(path);
        // This includes GIT_CONFIG_PARAMETERS, repository/namespace overrides,
        // alternate object stores, replace refs, attributes and tracing.
        for (name, _) in std::env::vars_os() {
            if name
                .to_string_lossy()
                .get(..4)
                .is_some_and(|s| s.eq_ignore_ascii_case("GIT_"))
            {
                cmd.env_remove(name);
            }
        }
        cmd.env("GIT_DIR", path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", path.join("empty-global"))
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_ATTR_SOURCE", "HEAD")
            .env("HOME", path)
            .env("XDG_CONFIG_HOME", path)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternate)
            .args([
                "--no-pager",
                "-c",
                "core.hooksPath=unused-hooks",
                "-c",
                "commit.gpgSign=false",
            ]);
        cmd
    }

    fn run(&self, args: &[&str], label: &str, cancel: &CancellationToken) -> Result<GitOutput> {
        cancel.check_cancelled()?;
        let mut cmd = self.command();
        cmd.args(args);
        let output = run_git_preview_output(cmd, label, cancel)?;
        if !output.status.success() {
            return Err(git_command_failed_error(label, output));
        }
        Ok(output)
    }

    fn check_commit(&self, id: &CommitId, cancel: &CancellationToken) -> Result<()> {
        if object_id_from_commit_id(id, self.kind).is_none() {
            return Err(unsupported("Merge previews require full commit IDs."));
        }
        let output = self.run(
            &["cat-file", "-t", id.as_ref()],
            "git cat-file preview commit",
            cancel,
        )?;
        if output.stdout.trim_ascii() != b"commit" {
            return Err(unsupported("A merge preview endpoint is not a commit."));
        }
        Ok(())
    }

    fn step(
        &self,
        tip: &mut CommitId,
        source: &CommitId,
        cancel: &CancellationToken,
    ) -> Result<MergePrediction> {
        self.check_commit(source, cancel)?;
        let range = format!("{tip}...{source}");
        let output = self.run(
            &["rev-list", "--left-right", "--count", &range, "--"],
            "git rev-list preview ancestors",
            cancel,
        )?;
        let counts = std::str::from_utf8(output.stdout.trim_ascii())
            .ok()
            .and_then(|s| s.split_once('\t'))
            .and_then(|(l, r)| Some((l.parse::<u64>().ok()?, r.parse::<u64>().ok()?)))
            .ok_or_else(|| unsupported("Cannot determine merge ancestry."))?;
        if counts.1 == 0 {
            return Ok(MergePrediction::AlreadyIncluded);
        }
        if counts.0 == 0 {
            *tip = source.clone();
            return Ok(MergePrediction::FastForward);
        }
        let (tree, conflicts) = self.merge(tip, source, cancel)?;
        if let Some(paths) = conflicts {
            return Ok(MergePrediction::Conflict(paths));
        }

        // Both parents matter for subsequent ancestry and merge-base checks.
        let output = self.run(
            &[
                "-c",
                "user.name=Merge Preview",
                "-c",
                "user.email=preview@invalid.example",
                "commit-tree",
                tree.as_ref(),
                "-p",
                tip.as_ref(),
                "-p",
                source.as_ref(),
                "-m",
                "Temporary merge preview",
            ],
            "git commit-tree preview",
            cancel,
        )?;
        let id = gix::ObjectId::from_hex(output.stdout.trim_ascii())
            .map_err(|_| unsupported("Invalid projected merge commit."))?;
        if id.kind() != self.kind {
            return Err(unsupported("Unexpected merge object format."));
        }
        *tip = CommitId(super::oid_to_arc_str(&id));
        Ok(MergePrediction::MergeCommit)
    }
}

impl GixRepo {
    pub(super) fn merge_sequence_preview_impl(
        &self,
        target: &CommitId,
        sources: &[CommitId],
        cancel: &CancellationToken,
    ) -> Result<Vec<MergePrediction>> {
        cancel.check_cancelled()?;
        if sources.is_empty() {
            return Ok(Vec::new());
        }
        let scratch = MergeSandbox::new(self, cancel)?;
        scratch.check_commit(target, cancel)?;
        let mut tip = target.clone();
        let mut steps = Vec::with_capacity(sources.len());
        for source in sources {
            let step = scratch.step(&mut tip, source, cancel);
            cancel.check_cancelled()?;
            let step = step.unwrap_or_else(|err| MergePrediction::Unknown(err.to_string()));
            let stop = matches!(
                step,
                MergePrediction::Conflict(_) | MergePrediction::Unknown(_)
            );
            steps.push(step);
            if stop {
                steps.resize(sources.len(), MergePrediction::NotRun);
                break;
            }
        }
        Ok(steps)
    }

    pub(super) fn merge_tree_result(
        &self,
        target: &CommitId,
        source: &CommitId,
        cancel: &CancellationToken,
    ) -> Result<(TreeId, Option<Vec<PathBuf>>)> {
        let scratch = MergeSandbox::new(self, cancel)?;
        scratch.check_commit(target, cancel)?;
        scratch.check_commit(source, cancel)?;
        scratch.merge(target, source, cancel)
    }
}

pub(super) fn merge_tree(
    mut cmd: Command,
    target: &str,
    source: &CommitId,
    cancel: &CancellationToken,
) -> Result<(TreeId, Option<Vec<PathBuf>>)> {
    cmd.args([
        "merge-tree",
        "--write-tree",
        "-z",
        "--name-only",
        target,
        source.as_ref(),
    ]);
    let output = run_git_preview_output(cmd, "git merge-tree --write-tree", cancel)?;
    let conflicts = match output.status.code() {
        Some(0) => None,
        Some(1) => Some(parse_merge_tree_conflict_paths(&output.stdout)?),
        _ => {
            return Err(git_command_failed_error(
                "git merge-tree --write-tree",
                output,
            ));
        }
    };
    let first = output.stdout.split(|b| *b == 0).next().unwrap_or_default();
    let tree =
        gix::ObjectId::from_hex(first).map_err(|_| unsupported("Invalid projected merge tree."))?;
    Ok((TreeId::from(tree.to_string()), conflicts))
}
