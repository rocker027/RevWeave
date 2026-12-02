use super::*;

mod worktree_cleanup;

fn setup(root: &Path) -> (PathBuf, PathBuf) {
    let work = root.join("work");
    let remote = root.join("remote.git");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&remote).unwrap();
    run_git(&remote, &["init", "--bare"]);
    init_repo_with_user(&work);
    fs::write(work.join("file"), "base\n").unwrap();
    run_git(&work, &["add", "file"]);
    run_git(&work, &["commit", "-m", "base"]);
    run_git(&work, &["branch", "local"]);
    run_git(
        &work,
        &["remote", "add", "origin", &git_remote_url(&remote)],
    );
    run_git(&work, &["push", "-u", "origin", "local:remote"]);
    (work, remote)
}

fn tip(work: &Path, name: &str) -> gitcomet_core::domain::CommitId {
    gitcomet_core::domain::CommitId(run_git_capture(work, &["rev-parse", name]).trim().into())
}

fn local_exists(work: &Path) -> bool {
    run_git_status(work, &["show-ref", "--verify", "refs/heads/local"]).success()
}

fn remote_exists(remote: &Path) -> bool {
    run_git_status(remote, &["show-ref", "--verify", "refs/heads/remote"]).success()
}

#[test]
fn combined_delete_removes_exact_local_and_push_destination_refs() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    // Fetch and push destinations can differ. The lease must target the push destination.
    let fetch = dir.path().join("fetch.git");
    fs::create_dir_all(&fetch).unwrap();
    run_git(&fetch, &["init", "--bare"]);
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            &git_remote_url(&remote),
        ],
    );
    run_git(
        &work,
        &["remote", "set-url", "origin", &git_remote_url(&fetch)],
    );
    run_git(&work, &["tag", "remote"]);
    GixBackend
        .open(&work)
        .unwrap()
        .delete_local_and_remote_branch_with_output(
            "local",
            "origin",
            "remote",
            false,
            &tip(&work, "refs/heads/local"),
            &tip(&work, "refs/remotes/origin/remote"),
        )
        .unwrap();
    assert!(!local_exists(&work));
    assert!(!remote_exists(&remote));
    assert!(run_git_status(&work, &["show-ref", "--verify", "refs/tags/remote"]).success());
}

#[test]
fn combined_delete_refuses_unmerged_and_worktree_held_local_before_pushing() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let original = run_git_capture(&work, &["branch", "--show-current"]);
    run_git(&work, &["checkout", "local"]);
    fs::write(work.join("file"), "unmerged\n").unwrap();
    run_git(&work, &["commit", "-am", "unmerged"]);
    run_git(&work, &["push", "origin", "local:remote"]);
    run_git(&work, &["checkout", original.trim()]);
    let opened = GixBackend.open(&work).unwrap();
    let error = opened
        .delete_local_and_remote_branch_with_output(
            "local",
            "origin",
            "remote",
            false,
            &tip(&work, "refs/heads/local"),
            &tip(&work, "refs/remotes/origin/remote"),
        )
        .unwrap_err();
    assert!(error.to_string().contains("not fully merged into HEAD"));
    assert!(local_exists(&work) && remote_exists(&remote));
    run_git(&work, &["merge", "--ff-only", "local"]);
    let held = dir.path().join("held");
    run_git(&work, &["worktree", "add", held.to_str().unwrap(), "local"]);
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local",
                "origin",
                "remote",
                false,
                &tip(&work, "refs/heads/local"),
                &tip(&work, "refs/remotes/origin/remote")
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
}

#[test]
fn combined_delete_preserves_local_on_remote_rejection_or_stale_tracking_tip() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let opened = GixBackend.open(&work).unwrap();
    run_git(&remote, &["config", "receive.denyDeletes", "true"]);
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local",
                "origin",
                "remote",
                false,
                &tip(&work, "refs/heads/local"),
                &tip(&work, "refs/remotes/origin/remote")
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
    run_git(&remote, &["config", "receive.denyDeletes", "false"]);
    let old = run_git_capture(&work, &["rev-parse", "refs/remotes/origin/remote"]);
    fs::write(work.join("file"), "next\n").unwrap();
    run_git(&work, &["commit", "-am", "next"]);
    run_git(&work, &["push", "origin", "HEAD:remote"]);
    run_git(
        &work,
        &["update-ref", "refs/remotes/origin/remote", old.trim()],
    );
    let error = opened
        .delete_local_and_remote_branch_with_output(
            "local",
            "origin",
            "remote",
            false,
            &tip(&work, "refs/heads/local"),
            &tip(&work, "refs/remotes/origin/remote"),
        )
        .unwrap_err();
    assert!(error.to_string().contains("stale info"));
    assert!(local_exists(&work) && remote_exists(&remote));
}

