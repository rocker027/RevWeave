use super::*;
use gitcomet_core::services::{BranchWorktreeCleanup, WorktreeBranchDeletion};

fn held_worktree(root: &Path) -> (PathBuf, PathBuf, BranchWorktreeCleanup) {
    let (work, remote) = setup(root);
    let cleanup = add_held_worktree(&work, root.join("linked"));
    (work, remote, cleanup)
}

fn add_held_worktree(work: &Path, path: PathBuf) -> BranchWorktreeCleanup {
    run_git(work, &["worktree", "add", path.to_str().unwrap(), "local"]);
    BranchWorktreeCleanup {
        path,
        local: "local".into(),
        expected_local: tip(work, "refs/heads/local"),
        branches: WorktreeBranchDeletion::LocalAndRemote {
            upstream: Upstream {
                remote: "origin".into(),
                branch: "remote".into(),
            },
            expected_remote: tip(work, "refs/remotes/origin/remote"),
        },
    }
}

fn held_bare_worktree(root: &Path) -> (PathBuf, PathBuf, BranchWorktreeCleanup) {
    let (work, remote) = setup(root);
    let bare = root.join("source.git");
    run_git(
        &work,
        &[
            "clone",
            "--bare",
            &git_remote_url(&work),
            bare.to_str().unwrap(),
        ],
    );
    run_git(&bare, &["remote", "remove", "origin"]);
    run_git(
        &bare,
        &["remote", "add", "origin", &git_remote_url(&remote)],
    );
    run_git(&bare, &["fetch", "origin"]);
    let cleanup = add_held_worktree(&bare, root.join("linked"));
    (bare, remote, cleanup)
}

#[test]
fn cleanup_branch_worktree_removes_only_the_confirmed_targets() {
    let _guard = remote_management_test_lock();
    for (keep_local, keep_remote) in [(true, true), (false, true), (false, false)] {
        let dir = tempfile::tempdir().unwrap();
        let (work, remote, mut cleanup) = held_worktree(dir.path());
        if keep_local {
            cleanup.branches = WorktreeBranchDeletion::Keep;
            // Unmerged commits are safe when the branch is retained.
            run_git(
                &cleanup.path,
                &["commit", "--allow-empty", "-m", "unmerged"],
            );
            cleanup.expected_local = tip(&work, "local");
        } else if keep_remote {
            cleanup.branches = WorktreeBranchDeletion::Local;
        }
        GixBackend
            .open(&work)
            .unwrap()
            .cleanup_branch_worktree(&cleanup)
            .unwrap();
        assert!(!cleanup.path.exists());
        assert_eq!(local_exists(&work), keep_local);
        assert_eq!(remote_exists(&remote), keep_remote);
    }
}

#[test]
fn cleanup_branch_worktree_can_keep_branches_from_an_unborn_head() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, mut cleanup) = held_worktree(dir.path());
    run_git(&work, &["checkout", "--orphan", "unborn"]);
    assert!(!run_git_status(&work, &["rev-parse", "--verify", "HEAD"]).success());
    let opened = GixBackend.open(&work).unwrap();
    assert!(opened.cleanup_branch_worktree(&cleanup).is_err());
    assert!(cleanup.path.exists() && local_exists(&work) && remote_exists(&remote));
    cleanup.branches = WorktreeBranchDeletion::Keep;
    opened.cleanup_branch_worktree(&cleanup).unwrap();
    assert!(!cleanup.path.exists());
    assert_eq!(tip(&work, "refs/heads/local"), cleanup.expected_local);
    assert!(remote_exists(&remote));
}

