//! Branch status against a chosen base, and the deletion guard that re-proves
//! containment before removing a branch. Each refusal test is one way a
//! measured "safe to delete" can stop being true before the delete runs.

use crate::git_cli::{git_output, git_stdout, run_git};
use crate::worktree_finish::init_repo;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};
use gitcomet_core::domain::CommitId;
use gitcomet_core::services::{CancellationToken, GitBackend, GitRepository};
use gitcomet_git_gix::GixBackend;
use std::fs;
use std::path::Path;

fn tip(repo: &Path, rev: &str) -> CommitId {
    CommitId(git_stdout(repo, &["rev-parse", rev]).into())
}

fn branch_exists(repo: &Path, name: &str) -> bool {
    git_output(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
    .status
    .success()
}

fn commit_file(repo: &Path, file: &str, content: &str, message: &str) {
    fs::write(repo.join(file), content).expect("write file");
    run_git(repo, &["add", file]);
    run_git(repo, &["commit", "-m", message]);
}

fn open(repo: &Path) -> std::sync::Arc<dyn GitRepository> {
    GixBackend.open(repo).expect("open repo")
}

/// `main` plus `topic` created at main's tip: `topic` is contained in main.
fn repo_with_contained_topic(root: &Path) -> std::path::PathBuf {
    let repo = init_repo(root);
    run_git(&repo, &["branch", "topic"]);
    repo
}

fn delete(repo: &Path, name: &str, expected: &CommitId, base: &str) -> Result<(), String> {
    open(repo)
        .delete_branch_contained_in(name, expected, base)
        .map(|outcome| {
            assert_eq!(
                outcome,
                gitcomet_core::branch_status::BranchDeletionOutcome::Deleted
            )
        })
        .map_err(|error| error.to_string())
}

#[test]
fn contained_branch_is_deleted_with_its_config_section() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(&repo, &["config", "branch.topic.remote", "origin"]);
    let expected = tip(&repo, "topic");

    delete(&repo, "topic", &expected, "refs/heads/main").expect("delete topic");

    assert!(!branch_exists(&repo, "topic"));
    assert!(
        !git_output(&repo, &["config", "--get", "branch.topic.remote"])
            .status
            .success()
    );
}

#[test]
fn locked_config_reports_cleanup_failure_after_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(&repo, &["config", "branch.topic.remote", "origin"]);
    fs::write(repo.join(".git/config.lock"), b"").unwrap();
    let result = open(&repo)
        .delete_branch_contained_in("topic", &tip(&repo, "topic"), "refs/heads/main")
        .unwrap();
    assert!(matches!(
        result,
        gitcomet_core::branch_status::BranchDeletionOutcome::ConfigurationCleanupFailed(_)
    ));
    assert!(!branch_exists(&repo, "topic"));
    assert_eq!(
        git_stdout(&repo, &["config", "branch.topic.remote"]),
        "origin"
    );
}

