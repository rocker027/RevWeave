use super::*;
use gitcomet_core::services::{GitRepository, RejectedPush};

fn fixture(root: &Path) -> (PathBuf, PathBuf, Upstream) {
    let (work, remote) = local_branch_push_fixture(root);
    run_git(
        &work,
        &["push", "-u", "origin", "feature/test:refs/heads/published"],
    );
    run_git(&work, &["checkout", "feature/test"]);
    run_git(&work, &["rebase", "master"]);
    run_git(&work, &["checkout", "master"]);
    (
        work,
        remote,
        Upstream {
            remote: "origin".into(),
            branch: "published".into(),
        },
    )
}

fn reviewed(repo: &dyn GitRepository, upstream: &Upstream) -> RejectedPush {
    let error = repo
        .push_branch_with_output("feature/test", upstream, false)
        .expect_err("rebased branch must be rejected by the ordinary push");
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("expected the original Git failure: {error}");
    };
    failure
        .rejected_push()
        .cloned()
        .unwrap_or_else(|| panic!("non-fast-forward must carry a reviewed target: {error}"))
}

#[test]
fn rejected_push_retries_selected_rebased_branch_and_refreshes_tracking_without_moving_head() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let repo = GixBackend.open(&work).unwrap();
    let reviewed = reviewed(repo.as_ref(), &upstream);
    let head = run_git_capture(&work, &["rev-parse", "HEAD"]);
    let remote_master = run_git_capture(&remote, &["rev-parse", "master"]);
    assert_eq!(reviewed.lease.local_branch, "feature/test");
    assert_eq!(reviewed.lease.branch, "published");
    assert_ne!(reviewed.lease.expected, reviewed.lease.local_head);
    assert_eq!(reviewed.destination_fingerprint.len(), 64);
    assert!(!format!("{reviewed:?}").contains(&git_remote_url(&remote)));
    run_git(
        &work,
        &[
            "tag",
            "-a",
            "-m",
            "published tag",
            "only-local",
            "feature/test",
        ],
    );
    run_git(&work, &["config", "push.followTags", "true"]);
    run_git(
        &work,
        &["config", "remote.origin.push", "+refs/heads/*:refs/heads/*"],
    );
    run_git(&work, &["config", "remote.origin.mirror", "true"]);
    repo.retry_rejected_push_with_output(&reviewed)
        .expect("explicit confirmation may push the selected branch while master is checked out");
    assert_eq!(
        run_git_capture(&work, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "master"
    );
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "master"]),
        remote_master
    );
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "published"]).trim(),
        reviewed.lease.local_head.as_ref()
    );
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "refs/remotes/origin/published"]).trim(),
        reviewed.lease.local_head.as_ref()
    );
    assert!(!run_git_status(&remote, &["show-ref", "--verify", "refs/tags/only-local"]).success());
    assert!(
        !run_git_status(
            &remote,
            &["show-ref", "--verify", "refs/heads/feature/test"]
        )
        .success()
    );
}

#[test]
fn rejected_push_toolbar_carries_its_exact_branch_and_normal_push_still_follows_tags() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, _) = fixture(dir.path());
    run_git(&work, &["checkout", "feature/test"]);
    let repo = GixBackend.open(&work).unwrap();
    let error = repo.push_with_output().unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    let context = failure.rejected_push().expect("toolbar rejection context");
    assert_eq!(context.lease.local_branch, "feature/test");
    assert_eq!(context.lease.branch, "published");
    repo.retry_rejected_push_with_output(context).unwrap();
    run_git(&work, &["commit", "--allow-empty", "-m", "next"]);
    run_git(&work, &["tag", "-a", "-m", "followed tag", "follow-me"]);
    run_git(&work, &["config", "push.followTags", "true"]);
    repo.push_with_output().expect("normal fast-forward push");
    assert!(run_git_status(&remote, &["show-ref", "--verify", "refs/tags/follow-me"]).success());
}

