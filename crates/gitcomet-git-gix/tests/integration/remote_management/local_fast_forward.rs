//! Fast-forwarding a local branch to the base without checking it out, as the
//! branch status view does for a kept branch the base already contains:
//! `git fetch . <base>:refs/heads/<branch>` moves it only by fast-forward and
//! never a branch some worktree has checked out.

use super::*;

/// `main` two commits ahead of `kept`, and `side` diverged from `main`.
fn setup(root: &Path) -> PathBuf {
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    init_repo_with_user(&work);
    fs::write(work.join("file"), "base\n").unwrap();
    run_git(&work, &["add", "file"]);
    run_git(&work, &["commit", "-m", "base"]);
    run_git(&work, &["branch", "-M", "main"]);
    run_git(&work, &["branch", "kept"]);
    run_git(&work, &["branch", "side"]);
    for step in ["one", "two"] {
        fs::write(work.join("file"), format!("{step}\n")).unwrap();
        run_git(&work, &["commit", "-am", step]);
    }
    run_git(&work, &["checkout", "-q", "side"]);
    fs::write(work.join("other"), "side\n").unwrap();
    run_git(&work, &["add", "other"]);
    run_git(&work, &["commit", "-m", "side"]);
    run_git(&work, &["checkout", "-q", "main"]);
    work
}

fn tip(work: &Path, reference: &str) -> String {
    run_git_capture(work, &["rev-parse", reference])
        .trim()
        .to_string()
}

fn fast_forward(work: &Path, branch: &str) -> bool {
    GixBackend
        .open(work)
        .unwrap()
        .fetch_refspecs_with_output(".", &[format!("refs/heads/main:refs/heads/{branch}")])
        .is_ok()
}

#[test]
fn a_contained_branch_moves_to_the_base() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let work = setup(dir.path());

    assert!(fast_forward(&work, "kept"));
    assert_eq!(tip(&work, "kept"), tip(&work, "main"));
}

#[test]
fn a_diverged_branch_is_refused_and_kept() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let work = setup(dir.path());
    let before = tip(&work, "side");

    assert!(!fast_forward(&work, "side"), "not a fast-forward");
    assert_eq!(tip(&work, "side"), before);
}

#[test]
fn a_branch_checked_out_in_a_worktree_is_refused_and_kept() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let work = setup(dir.path());
    let linked = dir.path().join("linked");
    run_git(
        &work,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "kept"],
    );
    let before = tip(&work, "kept");

    assert!(!fast_forward(&work, "kept"), "checked out elsewhere");
    assert_eq!(tip(&work, "kept"), before);
}
