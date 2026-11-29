use super::*;

#[test]
fn pull_emits_its_safe_command_before_output_and_keeps_it_on_failure() {
    use gitcomet_core::git_operation::{self, GitOperationContext, GitOperationEvent};
    use std::sync::Arc;

    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let context =
        GitOperationContext::new("Pull", move |_, event| sink.lock().unwrap().push(event));
    let _scope = git_operation::attach(&context);
    let opened = GixBackend.open(&work).unwrap();

    let output = opened.pull(PullMode::Rebase).unwrap();
    {
        let events = events.lock().unwrap();
        assert!(
            matches!(events.first(), Some(GitOperationEvent::CommandInvocation { command }) if command == &output.command)
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, GitOperationEvent::CommandStarted))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, GitOperationEvent::Output { .. }))
        );
    }
    events.lock().unwrap().clear();
    run_git(&remote, &["update-ref", "-d", "refs/heads/main"]);
    let error = opened.pull(PullMode::Rebase).unwrap_err();
    let events = events.lock().unwrap();
    let Some(GitOperationEvent::CommandInvocation { command }) = events.first() else {
        panic!("failed Pull must expose its command before output");
    };
    assert!(command.ends_with("pull --progress --rebase --no-prune -- origin refs/heads/main"));
    assert!(error.to_string().contains(command));
}

#[test]
fn pull_fetches_only_the_configured_upstream_without_pruning() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
    let writer = dir.path().join("writer");
    run_git(
        dir.path(),
        &["clone", "-q", &git_remote_url(&remote), "writer"],
    );
    configure_repo_with_user(&writer);
    run_git(&writer, &["checkout", "-q", "-b", "unrelated"]);
    fs::write(writer.join("unrelated.txt"), "unrelated object\n").unwrap();
    run_git(&writer, &["add", "unrelated.txt"]);
    run_git(&writer, &["commit", "-q", "-m", "unrelated"]);
    run_git(&writer, &["push", "-q", "origin", "unrelated"]);
    let unrelated = run_git_capture(&writer, &["rev-parse", "HEAD"]);
    run_git(&writer, &["checkout", "-q", "main"]);
    fs::write(writer.join("upstream.txt"), "upstream update\n").unwrap();
    run_git(&writer, &["add", "upstream.txt"]);
    run_git(&writer, &["commit", "-q", "-m", "upstream"]);
    run_git(&writer, &["push", "-q", "origin", "main"]);
    let upstream = run_git_capture(&writer, &["rev-parse", "HEAD"]);
    run_git(&work, &["config", "remote.origin.tagOpt", "--no-tags"]);
    run_git(&work, &["config", "fetch.prune", "true"]);
    run_git(&work, &["config", "fetch.all", "true"]);
    run_git(
        &work,
        &["remote", "add", "unavailable", "/missing-pull-remote.git"],
    );
    run_git(&work, &["update-ref", "refs/remotes/origin/stale", "HEAD"]);

    let opened = GixBackend.open(&work).unwrap();
    opened.pull(PullMode::Rebase).unwrap();

    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), upstream);
    assert!(!ref_exists(&work, "refs/remotes/origin/unrelated"));
    assert!(!run_git_status(&work, &["cat-file", "-e", unrelated.trim()]).success());
    assert!(ref_exists(&work, "refs/remotes/origin/stale"));
    let fetched = fs::read_to_string(work.join(".git/FETCH_HEAD")).unwrap();
    assert_eq!(fetched.lines().count(), 1, "{fetched}");
}

fn advance_main(root: &Path, remote: &Path) -> String {
    let writer = root.join("writer");
    run_git(root, &["clone", "-q", &git_remote_url(remote), "writer"]);
    configure_repo_with_user(&writer);
    fs::write(writer.join("upstream.txt"), "upstream update\n").unwrap();
    run_git(&writer, &["add", "upstream.txt"]);
    run_git(&writer, &["commit", "-q", "-m", "upstream"]);
    run_git(&writer, &["push", "-q", "origin", "main"]);
    run_git_capture(&writer, &["rev-parse", "HEAD"])
}

