use super::*;
use crate::test_support::{git_success, init_test_repo, open_repo};
use gitcomet_core::test_support::git_fixture::append_config;
use std::path::Path;

fn history(dir: &Path) -> GixRepo {
    init_test_repo(dir);
    git_success(dir, &["remote", "add", "origin", "."]);
    for i in 0..5 {
        git_success(dir, &["commit", "--allow-empty", "-m", &i.to_string()]);
    }
    git_success(dir, &["update-ref", "refs/remotes/origin/topic", "HEAD~2"]);
    for (branch, tip) in [
        ("earlier", "HEAD~4"),
        ("current", "HEAD~2"),
        ("later", "HEAD"),
        ("also-later", "HEAD"),
    ] {
        track(dir, branch, tip);
    }
    open_repo(dir)
}

fn track(dir: &Path, branch: &str, tip: &str) {
    git_success(dir, &["branch", branch, tip]);
    append_config(
        dir,
        &[
            (&format!("branch.{branch}.remote"), "origin"),
            (&format!("branch.{branch}.merge"), "refs/heads/topic"),
        ],
    );
}

#[test]
fn shared_tips_match_git_and_recheck_upstreams_between_lists() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let repo = history(dir);
    let token = CancellationToken::new();
    for (tip, expected_walks) in [("HEAD~2", 2), ("HEAD~1", 3), ("HEAD", 2)] {
        git_success(dir, &["update-ref", "refs/remotes/origin/topic", tip]);
        let raw = repo.branch_query("", &token).unwrap();
        let expected = repo.branch_query("%(upstream:track)", &token).unwrap();
        let (branches, commands) = crate::command_trace::capture(|| {
            repo.shared_branch_status(&repo.reopen_repo().unwrap(), &raw, &token)
                .unwrap()
        });
        assert_eq!(
            branches,
            parse_local_branches_for_each_ref(&expected).unwrap()
        );
        assert_eq!(commands.len(), expected_walks);
        assert!(
            commands
                .iter()
                .all(|cmd| cmd.label == "git rev-list --left-right --count")
        );
    }
}

#[test]
fn ambiguous_or_expensive_sets_fall_back_before_starting_history_walks() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let repo = history(dir);
    let token = CancellationToken::new();
    let check = || {
        let raw = repo.branch_query("", &token).unwrap();
        let (branches, commands) = crate::command_trace::capture(|| {
            repo.shared_branch_status(&repo.reopen_repo().unwrap(), &raw, &token)
        });
        assert!(branches.is_none());
        assert!(commands.is_empty());
    };
    git_success(dir, &["update-ref", "-d", "refs/remotes/origin/topic"]);
    check();
    git_success(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/topic",
            "refs/heads/earlier",
        ],
    );
    check();
    git_success(
        dir,
        &["symbolic-ref", "--delete", "refs/remotes/origin/topic"],
    );
    git_success(dir, &["update-ref", "refs/remotes/origin/topic", "HEAD~2"]);
    track(dir, "third", "HEAD~3");
    track(dir, "fourth", "HEAD~1");
    check();
}

#[test]
fn cancellation_never_returns_a_partial_list_or_starts_a_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let repo = history(temp.path());
    let token = CancellationToken::new();
    let raw = repo.branch_query("", &token).unwrap();
    token.cancel();
    let ((), commands) = crate::command_trace::capture(|| {
        assert!(
            repo.shared_branch_status(&repo.repo(), &raw, &token)
                .is_none()
        );
        assert!(repo.list_branches_impl(&token).is_err());
    });
    assert!(commands.is_empty());
}

#[test]
fn large_lists_share_only_live_tracking_refs_and_pack_refs_disables_the_probe() {
    use crate::test_support::{git_stdout, write_file};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let _ = history(dir);
    git_success(dir, &["branch", "--track", "bridge", "origin/topic"]);
    let opened = open_repo(dir);
    let token = CancellationToken::new();
    assert!(may_share_tracking(&opened.repo(), &token).is_none());

    // Exercise the loose-ref path without spawning one process per branch.
    let tip = git_stdout(dir, &["rev-parse", "HEAD~2"]);
    for i in 0..MANY_LOOSE_REFS {
        write_file(
            dir,
            &format!(".git/refs/heads/loose-{i}"),
            &format!("{tip}\n"),
        );
    }
    assert!(may_share_tracking(&opened.repo(), &token).is_some());
    let (actual, commands) =
        crate::command_trace::capture(|| opened.list_branches_impl(&token).unwrap());
    let expected = opened.branch_query("%(upstream:track)", &token).unwrap();
    assert_eq!(
        actual,
        parse_local_branches_for_each_ref(&expected).unwrap()
    );
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.label.starts_with("git rev-list"))
            .count(),
        2
    );
    git_success(dir, &["update-ref", "-d", "refs/remotes/origin/topic"]);
    assert!(may_share_tracking(&opened.repo(), &token).is_none());
    let gone = opened.list_branches_impl(&token).unwrap();
    assert!(
        gone.iter()
            .all(|branch| branch.upstream.is_none() && branch.divergence.is_none())
    );
    git_success(dir, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    git_success(dir, &["pack-refs", "--all"]);
    assert!(may_share_tracking(&opened.repo(), &token).is_none());
    let packed = opened.list_branches_impl(&token).unwrap();
    let expected = opened.branch_query("%(upstream:track)", &token).unwrap();
    assert_eq!(
        packed,
        parse_local_branches_for_each_ref(&expected).unwrap()
    );
}
