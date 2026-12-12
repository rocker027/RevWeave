//! Read-only status for the visible worktree workspace.
use crate::worktree_identity::registered_git_dir;
use gitcomet_core::domain::{UpstreamDivergence, Worktree};
use gitcomet_core::process::{git_command, output_with_stdout_limit};
use gitcomet_core::services::CancellationToken;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct WorktreeStatus {
    pub(super) available: bool,
    /// Number of changed entries, including individual untracked files.
    pub(super) dirty: Option<usize>,
    pub(super) divergence: Option<UpstreamDivergence>,
    pub(super) conflicts: Option<usize>,
    pub(super) recent: Vec<(String, String)>,
}

pub(super) fn read(
    common_dir: Option<&Path>,
    worktrees: &[Worktree],
    current: &Path,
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
                if let Some((dirty, conflicts)) =
                    dirty_counts(&worktree.path, &git_dir, cancellation)
                {
                    status.dirty = Some(dirty);
                    status.conflicts = Some(conflicts);
                }
            }
            if let Some((base, head)) = base.zip(commit(worktree)) {
                status.divergence = if base == head {
                    Some(UpstreamDivergence::default())
                } else {
                    divergence(common, base, head, cancellation)
                };
            }
            if worktree.path == current
                && let Some(head) = commit(worktree)
            {
                status.recent = recent_commits(common, head, cancellation).unwrap_or_default();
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
    (!worktree.bare && !head.is_uncommitted() && valid_oid(id)).then_some(id)
}