#[test]
fn configured_pull_uses_fresh_config_without_requiring_a_tracking_ref() {
    let _guard = remote_management_test_lock();
    for mapping in [
        "+refs/heads/main:refs/remotes/upstream/review",
        "+refs/heads/other:refs/remotes/upstream/other",
        "+refs/heads/*:refs/remotes/upstream/*",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (remote, work) = init_work_repo_with_remote(dir.path(), "upstream");
        let expected = advance_main(dir.path(), &remote);
        run_git(&work, &["checkout", "-q", "-b", "local"]);
        let opened = GixBackend.open(&work).unwrap();
        run_git(&work, &["config", "branch.local.remote", "upstream"]);
        run_git(&work, &["config", "branch.local.merge", "refs/heads/main"]);
        run_git(&work, &["config", "remote.upstream.fetch", mapping]);
        if mapping.contains('*') {
            run_git(
                &work,
                &[
                    "config",
                    "--add",
                    "remote.upstream.fetch",
                    "^refs/heads/main",
                ],
            );
        }
        run_git(&work, &["update-ref", "-d", "refs/remotes/upstream/main"]);

        let output = opened.pull(PullMode::FastForwardOnly).unwrap();

        assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), expected);
        assert!(output.command.ends_with("-- upstream refs/heads/main"));
        assert_eq!(
            run_git_capture(&work, &["config", "branch.local.merge"]).trim(),
            "refs/heads/main"
        );
        if mapping.ends_with("/review") {
            assert_eq!(
                run_git_capture(&work, &["rev-parse", "refs/remotes/upstream/review"]),
                expected
            );
        } else if mapping.contains('*') {
            assert_eq!(
                run_git_capture(&work, &["rev-parse", "refs/remotes/upstream/main"]),
                expected
            );
        } else {
            assert!(!ref_exists(&work, "refs/remotes/upstream/main"));
        }
    }
}

#[test]
fn pull_accepts_a_repository_url_as_the_configured_remote() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
    let expected = advance_main(dir.path(), &remote);
    run_git(
        &work,
        &["config", "branch.main.remote", &git_remote_url(&remote)],
    );
    run_git(
        &work,
        &["remote", "set-url", "origin", "/missing-pull-remote.git"],
    );

    GixBackend
        .open(&work)
        .unwrap()
        .pull(PullMode::FastForwardOnly)
        .unwrap();

    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), expected);
}

#[test]
fn pull_rejects_incomplete_or_multiple_upstreams_before_fetching() {
    let _guard = remote_management_test_lock();
    for (repository, sources) in [
        (Some("origin"), vec![]),
        (None, vec!["refs/heads/main"]),
        (Some(""), vec!["refs/heads/main"]),
        (Some("origin"), vec!["main"]),
        (Some("origin"), vec!["refs/heads/*"]),
        (Some("origin"), vec!["refs/heads/main", "refs/heads/other"]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (_, work) = init_work_repo_with_remote(dir.path(), "origin");
        run_git(&work, &["config", "--remove-section", "branch.main"]);
        if let Some(repository) = repository {
            run_git(&work, &["config", "branch.main.remote", repository]);
        }
        for source in sources {
            run_git(&work, &["config", "--add", "branch.main.merge", source]);
        }
        let config = fs::read(work.join(".git/config")).unwrap();
        let head = run_git_capture(&work, &["rev-parse", "HEAD"]);
        fs::write(work.join(".git/FETCH_HEAD"), "untouched\n").unwrap();

        let error = GixBackend
            .open(&work)
            .unwrap()
            .pull(PullMode::Rebase)
            .unwrap_err();

        assert!(matches!(error.kind(), ErrorKind::Unsupported(_)), "{error}");
        assert_eq!(
            fs::read_to_string(work.join(".git/FETCH_HEAD")).unwrap(),
            "untouched\n"
        );
        assert_eq!(fs::read(work.join(".git/config")).unwrap(), config);
        assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), head);
    }
}