#[test]
fn cleanup_branch_worktree_from_bare_source_preserves_its_head() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (bare, remote, mut cleanup) = held_bare_worktree(dir.path());
    let opened = GixBackend.open(&bare).unwrap();
    let original = run_git_capture(&bare, &["symbolic-ref", "HEAD"]);
    assert!(
        opened
            .cleanup_branch_worktree(&BranchWorktreeCleanup {
                path: bare.clone(),
                branches: WorktreeBranchDeletion::Keep,
                ..cleanup.clone()
            })
            .is_err()
    );
    run_git(&bare, &["symbolic-ref", "HEAD", "refs/heads/local"]);
    for branches in [cleanup.branches.clone(), WorktreeBranchDeletion::Local] {
        cleanup.branches = branches;
        let error = opened.cleanup_branch_worktree(&cleanup).unwrap_err();
        assert!(
            error.to_string().contains("bare repository's HEAD"),
            "{error}"
        );
        assert!(cleanup.path.exists() && local_exists(&bare) && remote_exists(&remote));
    }
    cleanup.branches = WorktreeBranchDeletion::Keep;
    opened.cleanup_branch_worktree(&cleanup).unwrap();
    assert!(!cleanup.path.exists() && local_exists(&bare) && remote_exists(&remote));
    run_git(&bare, &["symbolic-ref", "HEAD", original.trim()]);
    cleanup = add_held_worktree(&bare, cleanup.path);
    cleanup.branches = WorktreeBranchDeletion::Local;
    opened.cleanup_branch_worktree(&cleanup).unwrap();
    assert!(!cleanup.path.exists() && !local_exists(&bare) && remote_exists(&remote));
    run_git(&bare, &["branch", "local", "HEAD"]);
    cleanup = add_held_worktree(&bare, cleanup.path);
    opened.cleanup_branch_worktree(&cleanup).unwrap();
    assert!(!cleanup.path.exists() && !local_exists(&bare) && !remote_exists(&remote));
    assert_eq!(run_git_capture(&bare, &["symbolic-ref", "HEAD"]), original);
}

#[cfg(unix)]
#[test]
fn cleanup_branch_worktree_rechecks_bare_head_after_remote_deletion() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (bare, remote, cleanup) = held_bare_worktree(dir.path());
    let hook = bare.join("hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\ngit symbolic-ref HEAD refs/heads/local\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let error = GixBackend
        .open(&bare)
        .unwrap()
        .cleanup_branch_worktree(&cleanup)
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::WorktreeCleanupPartial(_)));
    assert!(
        error.to_string().contains("bare repository's HEAD"),
        "{error}"
    );
    assert!(!cleanup.path.exists() && local_exists(&bare) && !remote_exists(&remote));
    assert_eq!(tip(&bare, "HEAD"), cleanup.expected_local);
}

