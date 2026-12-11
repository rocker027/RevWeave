//! Read-only status for the visible worktree workspace.
use crate::worktree_identity::registered_git_dir;
use gitcomet_core::domain::{UpstreamDivergence, Worktree};
use gitcomet_core::process::{git_command, output_with_stdout_limit};
use gitcomet_core::services::CancellationToken;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct WorktreeStatus {
    pub(super) available: bool,
    /// Number of changed entries, including individual untracked files.
    pub(super) dirty: Option<usize>,
    pub(super) divergence: Option<UpstreamDivergence>,
}

pub(super) fn read(
    common_dir: Option<&Path>,
    worktrees: &[Worktree],
    cancellation: &CancellationToken,
) -> HashMap<PathBuf, WorktreeStatus> {
    // Git lists the primary checkout first, even when called from a linked one.
    let base = worktrees.first().and_then(commit);
    let mut statuses = HashMap::with_capacity(worktrees.len());
    for worktree in worktrees {
        if cancellation.is_cancelled() {
            break;
        }
        let mut status = WorktreeStatus::default();
        if let Some(common) = common_dir
            && let Some(git_dir) = registered_git_dir(common, worktree)
        {
            status.available = true;
            if !worktree.bare {
                status.dirty = dirty_count(&worktree.path, &git_dir, cancellation);
            }
            if let Some((base, head)) = base.zip(commit(worktree)) {
                status.divergence = if base == head {
                    Some(UpstreamDivergence::default())
                } else {
                    divergence(common, base, head, cancellation)
                };
            }
            // The path can be replaced while a slow status command is running.
            if registered_git_dir(common, worktree).as_ref() != Some(&git_dir) {
                status = WorktreeStatus::default();
            }
        }
        statuses.insert(worktree.path.clone(), status);
    }
    statuses
}

fn commit(worktree: &Worktree) -> Option<&str> {
    let head = worktree.head.as_ref()?;
    let id = head.as_ref();
    (!worktree.bare
        && !head.is_uncommitted()
        && matches!(id.len(), 40 | 64)
        && id.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(id)
}

fn read_command(path: &Path) -> Command {
    let mut command = git_command();
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--no-optional-locks",
            "-c",
            "credential.interactive=false",
            "-C",
        ])
        .arg(path);
    command
}

fn read_output(
    command: Command,
    limit: usize,
    cancellation: &CancellationToken,
) -> Option<Vec<u8>> {
    // Reserve one extra byte so a large result is never parsed as a complete one.
    let output =
        output_with_stdout_limit(command, Duration::from_secs(15), cancellation, limit + 1).ok()?;
    (output.status.success() && output.stdout.len() <= limit).then_some(output.stdout)
}

fn dirty_count(path: &Path, git_dir: &Path, cancellation: &CancellationToken) -> Option<usize> {
    let mut command = read_command(path);
    command.arg("--git-dir").arg(git_dir);
    command.args([
        "--work-tree=.",
        "status",
        "--porcelain=v2",
        "-z",
        "--no-branch",
        "--untracked-files=all",
        "--ignore-submodules=none",
        "--renames",
    ]);
    let output = read_output(command, 8 * 1024 * 1024, cancellation)?;
    changed_entries(&output)
}

fn changed_entries(output: &[u8]) -> Option<usize> {
    let mut records = output.split_inclusive(|&byte| byte == 0);
    let mut count = 0;
    while let Some(record) = records.next() {
        let record = record.strip_suffix(b"\0")?;
        match record.first()? {
            b'1' | b'u' | b'?' => {}
            b'2' => {
                // Git follows a rename/copy entry with its unadorned original path.
                records.next()?.strip_suffix(b"\0")?;
            }
            b'#' | b'!' => continue,
            _ => return None,
        }
        count += 1;
    }
    Some(count)
}