#[test]
fn automatic_upstream_uses_its_unique_mapping_and_git_rebase_configuration() {
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (remote, work) = init_work_repo_with_remote(dir.path(), "upstream");
    let expected = advance_main(dir.path(), &remote);
    run_git(&work, &["branch", "--unset-upstream"]);
    run_git(&work, &["config", "branch.autoSetupRebase", "always"]);
    run_git(
        &work,
        &[
            "config",
            "remote.upstream.fetch",
            "+refs/heads/main:refs/remotes/review/main",
        ],
    );

    GixBackend
        .open(&work)
        .unwrap()
        .pull(PullMode::FastForwardOnly)
        .unwrap();

    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), expected);
    assert_eq!(
        run_git_capture(&work, &["config", "branch.main.remote"]).trim(),
        "upstream"
    );
    assert_eq!(
        run_git_capture(&work, &["config", "branch.main.merge"]).trim(),
        "refs/heads/main"
    );
    assert_eq!(
        run_git_capture(&work, &["config", "branch.main.rebase"]).trim(),
        "true"
    );
}

#[test]
fn automatic_upstream_rejects_missing_or_ambiguous_tracking_mappings_before_fetch() {
    let _guard = remote_management_test_lock();
    for mappings in [
        vec!["+refs/heads/other:refs/remotes/origin/other"],
        vec![
            "+refs/heads/main:refs/remotes/origin/main",
            "+refs/heads/main:refs/remotes/review/main",
        ],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (_, work) = init_work_repo_with_remote(dir.path(), "origin");
        run_git(&work, &["branch", "--unset-upstream"]);
        run_git(&work, &["config", "--unset-all", "remote.origin.fetch"]);
        for mapping in mappings {
            run_git(&work, &["config", "--add", "remote.origin.fetch", mapping]);
        }
        fs::write(work.join(".git/FETCH_HEAD"), "untouched\n").unwrap();
        let error = GixBackend
            .open(&work)
            .unwrap()
            .pull(PullMode::Merge)
            .unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Unsupported(_)), "{error}");
        assert_eq!(
            fs::read_to_string(work.join(".git/FETCH_HEAD")).unwrap(),
            "untouched\n"
        );
        assert!(!run_git_status(&work, &["config", "--get", "branch.main.remote"]).success());
    }
}

#[test]
fn pull_honors_explicit_tag_options_without_pruning_tags() {
    let _guard = remote_management_test_lock();
    for tag_option in ["--no-tags", "--tags"] {
        let dir = tempfile::tempdir().unwrap();
        let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
        let expected = advance_main(dir.path(), &remote);
        run_git(&remote, &["tag", "remote-tag", expected.trim()]);
        run_git(&work, &["tag", "local-tag"]);
        run_git(&work, &["config", "remote.origin.tagOpt", tag_option]);
        run_git(&work, &["config", "remote.origin.pruneTags", "true"]);
        run_git(&work, &["config", "fetch.prune", "true"]);
        GixBackend
            .open(&work)
            .unwrap()
            .pull(PullMode::Rebase)
            .unwrap();
        assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), expected);
        assert_eq!(
            ref_exists(&work, "refs/tags/remote-tag"),
            tag_option == "--tags"
        );
        assert!(ref_exists(&work, "refs/tags/local-tag"));
    }
}