#[test]
fn rejected_push_keeps_original_remote_lease_after_new_commits_and_background_fetch() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let repo = GixBackend.open(&work).unwrap();
    let reviewed = reviewed(repo.as_ref(), &upstream);
    run_git(&work, &["push", "--force", "origin", "master:published"]);
    run_git(&work, &["fetch", "origin"]);
    let newer = run_git_capture(&remote, &["rev-parse", "published"]);
    assert_ne!(newer.trim(), reviewed.lease.expected.as_ref());
    repo.retry_rejected_push_with_output(&reviewed)
        .expect_err("fetching a newer tip must not expand the confirmed lease");
    assert_eq!(run_git_capture(&remote, &["rev-parse", "published"]), newer);
}

#[test]
fn rejected_push_does_not_offer_tracking_that_writes_local_branches_tags_or_symbolic_refs() {
    let _guard = remote_management_test_lock();
    for destination in [
        "refs/heads/master",
        "refs/tags/retained",
        "refs/remotes/cache/alias",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (work, remote, upstream) = fixture(dir.path());
        let before_head = run_git_capture(&work, &["rev-parse", "HEAD"]);
        let before_remote = run_git_capture(&remote, &["rev-parse", "published"]);
        run_git(&work, &["config", "--unset-all", "remote.origin.fetch"]);
        run_git(
            &work,
            &[
                "config",
                "remote.origin.fetch",
                &format!("+refs/heads/published:{destination}"),
            ],
        );
        if destination.ends_with("/alias") {
            run_git(&work, &["symbolic-ref", destination, "refs/heads/master"]);
        } else if destination.starts_with("refs/tags/") {
            run_git(&work, &["update-ref", destination, before_remote.trim()]);
        }
        let repo = GixBackend.open(&work).unwrap();
        let error = repo
            .push_branch_with_output("feature/test", &upstream, false)
            .unwrap_err();
        let ErrorKind::Git(failure) = error.kind() else {
            panic!("{error}")
        };
        assert!(
            failure.rejected_push().is_none(),
            "unsafe tracking destination {destination}"
        );
        assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), before_head);
        assert_eq!(
            run_git_capture(&remote, &["rev-parse", "published"]),
            before_remote
        );
    }
}

#[test]
fn rejected_push_rechecks_all_fetch_mappings_before_retry_even_for_absent_or_excluded_refs() {
    let _guard = remote_management_test_lock();
    for destination in [
        "refs/heads/master",
        "refs/heads/not-created",
        "refs/tags/not-created",
        "refs/remotes/cache/alias",
        "negative-excluded",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (work, remote, upstream) = fixture(dir.path());
        let repo = GixBackend.open(&work).unwrap();
        let reviewed = reviewed(repo.as_ref(), &upstream);
        let before_head = run_git_capture(&work, &["rev-parse", "HEAD"]);
        let before_remote = run_git_capture(&remote, &["rev-parse", "published"]);
        let target = if destination == "negative-excluded" {
            "refs/heads/master"
        } else {
            destination
        };
        run_git(
            &work,
            &[
                "config",
                "--add",
                "remote.origin.fetch",
                &format!("+refs/heads/published:{target}"),
            ],
        );
        if destination.ends_with("/alias") {
            run_git(&work, &["symbolic-ref", target, "refs/heads/master"]);
        }
        if destination == "negative-excluded" {
            run_git(
                &work,
                &[
                    "config",
                    "--add",
                    "remote.origin.fetch",
                    "^refs/heads/published",
                ],
            );
        }
        repo.retry_rejected_push_with_output(&reviewed)
            .expect_err("changed mapping must be reviewed before any push");
        assert_eq!(
            run_git_capture(&work, &["rev-parse", "HEAD"]),
            before_head,
            "{destination}"
        );
        assert_eq!(
            run_git_capture(&remote, &["rev-parse", "published"]),
            before_remote,
            "{destination}"
        );
        if destination.contains("not-created") {
            assert!(!run_git_status(&work, &["show-ref", "--verify", destination]).success());
        }
    }
}