#[test]
fn locked_base_aborts_the_entire_deletion_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    fs::write(repo.join(".git/refs/heads/main.lock"), b"").unwrap();
    assert!(delete(&repo, "topic", &tip(&repo, "topic"), "refs/heads/main").is_err());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_when_the_tip_moved_after_measurement() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let measured = tip(&repo, "topic");
    run_git(&repo, &["checkout", "-q", "topic"]);
    commit_file(&repo, "new.txt", "new\n", "new work");
    run_git(&repo, &["checkout", "-q", "main"]);

    let error = delete(&repo, "topic", &measured, "refs/heads/main").unwrap_err();

    assert!(error.contains("changed"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_a_branch_with_commits_missing_from_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    run_git(&repo, &["checkout", "-q", "-b", "topic"]);
    commit_file(&repo, "topic.txt", "topic\n", "topic work");
    run_git(&repo, &["checkout", "-q", "main"]);
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "topic", &expected, "refs/heads/main").unwrap_err();

    assert!(error.contains("not contained"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_when_the_base_was_rewound_after_measurement() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    let before = tip(&repo, "main");
    run_git(&repo, &["checkout", "-q", "-b", "topic"]);
    commit_file(&repo, "topic.txt", "topic\n", "topic work");
    run_git(&repo, &["checkout", "-q", "main"]);
    run_git(&repo, &["merge", "-q", "--ff-only", "topic"]);
    let expected = tip(&repo, "topic");
    // Measured as contained; then the base loses the commit again.
    run_git(&repo, &["reset", "-q", "--hard", before.as_ref()]);

    let error = delete(&repo, "topic", &expected, "refs/heads/main").unwrap_err();

    assert!(error.contains("not contained"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_when_the_base_no_longer_exists() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "topic", &expected, "refs/heads/gone").unwrap_err();

    assert!(error.contains("base"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_a_base_that_is_not_a_branch_ref() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(&repo, &["tag", "v1"]);
    let expected = tip(&repo, "topic");

    for base in ["refs/tags/v1", "main", "HEAD"] {
        let error = delete(&repo, "topic", &expected, base).unwrap_err();
        assert!(error.contains("base"), "{base}: {error}");
    }
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_to_delete_the_base_itself() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "topic", &expected, "refs/heads/topic").unwrap_err();

    assert!(error.contains("base"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_the_branch_checked_out_in_the_main_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let expected = tip(&repo, "main");

    let error = delete(&repo, "main", &expected, "refs/heads/topic").unwrap_err();

    assert!(error.contains("worktree"), "{error}");
    assert!(branch_exists(&repo, "main"));
}

#[test]
fn refuses_a_branch_held_by_a_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let linked = dir.path().join("linked");
    run_git(
        &repo,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "topic"],
    );
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "topic", &expected, "refs/heads/main").unwrap_err();

    assert!(error.contains("worktree"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_the_bare_owner_head_from_a_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let source = init_repo(dir.path());
    run_git(&source, &["branch", "other"]);
    let bare = dir.path().join("bare.git");
    run_git(
        dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            source.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let linked = dir.path().join("linked");
    run_git(
        &bare,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "other"],
    );
    let expected = tip(&bare, "main");

    let error = delete(&linked, "main", &expected, "refs/heads/other").unwrap_err();

    assert!(error.contains("HEAD"), "{error}");
    assert!(branch_exists(&bare, "main"));
}

#[test]
fn refuses_a_symbolic_branch_ref() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(
        &repo,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/topic"],
    );
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "alias", &expected, "refs/heads/main").unwrap_err();

    assert!(error.contains("symbolic"), "{error}");
    assert!(branch_exists(&repo, "alias"));
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn refuses_a_symbolic_base_that_resolves_to_the_branch_itself() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(&repo, &["checkout", "-q", "topic"]);
    commit_file(&repo, "topic.txt", "topic\n", "topic only");
    run_git(&repo, &["checkout", "-q", "main"]);
    // The alias "contains" topic only because it is topic.
    run_git(
        &repo,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/topic"],
    );
    let expected = tip(&repo, "topic");

    let error = delete(&repo, "topic", &expected, "refs/heads/alias").unwrap_err();

    assert!(error.contains("symbolic"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_remote_tracking_base_is_checked_instead_of_the_stale_local_branch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    let remote = dir.path().join("remote.git");
    run_git(
        dir.path(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    run_git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&repo, &["checkout", "-q", "-b", "topic"]);
    commit_file(&repo, "topic.txt", "topic\n", "topic work");
    // The topic lands on origin/main while the local main stays behind.
    run_git(&repo, &["push", "-q", "origin", "topic:main"]);
    run_git(&repo, &["fetch", "-q", "origin"]);
    run_git(&repo, &["checkout", "-q", "main"]);
    let expected = tip(&repo, "topic");

    let stale = delete(&repo, "topic", &expected, "refs/heads/main").unwrap_err();
    assert!(stale.contains("not contained"), "{stale}");

    delete(&repo, "topic", &expected, "refs/remotes/origin/main").expect("delete topic");
    assert!(!branch_exists(&repo, "topic"));
}

fn statuses(repo: &Path, base: &str, names: &[&str]) -> Vec<BranchBaseStatus> {
    let branches: Vec<(String, CommitId)> = names
        .iter()
        .map(|name| ((*name).to_owned(), tip(repo, name)))
        .collect();
    open(repo)
        .branch_base_statuses(&tip(repo, base), &branches, &CancellationToken::new())
        .expect("branch statuses")
}

#[test]
fn statuses_count_each_branch_against_the_base_in_request_order() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    run_git(&repo, &["branch", "same"]);
    run_git(&repo, &["checkout", "-q", "-b", "ahead"]);
    commit_file(&repo, "ahead.txt", "ahead\n", "ahead work");
    run_git(&repo, &["checkout", "-q", "-b", "diverged", "main"]);
    commit_file(&repo, "diverged.txt", "diverged\n", "diverged work");
    run_git(&repo, &["checkout", "-q", "-b", "old", "main"]);
    run_git(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "main.txt", "main\n", "main moves on");
    run_git(&repo, &["branch", "-f", "same", "main"]);
    run_git(&repo, &["checkout", "-q", "-b", "fresh"]);
    commit_file(&repo, "fresh.txt", "fresh\n", "fresh work");
    run_git(&repo, &["checkout", "-q", "main"]);

    let rows = statuses(
        &repo,
        "main",
        &["diverged", "same", "old", "ahead", "fresh"],
    );

    let summary: Vec<_> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.ahead, row.behind, row.state()))
        .collect();
    assert_eq!(
        summary,
        [
            ("diverged", 1, 1, BranchBaseState::Diverged),
            ("same", 0, 0, BranchBaseState::SameAsBase),
            ("old", 0, 1, BranchBaseState::Contained),
            ("ahead", 1, 1, BranchBaseState::Diverged),
            ("fresh", 1, 0, BranchBaseState::Ahead),
        ]
    );
    assert_eq!(rows[1].tip, tip(&repo, "same"));
}

#[test]
fn a_squash_landed_branch_is_flagged_as_likely_squashed() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    run_git(&repo, &["checkout", "-q", "-b", "landed"]);
    commit_file(&repo, "feature.txt", "one\n", "feature part 1");
    commit_file(&repo, "feature.txt", "one\ntwo\n", "feature part 2");
    run_git(&repo, &["checkout", "-q", "-b", "open", "main"]);
    commit_file(&repo, "other.txt", "other\n", "unlanded work");
    run_git(&repo, &["checkout", "-q", "main"]);
    run_git(&repo, &["merge", "-q", "--squash", "landed"]);
    run_git(&repo, &["commit", "-q", "-m", "squash landed"]);

    let rows = statuses(&repo, "main", &["landed", "open"]);

    assert_eq!(rows[0].state(), BranchBaseState::LikelySquashed);
    assert_eq!((rows[0].ahead, rows[0].behind), (2, 1));
    assert_eq!(rows[1].state(), BranchBaseState::Diverged);
}

#[test]
fn an_orphan_branch_is_measured_as_diverged_without_failing_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    run_git(&repo, &["checkout", "-q", "--orphan", "pages"]);
    run_git(&repo, &["rm", "-rfq", "."]);
    commit_file(&repo, "index.html", "pages\n", "pages root");
    run_git(&repo, &["checkout", "-q", "main"]);

    let rows = statuses(&repo, "main", &["pages", "topic"]);

    assert_eq!(rows[0].state(), BranchBaseState::Diverged);
    assert!(!rows[0].likely_squashed);
    assert_eq!(rows[1].state(), BranchBaseState::SameAsBase);
}

#[test]
fn statuses_stop_when_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repo_with_contained_topic(dir.path());
    let token = CancellationToken::new();
    token.cancel();

    let outcome = open(&repo).branch_base_statuses(
        &tip(&repo, "main"),
        &[("topic".to_owned(), tip(&repo, "topic"))],
        &token,
    );

    assert!(outcome.is_err());
}