#[test]
fn automatic_upstream_rejects_a_destination_shared_by_other_sources_before_fetch() {
    let _guard = remote_management_test_lock();
    for (remote_name, excluded) in [
        ("origin", false),
        ("origin", true),
        ("mirror", false),
        ("mirror", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
        advance_main(dir.path(), &remote);
        run_git(&work, &["branch", "--unset-upstream"]);
        if remote_name == "mirror" {
            run_git(
                &work,
                &["remote", "add", "mirror", &git_remote_url(&remote)],
            );
        }
        run_git(
            &work,
            &[
                "config",
                "--unset-all",
                &format!("remote.{remote_name}.fetch"),
            ],
        );
        run_git(
            &work,
            &[
                "config",
                "--add",
                &format!("remote.{remote_name}.fetch"),
                "+refs/heads/other:refs/remotes/origin/main",
            ],
        );
        run_git(
            &work,
            &[
                "config",
                "--add",
                &format!("remote.{remote_name}.fetch"),
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        );
        if excluded {
            run_git(
                &work,
                &[
                    "config",
                    "--add",
                    &format!("remote.{remote_name}.fetch"),
                    "^refs/heads/other",
                ],
            );
        }
        let head = run_git_capture(&work, &["rev-parse", "HEAD"]);
        let config = fs::read(work.join(".git/config")).unwrap();
        fs::write(work.join(".git/FETCH_HEAD"), "untouched\n").unwrap();

        let error = GixBackend
            .open(&work)
            .unwrap()
            .pull(PullMode::FastForwardOnly)
            .unwrap_err();

        assert!(matches!(error.kind(), ErrorKind::Unsupported(_)), "{error}");
        assert_eq!(
            fs::read_to_string(work.join(".git/FETCH_HEAD")).unwrap(),
            "untouched\n"
        );
        assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), head);
        assert_eq!(fs::read(work.join(".git/config")).unwrap(), config);
    }
}

#[cfg(unix)]
fn reject_ref(workdir: &Path, reference: &str) {
    fs::create_dir_all(workdir.join(".git/hooks")).unwrap();
    run_git(workdir, &["config", "core.hooksPath", ".git/hooks"]);
    gitcomet_core::test_support::script::install_hook(
        workdir,
        "reference-transaction",
        &format!(
            "#!/bin/sh\n[ \"$1\" = prepared ] || exit 0\nwhile read -r old new ref; do\n  [ \"$ref\" != '{reference}' ] || exit 1\ndone\n"
        ),
    );
}

#[cfg(unix)]
#[test]
fn fast_forward_hook_graph_retry_binds_both_tips_and_preserves_worktree_edits() {
    use gitcomet_core::git_operation::{self, GitOperationContext};
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (_, work) = init_work_repo_with_remote(dir.path(), "origin");
    run_git(&work, &["checkout", "-b", "incoming"]);
    fs::write(work.join("new-file"), "incoming\n").unwrap();
    run_git(&work, &["add", "new-file"]);
    run_git(&work, &["commit", "-qm", "incoming"]);
    let incoming = run_git_capture(&work, &["rev-parse", "HEAD"]);
    run_git(&work, &["checkout", "main"]);
    let before = run_git_capture(&work, &["rev-parse", "HEAD"]);
    reject_ref(&work, "refs/heads/main");
    let opened = GixBackend.open(&work).unwrap();
    let op = GitOperationContext::new("Merge", |_, _| {});
    let failure = {
        let _scope = git_operation::attach(&op);
        opened.merge_ref_with_output("incoming").unwrap_err()
    };
    let ErrorKind::Git(failure) = failure.kind() else {
        panic!("{failure}")
    };
    let ctx = failure.fast_forward().expect("typed fast-forward failure");
    assert_eq!(ctx.head.as_ref(), before.trim());
    assert_eq!(ctx.incoming.as_ref(), incoming.trim());
    assert_eq!(ctx.head_branch.as_deref(), Some("refs/heads/main"));
    assert!(!work.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        run_git_capture(&work, &["diff", "--cached", "--name-only"]).trim(),
        "new-file"
    );
    let invalid = gitcomet_core::domain::FastForwardContext {
        workdir: dir.path().to_owned(),
        ..ctx.as_ref().clone()
    };
    assert!(opened.retry_fast_forward(&invalid).is_err());
    assert!(
        opened.retry_fast_forward(ctx).is_err(),
        "the hook must still run"
    );
    run_git(&work, &["branch", "-f", "incoming", "main"]);
    assert!(opened.retry_fast_forward(ctx).is_err());
    run_git(&work, &["branch", "-f", "incoming", incoming.trim()]);
    fs::write(work.join("file.txt"), "user edit\n").unwrap();
    run_git(&work, &["branch", "peer", "main"]);
    gitcomet_core::test_support::script::install_hook(
        &work,
        "reference-transaction",
        r#"#!/bin/sh
[ "$1" = prepared ] || exit 0
while read -r old new ref; do
    if [ "$ref" = refs/heads/main ]; then
        # A checkout to another branch at the same SHA must not redirect the retry.
        if git -c core.filesRefLockTimeout=0 symbolic-ref HEAD refs/heads/peer; then exit 1; fi
        echo locked > .git/observed-fast-forward-lock
    fi
done
"#,
    );
    gitcomet_core::test_support::script::install_hook(
        &work,
        "post-merge",
        "#!/bin/sh\nprintf '%s' \"$1\" > .git/observed-post-merge\n",
    );
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), before);
    opened.retry_fast_forward(ctx).unwrap();
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), incoming);
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "peer", "ORIG_HEAD"])
            .lines()
            .collect::<Vec<_>>(),
        [before.trim(), before.trim()]
    );
    assert_eq!(
        fs::read_to_string(work.join(".git/observed-fast-forward-lock"))
            .unwrap()
            .trim(),
        "locked"
    );
    assert_eq!(
        fs::read_to_string(work.join(".git/observed-post-merge")).unwrap(),
        "0"
    );
    assert_eq!(
        fs::read_to_string(work.join("file.txt")).unwrap(),
        "user edit\n"
    );
}