#[test]
fn rejected_push_keeps_safe_custom_remote_tracking_mappings() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let before_head = run_git_capture(&work, &["rev-parse", "HEAD"]);
    let old_remote = run_git_capture(&remote, &["rev-parse", "published"]);
    let custom = "refs/remotes/cache/reviewed-topic";
    run_git(&work, &["config", "--unset-all", "remote.origin.fetch"]);
    run_git(
        &work,
        &[
            "config",
            "remote.origin.fetch",
            &format!("+refs/heads/published:{custom}"),
        ],
    );
    run_git(&work, &["update-ref", custom, old_remote.trim()]);
    let repo = GixBackend.open(&work).unwrap();
    let reviewed = reviewed(repo.as_ref(), &upstream);
    assert_eq!(reviewed.lease.expected.as_ref(), old_remote.trim());
    repo.retry_rejected_push_with_output(&reviewed).unwrap();
    assert_eq!(
        run_git_capture(&work, &["rev-parse", custom]).trim(),
        reviewed.lease.local_head.as_ref()
    );
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "published"]).trim(),
        reviewed.lease.local_head.as_ref()
    );
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), before_head);
}

#[test]
fn rejected_push_refuses_changed_local_tip_upstream_and_destination_before_writing() {
    let _guard = remote_management_test_lock();
    for change in ["tip", "upstream", "url", "multiple urls"] {
        let dir = tempfile::tempdir().unwrap();
        let (work, remote, upstream) = fixture(dir.path());
        let repo = GixBackend.open(&work).unwrap();
        let reviewed = reviewed(repo.as_ref(), &upstream);
        let destination_before = run_git_capture(&remote, &["rev-parse", "published"]);
        match change {
            "tip" => run_git(&work, &["branch", "-f", "feature/test", "master"]),
            "upstream" => run_git(
                &work,
                &["config", "branch.feature/test.merge", "refs/heads/master"],
            ),
            "url" => run_git(
                &work,
                &[
                    "remote",
                    "set-url",
                    "origin",
                    &git_remote_url(&dir.path().join("changed.git")),
                ],
            ),
            _ => {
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
                        &git_remote_url(&dir.path().join("second.git")),
                    ],
                );
            }
        }
        repo.retry_rejected_push_with_output(&reviewed).unwrap_err();
        assert_eq!(
            run_git_capture(&remote, &["rev-parse", "published"]),
            destination_before,
            "{change}"
        );
    }
}

#[test]
fn rejected_push_does_not_offer_a_lease_for_a_different_push_endpoint_or_missing_tracking() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let other = dir.path().join("other.git");
    fs::create_dir(&other).unwrap();
    run_git(&other, &["init", "--bare"]);
    run_git(
        &work,
        &[
            "push",
            &git_remote_url(&other),
            "refs/remotes/origin/published:refs/heads/published",
        ],
    );
    run_git(
        &work,
        &["config", "remote.origin.pushurl", &git_remote_url(&other)],
    );
    let repo = GixBackend.open(&work).unwrap();
    let error = repo
        .push_branch_with_output("feature/test", &upstream, false)
        .unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    assert!(
        failure.rejected_push().is_none(),
        "a fetch endpoint cannot authorize a different push endpoint"
    );
    run_git(&work, &["config", "--unset", "remote.origin.pushurl"]);
    run_git(
        &work,
        &["update-ref", "-d", "refs/remotes/origin/published"],
    );
    let error = repo
        .push_branch_with_output("feature/test", &upstream, false)
        .unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    assert!(failure.rejected_push().is_none());
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "published"]),
        run_git_capture(&other, &["rev-parse", "published"])
    );
}