fn valid_oid(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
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

fn dirty_counts(
    path: &Path,
    git_dir: &Path,
    cancellation: &CancellationToken,
) -> Option<(usize, usize)> {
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

fn changed_entries(output: &[u8]) -> Option<(usize, usize)> {
    let mut records = output.split_inclusive(|&byte| byte == 0);
    let mut count = 0;
    let mut conflicts = 0;
    while let Some(record) = records.next() {
        let record = record.strip_suffix(b"\0")?;
        match record.first()? {
            b'1' | b'?' => {}
            b'u' => conflicts += 1,
            b'2' => {
                // Git follows a rename/copy entry with its unadorned original path.
                records.next()?.strip_suffix(b"\0")?;
            }
            b'#' | b'!' => continue,
            _ => return None,
        }
        count += 1;
    }
    Some((count, conflicts))
}

/// Only the current checkout needs a recent-history preview.
fn recent_commits(
    common_dir: &Path,
    head: &str,
    cancellation: &CancellationToken,
) -> Option<Vec<(String, String)>> {
    commit_subjects(common_dir, head, 3, cancellation)
}

pub(super) const INCOMING_LIMIT: usize = 8;

/// Use the same immutable tips as the divergence count, even if a ref moves during the read.
pub(super) fn incoming_commits(
    preview: &gitcomet_core::worktree_sync::WorktreeSyncPreview,
    cancellation: &CancellationToken,
) -> Option<Vec<(String, String)>> {
    if preview.behind == 0 {
        return Some(Vec::new());
    }
    let (head, base) = (preview.head.as_ref(), preview.base_head.as_ref());
    if !valid_oid(head) || !valid_oid(base) || head.len() != base.len() {
        return None;
    }
    let commits = commit_subjects(
        &preview.common_dir,
        &format!("{head}..{base}"),
        INCOMING_LIMIT,
        cancellation,
    )?;
    (commits.len() == preview.behind.min(INCOMING_LIMIT)).then_some(commits)
}

fn commit_subjects(
    common_dir: &Path,
    revisions: &str,
    limit: usize,
    cancellation: &CancellationToken,
) -> Option<Vec<(String, String)>> {
    let mut command = read_command(common_dir);
    command
        .args(["--git-dir=.", "log", "--no-show-signature", "--no-color"])
        .arg(format!("--max-count={limit}"))
        .arg("--format=%H%x00%s%x00")
        .arg(revisions)
        .arg("--");
    let output = read_output(command, 1024 * 1024, cancellation)?;
    parse_recent_commits(&output)
}

fn parse_recent_commits(output: &[u8]) -> Option<Vec<(String, String)>> {
    let mut records = output.split_inclusive(|&byte| byte == 0);
    let mut recent = Vec::new();
    while let Some(head) = records.next() {
        if head.iter().all(u8::is_ascii_whitespace) {
            return Some(recent);
        }
        let head = std::str::from_utf8(head.strip_suffix(b"\0")?).ok()?.trim();
        if !valid_oid(head) {
            return None;
        }
        let subject = String::from_utf8_lossy(records.next()?.strip_suffix(b"\0")?)
            .chars()
            .take(512)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        // Abbreviate only when rendering. Navigation must never resolve a prefix.
        recent.push((head.to_owned(), subject));
    }
    Some(recent)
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
        let statuses = read(Some(&common), &rows, &linked, &token);
        assert_eq!(statuses[&primary].dirty, Some(0));
        assert_eq!(statuses[&linked].dirty, Some(4));
        assert_eq!(statuses[&linked].conflicts, Some(0));
        assert_eq!(
            statuses[&linked]
                .recent
                .iter()
                .map(|(_, subject)| subject.as_str())
                .collect::<Vec<_>>(),
            vec!["linked two", "linked one", "base"]
        );
        assert!(statuses[&primary].recent.is_empty());
        assert_eq!(
            statuses[&linked].divergence,
            Some(UpstreamDivergence {
                ahead: 2,
                behind: 1
            })
        );
        fs::remove_file(linked.join("untracked/two")).unwrap();
        assert_eq!(
            read(Some(&common), &rows, &linked, &token)[&linked].dirty,
            Some(3)
        );
        // The old registration remains visible in Git's porcelain list.
        fs::rename(&linked, dir.path().join("moved")).unwrap();
        fs::create_dir(&linked).unwrap();
        git(&linked, &["init", "-q"]);
        fs::write(linked.join("foreign change"), b"").unwrap();
        assert!(!crate::worktree_identity::is_registered_worktree(
            &common, &rows[1]
        ));
        assert_eq!(
            read(Some(&common), &rows, &linked, &token)[&linked],
            WorktreeStatus::default()
        );
        token.cancel();
        assert!(read(Some(&common), &rows, &linked, &token).is_empty());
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
            path,
            &CancellationToken::new(),
        );
        assert_eq!(
            statuses[path],
            WorktreeStatus {
                available: true,
                dirty: Some(0),
                divergence: None,
                conflicts: Some(0),
                recent: Vec::new(),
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
        let statuses = read(
            Some(&bare),
            &[primary, tree],
            &linked,
            &CancellationToken::new(),
        );
        assert!(statuses[&bare].available);
        assert_eq!(statuses[&bare].dirty, None);
        assert_eq!(
            statuses[&linked],
            WorktreeStatus {
                available: true,
                dirty: Some(1),
                divergence: None,
                conflicts: Some(0),
                recent: Vec::new(),
            }
        );
    }

    #[test]
    fn worktree_workspace_reports_real_conflicts_and_current_history() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary");
        let linked = dir.path().join("topic");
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
        fs::write(primary.join("file"), b"base\n").unwrap();
        git(&primary, &["add", "."]);
        git(&primary, &["commit", "-qm", "base"]);
        git(
            &primary,
            &["worktree", "add", "-qb", "topic", linked.to_str().unwrap()],
        );
        for (path, content, message) in [
            (&primary, b"main\n".as_slice(), "main"),
            (&linked, b"topic\n".as_slice(), "topic"),
        ] {
            fs::write(path.join("file"), content).unwrap();
            git(path, &["commit", "-qam", message]);
        }
        let result = git_command()
            .arg("-C")
            .arg(&linked)
            .args(["merge", "--no-edit", "trunk"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        let rows = [checkout(&primary), checkout(&linked)];
        let statuses = read(
            Some(&primary.join(".git")),
            &rows,
            &linked,
            &CancellationToken::new(),
        );
        assert_eq!(statuses[&linked].dirty, Some(1));
        assert_eq!(statuses[&linked].conflicts, Some(1));
        assert_eq!(statuses[&linked].recent[0].1, "topic");
        assert_eq!(statuses[&linked].recent.len(), 2);
        assert!(statuses[&primary].recent.is_empty());
    }

    #[test]
    fn worktree_workspace_parses_history_and_conflicts_without_filename_ambiguity() {
        assert_eq!(
            changed_entries(b"u UU ... conflicted\nname\0? other\0"),
            Some((2, 1))
        );
        let head = "a".repeat(40);
        let output = format!("{head}\0subject\0\n{head}\0second\0\n");
        assert_eq!(
            parse_recent_commits(output.as_bytes()),
            Some(vec![
                (head.clone(), "subject".to_owned()),
                (head.clone(), "second".to_owned())
            ])
        );
        assert_eq!(parse_recent_commits(b"bad\0subject\0"), None);
        assert_eq!(parse_recent_commits(head.as_bytes()), None);
    }

    #[test]
    fn worktree_workspace_counts_binary_paths_and_rejects_incomplete_status() {
        assert_eq!(
            changed_entries(b"2 R. ... new\npath\0? src\xff\0? x\0"),
            Some((2, 0))
        );
        assert_eq!(changed_entries(b"2 R. ... new\0"), None);
        assert_eq!(changed_entries(b"? unterminated"), None);
    }
}