#[cfg(unix)]
#[test]
fn fast_forward_hook_pull_recovers_only_from_the_integration_phase() {
    use gitcomet_core::git_operation::{self, GitOperationContext};
    let _guard = remote_management_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let (remote, work) = init_work_repo_with_remote(dir.path(), "origin");
    let incoming = advance_main(dir.path(), &remote);
    run_git(&work, &["branch", "--unset-upstream"]);
    let before = run_git_capture(&work, &["rev-parse", "HEAD"]);
    let opened = GixBackend.open(&work).unwrap();
    let attempt = || {
        let op = GitOperationContext::new("Pull", |_, _| {});
        let _scope = git_operation::attach(&op);
        opened.pull(PullMode::FastForwardOnly).unwrap_err()
    };
    reject_ref(&work, "refs/remotes/origin/main");
    let fetch_error = attempt();
    let ErrorKind::Git(fetch) = fetch_error.kind() else {
        panic!("{fetch_error}")
    };
    assert!(
        fetch.fast_forward().is_none(),
        "fetch did not integrate any commit"
    );

    run_git(&work, &["config", "merge.autoStash", "true"]);
    fs::write(work.join("file.txt"), "my uncommitted edit\n").unwrap();
    reject_ref(&work, "refs/heads/main");
    let error = attempt();
    let ErrorKind::Git(merge) = error.kind() else {
        panic!("{error}")
    };
    let ctx = merge.fast_forward().expect("fast-forward phase of pull");
    assert!(
        ctx.merge_autostash.is_some(),
        "the interrupted pull stashed the edit"
    );
    assert_eq!(ctx.reference, "FETCH_HEAD");
    assert_eq!(ctx.incoming.as_ref(), incoming.trim());
    assert_eq!(
        ctx.setup_tracking_ref.as_deref(),
        Some("refs/remotes/origin/main")
    );
    assert!(!work.join(".git/MERGE_HEAD").exists());
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), before);
    reject_ref(&work, "refs/heads/protected");
    opened.retry_fast_forward(ctx).unwrap();
    assert_eq!(
        fs::read_to_string(work.join("file.txt")).unwrap(),
        "my uncommitted edit\n"
    );
    assert!(
        !run_git_status(
            &work,
            &["rev-parse", "--verify", "--quiet", "MERGE_AUTOSTASH"]
        )
        .success()
    );
    assert_eq!(run_git_capture(&work, &["rev-parse", "HEAD"]), incoming);
    assert_eq!(
        run_git_capture(&work, &["rev-parse", "--abbrev-ref", "@{upstream}"]).trim(),
        "origin/main"
    );
}
