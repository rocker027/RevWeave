//! Deleting several remote branches, each only while the remote still has it
//! at the commit the caller saw. The branch status view deletes remote-only
//! branches this way, so a branch someone pushed to since the last fetch is
//! never deleted from under them.

use super::*;
use gitcomet_core::domain::CommitId;

/// A work repository with `origin` holding `feat/a`, `feat/b` and `keep`,
/// none of them with a local branch, as the branch status view sees them.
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
    run_git(
        &work,
        &["remote", "add", "origin", &git_remote_url(&remote)],
    );
    run_git(&work, &["push", "origin", "HEAD:refs/heads/base"]);
    for branch in ["feat/a", "feat/b", "keep"] {
        run_git(
            &work,
            &["push", "origin", &format!("HEAD:refs/heads/{branch}")],
        );
    }
    run_git(&work, &["fetch", "origin"]);
    (work, remote)
}

fn tracking_tip(work: &Path, branch: &str) -> CommitId {
    CommitId(
        run_git_capture(
            work,
            &["rev-parse", &format!("refs/remotes/origin/{branch}")],
        )
        .trim()
        .into(),
    )
}

fn on_remote(work: &Path, branch: &str) -> bool {
    !run_git_capture(work, &["ls-remote", "--heads", "origin", branch])
        .trim()
        .is_empty()
}

fn tracking_exists(work: &Path, branch: &str) -> bool {
    run_git_status(
        work,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{branch}"),
        ],
    )
    .success()
}

/// Someone else pushes a new commit to `branch` on the remote.
fn push_from_elsewhere(root: &Path, remote: &Path, branch: &str) -> CommitId {
    let other = root.join("other");
    run_git(
        root,
        &["clone", &git_remote_url(remote), other.to_str().unwrap()],
    );
    configure_repo_with_user(&other);
    run_git(&other, &["checkout", branch]);
    fs::write(other.join("file"), "moved\n").unwrap();
    run_git(&other, &["commit", "-am", "moved"]);
    run_git(&other, &["push", "origin", branch]);
    CommitId(
        run_git_capture(&other, &["rev-parse", "HEAD"])
            .trim()
            .into(),
    )
}

#[test]
fn branches_still_at_the_seen_commit_are_all_deleted() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, _remote) = setup(dir.path());
    let batch = vec![
        ("feat/a".to_string(), tracking_tip(&work, "feat/a")),
        ("feat/b".to_string(), tracking_tip(&work, "feat/b")),
    ];

    let opened = GixBackend.open(&work).unwrap();
    let output = opened
        .delete_remote_branches_at_tips_with_output("origin", &batch)
        .expect("every branch is still at its seen commit");

    assert_eq!(output.exit_code, Some(0));
    for branch in ["feat/a", "feat/b"] {
        assert!(!on_remote(&work, branch), "{branch} must be deleted");
        assert!(
            !tracking_exists(&work, branch),
            "{branch} tracking ref must go"
        );
    }
    assert!(on_remote(&work, "keep"), "a branch outside the batch stays");
    assert!(tracking_exists(&work, "keep"));
}

#[test]
fn a_branch_pushed_to_since_the_fetch_is_kept_while_the_rest_are_deleted() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let batch = vec![
        ("feat/a".to_string(), tracking_tip(&work, "feat/a")),
        ("feat/b".to_string(), tracking_tip(&work, "feat/b")),
    ];
    let moved = push_from_elsewhere(dir.path(), &remote, "feat/b");

    let opened = GixBackend.open(&work).unwrap();
    let result = opened.delete_remote_branches_at_tips_with_output("origin", &batch);

    assert!(
        result.is_err(),
        "the rejected branch must surface as an error"
    );
    assert!(
        !on_remote(&work, "feat/a"),
        "the unchanged branch is deleted"
    );
    assert!(on_remote(&work, "feat/b"), "the moved branch must survive");
    assert!(!tracking_exists(&work, "feat/a"));
    assert_eq!(
        tracking_tip(&work, "feat/b"),
        moved,
        "the kept branch's tracking ref must show the remote's new commit"
    );
}

#[test]
fn a_branch_already_gone_from_the_remote_is_rejected_and_its_tracking_ref_pruned() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote) = setup(dir.path());
    let batch = vec![
        ("feat/a".to_string(), tracking_tip(&work, "feat/a")),
        ("feat/b".to_string(), tracking_tip(&work, "feat/b")),
    ];
    run_git(&remote, &["update-ref", "-d", "refs/heads/feat/b"]);

    let opened = GixBackend.open(&work).unwrap();
    let result = opened.delete_remote_branches_at_tips_with_output("origin", &batch);

    assert!(
        result.is_err(),
        "deleting a missing branch must not pass silently"
    );
    assert!(!on_remote(&work, "feat/b"));
    assert!(
        !tracking_exists(&work, "feat/b"),
        "the stale tracking ref of a branch the remote no longer has is pruned"
    );
    assert!(on_remote(&work, "keep"));
    assert!(
        !on_remote(&work, "feat/a"),
        "a stale tracking ref (no `fetch --prune`) must not block the rest of the batch"
    );
}

#[test]
fn a_malformed_expected_commit_is_refused_before_pushing() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, _remote) = setup(dir.path());
    let batch = vec![("feat/a".to_string(), CommitId("not-a-sha".into()))];

    let opened = GixBackend.open(&work).unwrap();
    let result = opened.delete_remote_branches_at_tips_with_output("origin", &batch);

    assert!(result.is_err());
    assert!(on_remote(&work, "feat/a"), "nothing may be pushed");
}