fn repo_with_unmerged_topic(root: &Path) -> (std::path::PathBuf, CommitId) {
    let repo = init_repo(root);
    run_git(&repo, &["checkout", "-q", "-b", "topic"]);
    commit_file(&repo, "topic.txt", "topic\n", "topic work");
    run_git(&repo, &["checkout", "-q", "main"]);
    let expected = tip(&repo, "topic");
    (repo, expected)
}

#[test]
fn at_tip_deletion_removes_an_unmerged_branch_and_its_config() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, expected) = repo_with_unmerged_topic(dir.path());
    run_git(&repo, &["config", "branch.topic.remote", "origin"]);

    let outcome = open(&repo)
        .delete_branch_at_tip("topic", &expected)
        .unwrap();

    assert_eq!(
        outcome,
        gitcomet_core::branch_status::BranchDeletionOutcome::Deleted
    );
    assert!(!branch_exists(&repo, "topic"));
    assert!(
        !git_output(&repo, &["config", "--get", "branch.topic.remote"])
            .status
            .success()
    );
}

#[test]
fn at_tip_deletion_refuses_a_branch_that_moved() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, measured) = repo_with_unmerged_topic(dir.path());
    run_git(&repo, &["checkout", "-q", "topic"]);
    commit_file(&repo, "more.txt", "more\n", "more work");
    run_git(&repo, &["checkout", "-q", "main"]);

    let error = open(&repo)
        .delete_branch_at_tip("topic", &measured)
        .unwrap_err()
        .to_string();

    assert!(error.contains("changed"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn at_tip_deletion_refuses_a_branch_held_by_a_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, expected) = repo_with_unmerged_topic(dir.path());
    let linked = dir.path().join("linked");
    run_git(
        &repo,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "topic"],
    );

    let error = open(&repo)
        .delete_branch_at_tip("topic", &expected)
        .unwrap_err()
        .to_string();

    assert!(error.contains("worktree"), "{error}");
    assert!(branch_exists(&repo, "topic"));
}