#[cfg(unix)]
#[test]
fn combined_delete_reports_remote_success_and_preserves_a_concurrently_moved_local() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    fs::write(work.join("file"), "next\n").unwrap();
    run_git(&work, &["commit", "-am", "next"]);
    let next = run_git_capture(&work, &["rev-parse", "HEAD"]);
    let hook = work.join(".git/hooks/pre-push");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ngit update-ref refs/heads/local {}\n",
            next.trim()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let error = GixBackend
        .open(&work)
        .unwrap()
        .delete_local_and_remote_branch_with_output(
            "local",
            "origin",
            "remote",
            false,
            &tip(&work, "refs/heads/local"),
            &tip(&work, "refs/remotes/origin/remote"),
        )
        .unwrap_err();
    assert!(error.to_string().contains("was deleted"));
    assert!(local_exists(&work));
    assert!(!remote_exists(&remote));
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "refs/heads/local"]),
        next
    );
    assert!(
        GixBackend
            .open(&work)
            .unwrap()
            .delete_local_and_remote_branch_with_output(
                "local",
                "origin",
                "remote",
                false,
                &tip(&work, "HEAD"),
                &tip(&work, "HEAD")
            )
            .is_err()
    );
    assert!(local_exists(&work));
}

#[test]
fn combined_delete_refuses_multiple_push_urls_before_any_ref_changes() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    run_git(
        &work,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            &git_remote_url(&remote),
        ],
    );
    run_git(
        &work,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            &git_remote_url(&remote),
        ],
    );
    assert!(
        GixBackend
            .open(&work)
            .unwrap()
            .delete_local_and_remote_branch_with_output(
                "local",
                "origin",
                "remote",
                false,
                &tip(&work, "refs/heads/local"),
                &tip(&work, "refs/remotes/origin/remote")
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
}

#[test]
fn combined_delete_force_allows_reviewed_unmerged_refs_but_keeps_checkout_protection() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let original = run_git_capture(&work, &["branch", "--show-current"]);
    run_git(&work, &["checkout", "local"]);
    fs::write(work.join("file"), "unique\n").unwrap();
    run_git(&work, &["commit", "-am", "unique"]);
    run_git(&work, &["push", "origin", "local:remote"]);
    let local = tip(&work, "local");
    let tracked = tip(&work, "refs/remotes/origin/remote");
    let opened = GixBackend.open(&work).unwrap();
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local", "origin", "remote", true, &local, &tracked
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
    run_git(&work, &["checkout", original.trim()]);
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local", "origin", "remote", false, &local, &tracked
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
    opened
        .delete_local_and_remote_branch_with_output(
            "local", "origin", "remote", true, &local, &tracked,
        )
        .unwrap();
    assert!(!local_exists(&work) && !remote_exists(&remote));
}

#[test]
fn combined_delete_force_refuses_moved_reviewed_tips_and_symbolic_local() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let local = tip(&work, "local");
    let tracked = tip(&work, "refs/remotes/origin/remote");
    fs::write(work.join("file"), "next\n").unwrap();
    run_git(&work, &["commit", "-am", "next"]);
    let next = tip(&work, "HEAD");
    run_git(&work, &["update-ref", "refs/heads/local", next.as_ref()]);
    let opened = GixBackend.open(&work).unwrap();
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local", "origin", "remote", true, &local, &tracked
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
    run_git(&work, &["update-ref", "refs/heads/local", local.as_ref()]);
    run_git(&work, &["push", "origin", "HEAD:remote"]);
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local", "origin", "remote", true, &local, &tracked
            )
            .is_err()
    );
    assert!(local_exists(&work) && remote_exists(&remote));
    run_git(
        &work,
        &["symbolic-ref", "refs/heads/local", "refs/heads/retained"],
    );
    run_git(
        &work,
        &["update-ref", "refs/heads/retained", local.as_ref()],
    );
    assert!(
        opened
            .delete_local_and_remote_branch_with_output(
                "local", "origin", "remote", true, &local, &next
            )
            .is_err()
    );
    assert!(run_git_status(&work, &["show-ref", "--verify", "refs/heads/retained"]).success());
    assert!(remote_exists(&remote));
}

#[cfg(unix)]
#[test]
fn combined_delete_preserves_local_when_head_stops_retaining_deleted_remote() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let local = tip(&work, "local");
    fs::write(work.join("file"), "next\n").unwrap();
    run_git(&work, &["commit", "-am", "next"]);
    run_git(&work, &["push", "origin", "HEAD:remote"]);
    let expected_remote = tip(&work, "refs/remotes/origin/remote");
    let hook = work.join(".git/hooks/pre-push");
    fs::write(
        &hook,
        format!("#!/bin/sh\ngit reset --hard {}\n", local.as_ref()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let error = GixBackend
        .open(&work)
        .unwrap()
        .delete_local_and_remote_branch_with_output(
            "local",
            "origin",
            "remote",
            false,
            &local,
            &expected_remote,
        )
        .unwrap_err();
    assert!(local_exists(&work));
    assert!(!remote_exists(&remote));
    assert!(error.to_string().contains(expected_remote.as_ref()));
    assert!(error.to_string().contains("no longer contains"));
}