fn divergence(
    common_dir: &Path,
    base: &str,
    head: &str,
    cancellation: &CancellationToken,
) -> Option<UpstreamDivergence> {
    let mut command = read_command(common_dir);
    command
        .args(["--git-dir=.", "rev-list", "--left-right", "--count"])
        .arg(format!("{base}...{head}"))
        .arg("--");
    let output = read_output(command, 128, cancellation)?;
    let mut counts = std::str::from_utf8(&output).ok()?.split_ascii_whitespace();
    let behind = counts.next()?.parse().ok()?;
    let ahead = counts.next()?.parse().ok()?;
    counts
        .next()
        .is_none()
        .then_some(UpstreamDivergence { ahead, behind })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::git;
    use gitcomet_core::domain::CommitId;
    use gitcomet_core::test_support::git_fixture::append_config;
    use std::fs;

    fn checkout(path: &Path) -> Worktree {
        let head = String::from_utf8(git(path, &["rev-parse", "HEAD"])).unwrap();
        Worktree {
            path: path.to_owned(),
            bare: false,
            head: Some(CommitId(head.trim().into())),
            branch: None,
            detached: false,
        }
    }

    #[test]
    fn worktree_workspace_reads_unopened_checkouts_relative_to_primary() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary");
        let linked = dir.path().join("linked checkout");
        fs::create_dir(&primary).unwrap();
        git(&primary, &["init", "-q", "-b", "trunk"]);
        append_config(
            &primary,
            &[
                ("user.name", "Test"),
                ("user.email", "test@example.invalid"),
                ("core.hooksPath", "unused-hooks"),
            ],
        );
        fs::write(primary.join("mixed"), b"base\n").unwrap();
        fs::write(primary.join("old name"), b"rename\n").unwrap();
        git(&primary, &["add", "."]);
        git(&primary, &["commit", "-qm", "base"]);
        git(
            &primary,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        );
        git(&primary, &["commit", "-qm", "primary", "--allow-empty"]);
        for message in ["linked one", "linked two"] {
            git(&linked, &["commit", "-qm", message, "--allow-empty"]);
        }
        fs::write(linked.join("mixed"), b"staged\n").unwrap();
        git(&linked, &["add", "mixed"]);
        fs::write(linked.join("mixed"), b"dirty\n").unwrap();
        git(&linked, &["mv", "old name", "new name"]);
        fs::create_dir(linked.join("untracked")).unwrap();
        fs::write(linked.join("untracked/one"), b"").unwrap();
        fs::write(linked.join("untracked/two"), b"").unwrap();

        let rows = [checkout(&primary), checkout(&linked)];
        let token = CancellationToken::new();
        let common = primary.join(".git");
        let statuses = read(Some(&common), &rows, &token);
        assert_eq!(statuses[&primary].dirty, Some(0));
        assert_eq!(statuses[&linked].dirty, Some(4));
        assert_eq!(
            statuses[&linked].divergence,
            Some(UpstreamDivergence {
                ahead: 2,
                behind: 1
            })
        );
        fs::remove_file(linked.join("untracked/two")).unwrap();
        assert_eq!(read(Some(&common), &rows, &token)[&linked].dirty, Some(3));
        // The old registration remains visible in Git's porcelain list.
        fs::rename(&linked, dir.path().join("moved")).unwrap();
        fs::create_dir(&linked).unwrap();
        git(&linked, &["init", "-q"]);
        fs::write(linked.join("foreign change"), b"").unwrap();
        assert!(!crate::worktree_identity::is_registered_worktree(
            &common, &rows[1]
        ));
        assert_eq!(
            read(Some(&common), &rows, &token)[&linked],
            WorktreeStatus::default()
        );
        token.cancel();
        assert!(read(Some(&common), &rows, &token).is_empty());
    }

    #[test]
    fn worktree_workspace_preserves_unknown_status_and_missing_primary_head() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q"]);
        let unborn = Worktree {
            path: path.to_owned(),
            bare: false,
            head: Some(CommitId("0".repeat(40).into())),
            branch: Some("trunk".to_owned()),
            detached: false,
        };
        let missing = Worktree {
            path: path.join("stale"),
            ..unborn.clone()
        };
        // This stale registration still has a directory inside a valid repository.
        fs::create_dir(&missing.path).unwrap();
        let bare = Worktree {
            path: path.join("bare"),
            bare: true,
            ..unborn.clone()
        };
        let statuses = read(
            Some(&path.join(".git")),
            &[unborn, missing.clone(), bare.clone()],
            &CancellationToken::new(),
        );
        assert_eq!(
            statuses[path],
            WorktreeStatus {
                available: true,
                dirty: Some(0),
                divergence: None
            }
        );
        assert_eq!(statuses[&missing.path], WorktreeStatus::default());
        assert_eq!(statuses[&bare.path], WorktreeStatus::default());
    }

    #[test]
    fn worktree_workspace_accepts_bare_primary_and_its_linked_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("store.git");
        let linked = dir.path().join("linked");
        fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "--bare", "--initial-branch=trunk"]);
        git(
            &bare,
            &[
                "worktree",
                "add",
                "--orphan",
                "-b",
                "topic",
                linked.to_str().unwrap(),
            ],
        );
        fs::write(linked.join("new"), b"").unwrap();
        let primary = Worktree {
            path: bare.clone(),
            bare: true,
            branch: None,
            head: None,
            detached: false,
        };
        let tree = Worktree {
            path: linked.clone(),
            bare: false,
            branch: Some("topic".to_owned()),
            ..primary.clone()
        };
        let statuses = read(Some(&bare), &[primary, tree], &CancellationToken::new());
        assert!(statuses[&bare].available);
        assert_eq!(statuses[&bare].dirty, None);
        assert_eq!(
            statuses[&linked],
            WorktreeStatus {
                available: true,
                dirty: Some(1),
                divergence: None
            }
        );
    }

    #[test]
    fn worktree_workspace_counts_binary_paths_and_rejects_incomplete_status() {
        assert_eq!(
            changed_entries(b"2 R. ... new\npath\0? src\xff\0? x\0"),
            Some(2)
        );
        assert_eq!(changed_entries(b"2 R. ... new\0"), None);
        assert_eq!(changed_entries(b"? unterminated"), None);
    }
}