#[test]
fn cleanup_branch_worktree_from_sibling_protects_bare_owner_head() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (bare, remote, mut cleanup) = held_bare_worktree(dir.path());
    let sibling = dir.path().join("sibling");
    run_git(
        &bare,
        &[
            "worktree",
            "add",
            "-b",
            "sibling",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    let opened = GixBackend.open(&sibling).unwrap();
    run_git(&bare, &["symbolic-ref", "HEAD", "refs/heads/local"]);
    for branches in [cleanup.branches.clone(), WorktreeBranchDeletion::Local] {
        cleanup.branches = branches;
        let error = opened.cleanup_branch_worktree(&cleanup).unwrap_err();
        assert!(
            error.to_string().contains("bare repository's HEAD"),
            "{error}"
        );
        assert!(cleanup.path.exists() && local_exists(&bare) && remote_exists(&remote));
    }
    cleanup.branches = WorktreeBranchDeletion::Keep;
    opened.cleanup_branch_worktree(&cleanup).unwrap();
    assert!(!cleanup.path.exists() && sibling.exists() && remote_exists(&remote));
    assert_eq!(tip(&bare, "HEAD"), cleanup.expected_local);
}

#[test]
fn cleanup_branch_worktree_rechecks_path_branch_tip_and_clean_state_before_removing() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, cleanup) = held_worktree(dir.path());
    let opened = GixBackend.open(&work).unwrap();
    let refuse = |request: &BranchWorktreeCleanup| {
        let error = opened.cleanup_branch_worktree(request).unwrap_err();
        assert!(
            !matches!(error.kind(), ErrorKind::WorktreeCleanupPartial(_)),
            "{error}"
        );
        assert!(cleanup.path.join("file").exists());
        assert!(local_exists(&work) && remote_exists(&remote));
    };
    assert!(
        GixBackend
            .open(&cleanup.path)
            .unwrap()
            .cleanup_branch_worktree(&cleanup)
            .is_err()
    );
    let primary = BranchWorktreeCleanup {
        path: work.clone(),
        local: run_git_capture(&work, &["branch", "--show-current"])
            .trim()
            .into(),
        ..cleanup.clone()
    };
    assert!(
        GixBackend
            .open(&cleanup.path)
            .unwrap()
            .cleanup_branch_worktree(&primary)
            .is_err()
    );
    assert!(work.join("file").exists());

    let another = dir.path().join("second");
    run_git(
        &work,
        &[
            "worktree",
            "add",
            "--force",
            another.to_str().unwrap(),
            "local",
        ],
    );
    refuse(&cleanup);
    run_git(&work, &["worktree", "remove", another.to_str().unwrap()]);
    run_git(&cleanup.path, &["checkout", "-b", "replacement"]);
    refuse(&cleanup);
    run_git(&cleanup.path, &["checkout", "local"]);
    fs::write(cleanup.path.join("untracked"), "keep").unwrap();
    refuse(&cleanup);
    fs::remove_file(cleanup.path.join("untracked")).unwrap();
    fs::write(work.join(".git/info/exclude"), "ignored\n").unwrap();
    fs::write(cleanup.path.join("ignored"), "keep").unwrap();
    refuse(&cleanup);
    assert_eq!(fs::read(cleanup.path.join("ignored")).unwrap(), b"keep");
    fs::remove_file(cleanup.path.join("ignored")).unwrap();
    run_git(&cleanup.path, &["commit", "--allow-empty", "-m", "new tip"]);
    refuse(&BranchWorktreeCleanup {
        branches: WorktreeBranchDeletion::Keep,
        ..cleanup.clone()
    });
    refuse(&BranchWorktreeCleanup {
        expected_local: tip(&work, "local"),
        ..cleanup.clone()
    });
}

#[test]
fn cleanup_branch_worktree_keeps_worktree_if_reviewed_remote_tracking_ref_changes() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, cleanup) = held_worktree(dir.path());
    run_git(&work, &["commit", "--allow-empty", "-m", "new tip"]);
    run_git(&work, &["push", "origin", "HEAD:remote"]);
    let error = GixBackend
        .open(&work)
        .unwrap()
        .cleanup_branch_worktree(&cleanup)
        .unwrap_err();
    assert!(!matches!(
        error.kind(),
        ErrorKind::WorktreeCleanupPartial(_)
    ));
    assert!(cleanup.path.exists() && local_exists(&work) && remote_exists(&remote));
}

#[test]
fn cleanup_branch_worktree_reports_partial_result_after_remote_rejection() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, cleanup) = held_worktree(dir.path());
    run_git(&remote, &["config", "receive.denyDeletes", "true"]);
    let error = GixBackend
        .open(&work)
        .unwrap()
        .cleanup_branch_worktree(&cleanup)
        .unwrap_err();
    let ErrorKind::WorktreeCleanupPartial(message) = error.kind() else {
        panic!("{error}");
    };
    assert!(
        message.contains("was removed") && message.contains("origin/remote"),
        "{message}"
    );
    assert!(!cleanup.path.exists() && local_exists(&work) && remote_exists(&remote));
    run_git(&remote, &["config", "receive.denyDeletes", "false"]);
    assert!(
        GixBackend
            .open(&work)
            .unwrap()
            .cleanup_branch_worktree(&cleanup)
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
}