#[cfg(unix)]
fn hook(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn rejected_push_local_hook_cannot_forge_a_non_fast_forward_confirmation() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    hook(
        &work.join(".git/hooks/pre-push"),
        "#!/bin/sh\nprintf '!\\trefs/heads/feature/test:refs/heads/published\\t[rejected] (non-fast-forward)\\n'\nexit 1\n",
    );
    let repo = GixBackend.open(&work).unwrap();
    let error = repo
        .push_branch_with_output("feature/test", &upstream, false)
        .unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    assert!(
        failure.rejected_push().is_none(),
        "a nonzero pre-push hook must retain its original failure"
    );
    assert_ne!(
        run_git_capture(&remote, &["rev-parse", "published"]).trim(),
        run_git_capture(&work, &["rev-parse", "feature/test"]).trim()
    );
}

#[cfg(unix)]
#[test]
fn rejected_push_retry_pins_source_and_destination_through_hook_config_changes() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let repo = GixBackend.open(&work).unwrap();
    let reviewed = reviewed(repo.as_ref(), &upstream);
    let other = dir.path().join("redirected.git");
    fs::create_dir(&other).unwrap();
    run_git(&other, &["init", "--bare"]);
    run_git(
        &work,
        &[
            "push",
            &git_remote_url(&other),
            "refs/remotes/origin/published:refs/heads/published",
        ],
    );
    let original_other = run_git_capture(&other, &["rev-parse", "published"]);
    let original_head = run_git_capture(&work, &["rev-parse", "HEAD"]);
    fs::write(work.join("hook-destination"), git_remote_url(&other)).unwrap();
    hook(
        &work.join(".git/hooks/pre-push"),
        "#!/bin/sh\ngit update-ref refs/heads/feature/test refs/heads/master\ngit config remote.origin.pushurl \"$(cat hook-destination)\"\nexit 0\n",
    );
    repo.retry_rejected_push_with_output(&reviewed).unwrap();
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "published"]).trim(),
        reviewed.lease.local_head.as_ref()
    );
    assert_eq!(
        run_git_capture(&other, &["rev-parse", "published"]),
        original_other
    );
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "HEAD"]),
        original_head
    );
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "feature/test"]),
        original_head
    );
}

#[cfg(unix)]
#[test]
fn rejected_push_preserves_remote_hook_refusals_and_retry_hook_remote_name() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (work, remote, upstream) = fixture(dir.path());
    let repo = GixBackend.open(&work).unwrap();
    let reviewed = reviewed(repo.as_ref(), &upstream);
    hook(
        &work.join(".git/hooks/pre-push"),
        "#!/bin/sh\nprintf '%s' \"$1\" > hook-remote-name\nexit 0\n",
    );
    hook(
        &remote.join("hooks/pre-receive"),
        "#!/bin/sh\necho 'non-fast-forward (permission denied)' >&2\nexit 1\n",
    );
    let before = run_git_capture(&remote, &["rev-parse", "published"]);
    let error = repo.retry_rejected_push_with_output(&reviewed).unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    assert!(failure.rejected_push().is_none());
    assert_eq!(
        fs::read_to_string(work.join("hook-remote-name")).unwrap(),
        "origin"
    );
    assert_eq!(
        run_git_capture(&remote, &["rev-parse", "published"]),
        before
    );
    // A fast-forward ordinary push rejected by the receive hook is also an
    // ordinary error, even though its diagnostic contains non-fast-forward.
    run_git(
        &work,
        &[
            "branch",
            "-f",
            "feature/test",
            "refs/remotes/origin/published",
        ],
    );
    run_git(&work, &["checkout", "feature/test"]);
    run_git(&work, &["commit", "--allow-empty", "-m", "fast-forward"]);
    let error = repo
        .push_branch_with_output("feature/test", &upstream, false)
        .unwrap_err();
    let ErrorKind::Git(failure) = error.kind() else {
        panic!("{error}")
    };
    assert!(failure.rejected_push().is_none());
}