/// `topic` with its own commit, checked out in a linked worktree.
fn repo_with_held_topic(root: &Path) -> (std::path::PathBuf, std::path::PathBuf, CommitId) {
    let (repo, expected) = repo_with_unmerged_topic(root);
    let linked = root.join("linked");
    run_git(
        &repo,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "topic"],
    );
    let linked = fs::canonicalize(&linked).unwrap();
    (repo, linked, expected)
}

fn delete_with_worktree(
    repo: &Path,
    expected: &CommitId,
    base: Option<&str>,
    linked: &Path,
) -> Result<(), String> {
    open(repo)
        .delete_branch_with_worktree("topic", expected, base, linked)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[test]
fn a_clean_worktree_is_removed_with_its_unmerged_branch() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());

    delete_with_worktree(&repo, &expected, None, &linked).expect("delete with worktree");

    assert!(!linked.exists());
    assert!(!branch_exists(&repo, "topic"));
}

#[test]
fn a_worktree_with_untracked_files_is_kept_with_its_branch() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    fs::write(linked.join("notes.txt"), "keep me\n").unwrap();

    let error = delete_with_worktree(&repo, &expected, None, &linked).unwrap_err();

    assert!(error.contains("untracked"), "{error}");
    assert!(linked.join("notes.txt").exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn untracked_files_hidden_by_config_still_keep_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    run_git(&repo, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(linked.join("notes.txt"), "keep me\n").unwrap();

    assert!(delete_with_worktree(&repo, &expected, None, &linked).is_err());
    assert!(linked.join("notes.txt").exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_skip_worktree_edit_keeps_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    run_git(&linked, &["update-index", "--skip-worktree", "topic.txt"]);
    fs::write(linked.join("topic.txt"), "edited\n").unwrap();

    assert!(delete_with_worktree(&repo, &expected, None, &linked).is_err());
    assert_eq!(
        fs::read_to_string(linked.join("topic.txt")).unwrap(),
        "edited\n"
    );
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_worktree_switched_to_another_branch_is_not_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    run_git(&linked, &["switch", "-q", "-c", "other"]);

    assert!(delete_with_worktree(&repo, &expected, None, &linked).is_err());
    assert!(linked.exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_detached_worktree_with_new_commits_is_not_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    run_git(&linked, &["switch", "-q", "--detach"]);
    commit_file(&linked, "detached.txt", "x\n", "detached work");

    assert!(delete_with_worktree(&repo, &expected, None, &linked).is_err());
    assert!(linked.join("detached.txt").exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_moved_branch_keeps_its_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, measured) = repo_with_held_topic(dir.path());
    commit_file(&linked, "more.txt", "more\n", "more work");

    let error = delete_with_worktree(&repo, &measured, None, &linked).unwrap_err();

    assert!(error.contains("changed"), "{error}");
    assert!(linked.exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn a_contained_check_failure_keeps_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());

    let error =
        delete_with_worktree(&repo, &expected, Some("refs/heads/main"), &linked).unwrap_err();

    assert!(error.contains("not contained"), "{error}");
    assert!(linked.exists());
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn an_ignored_nested_worktree_is_kept_with_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    let exclude = git_stdout(&linked, &["rev-parse", "--git-path", "info/exclude"]);
    fs::write(linked.join(exclude), "build/\n").unwrap();
    let nested = linked.join("build/child");
    run_git(
        &repo,
        &["worktree", "add", "--detach", nested.to_str().unwrap()],
    );
    let note = nested.join("notes.txt");
    fs::write(&note, "keep my edits").unwrap();

    let error = delete_with_worktree(&repo, &expected, None, &linked).unwrap_err();

    assert!(error.contains(nested.to_str().unwrap()), "{error}");
    assert_eq!(fs::read_to_string(note).unwrap(), "keep my edits");
    assert!(branch_exists(&repo, "topic"));
}

#[test]
fn git_ignored_files_are_removed_with_the_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, linked, expected) = repo_with_held_topic(dir.path());
    let exclude = git_stdout(&linked, &["rev-parse", "--git-path", "info/exclude"]);
    let exclude = linked.join(exclude);
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, "build/\n").unwrap();
    fs::create_dir_all(linked.join("build")).unwrap();
    fs::write(linked.join("build/out.bin"), "x").unwrap();

    delete_with_worktree(&repo, &expected, None, &linked).expect("delete with worktree");

    assert!(!linked.exists());
    assert!(!branch_exists(&repo, "topic"));
}

#[test]
fn unique_commits_list_only_what_the_base_lacks_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(dir.path());
    let fork = tip(&repo, "main");
    run_git(&repo, &["checkout", "-q", "-b", "topic"]);
    run_git(&repo, &["config", "i18n.logOutputEncoding", "Big5"]);
    commit_file(&repo, "one.txt", "1\n", "中文提交");
    commit_file(&repo, "two.txt", "2\n", "topic two \u{1e} odd byte");
    run_git(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "main.txt", "m\n", "main moves on");
    let cancel = CancellationToken::new();

    let listed = open(&repo)
        .branch_unique_commits(&tip(&repo, "main"), &tip(&repo, "topic"), 50, &cancel)
        .unwrap();

    assert_eq!(listed.merge_base, Some(fork));
    let summaries: Vec<&str> = listed.commits.iter().map(|c| c.summary.as_ref()).collect();
    assert_eq!(summaries, ["topic two \u{1e} odd byte", "中文提交"]);
    assert_eq!(listed.commits[0].id, tip(&repo, "topic"));

    let limited = open(&repo)
        .branch_unique_commits(&tip(&repo, "main"), &tip(&repo, "topic"), 1, &cancel)
        .unwrap();
    assert_eq!(limited.commits.len(), 1);
}
