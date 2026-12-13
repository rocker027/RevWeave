use super::worktree_finish::{add_branch_worktree, head_id, init_repo};
use crate::git_cli::{git_stdout, run_git};
use gitcomet_core::domain::CommitId;
use gitcomet_core::services::{CancellationToken, GitBackend};
use gitcomet_core::worktree_finish::MergePrediction;
use gitcomet_git_gix::GixBackend;
use std::fs;
use std::path::Path;

fn change(repo: &Path, text: &str) {
    fs::write(repo.join("base.txt"), text).unwrap();
    run_git(repo, &["commit", "-am", "edit shared file"]);
}

#[test]
fn merge_previews_refuse_external_drivers_before_synthesizing_trees() {
    let dir = tempfile::tempdir().unwrap();
    let main = init_repo(dir.path());
    fs::write(main.join(".gitattributes"), "base.txt merge=demo\n").unwrap();
    run_git(&main, &["add", ".gitattributes"]);
    run_git(&main, &["commit", "-m", "configure a local merge driver"]);
    run_git(
        &main,
        &[
            "config",
            "merge.demo.driver",
            "echo invoked > driver-called",
        ],
    );
    let other = dir.path().join("other");
    add_branch_worktree(&main, &other, "topic");
    change(&main, "target\n");
    change(&other, "source\n");

    let repo = GixBackend.open(&main).unwrap();
    let result =
        repo.integration_preview(&head_id(&main), &head_id(&other), &CancellationToken::new());
    assert!(
        !main.join("driver-called").exists(),
        "preview executed a custom merge driver"
    );
    assert!(result.is_err(), "{result:?}");
    let source = head_id(&other);
    let status = repo
        .branch_base_statuses(
            &head_id(&main),
            &[("topic".into(), source.clone())],
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(status.len(), 1);
    assert!(!status[0].likely_squashed);
    let sequence = repo.merge_sequence_preview(
        &head_id(&main),
        &[source.clone(), head_id(&main)],
        &CancellationToken::new(),
    );
    assert!(sequence.is_err(), "{sequence:?}");
    fs::write(main.join(".git/info/exclude"), "ignored\n").unwrap();
    fs::write(main.join("ignored"), "local\n").unwrap();
    assert!(repo.check_merge_ignored_collisions(&source).is_err());
    assert!(!main.join("driver-called").exists());
}

#[test]
fn merge_preview_matches_git_builtin_attributes_at_the_projected_tip() {
    for (driver, incoming, expected_clean) in [
        ("union", "changed\n2\n3\n4\n5\n6\n7\neight\n", true),
        ("binary", "one\n2\n3\n4\n5\n6\n7\nchanged\n", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let main = init_repo(dir.path());
        change(&main, "one\n2\n3\n4\n5\n6\n7\neight\n");
        let base = head_id(&main);
        let other = dir.path().join("other");
        add_branch_worktree(&main, &other, "topic");
        change(&other, incoming);
        let source = head_id(&other);
        fs::write(
            main.join(".gitattributes"),
            format!("base.txt merge={driver}\n"),
        )
        .unwrap();
        run_git(&main, &["add", ".gitattributes"]);
        change(&main, "local\n2\n3\n4\n5\n6\n7\neight\n");
        let target = head_id(&main);
        let before = state(&main);
        let repo = GixBackend.open(&main).unwrap();
        let token = CancellationToken::new();
        let direct = repo.integration_preview(&target, &source, &token).unwrap();
        let ordered = repo
            .merge_sequence_preview(&base, &[target, source.clone()], &token)
            .unwrap();
        assert_eq!(state(&main), before);
        // Replay the same merge in this disposable fixture only after capturing
        // all predictions, with the original target actually checked out.
        let actual = crate::git_cli::git_output(
            &main,
            &["merge", "--no-commit", "--no-ff", source.as_ref()],
        );
        assert_eq!(actual.status.success(), expected_clean, "{driver}");
        assert_eq!(
            direct.merged_tree.is_some(),
            expected_clean,
            "direct {driver}"
        );
        assert_eq!(ordered[0], MergePrediction::FastForward);
        let expected = if expected_clean {
            MergePrediction::MergeCommit
        } else {
            MergePrediction::Conflict(vec!["base.txt".into()])
        };
        assert_eq!(ordered[1], expected, "ordered {driver}");
    }
}

#[test]
fn merge_sequence_synthesizes_only_sha256_commits_in_a_sha256_repository() {
    let dir = crate::formats::fixture("sha256", "files");
    let main = dir.path();
    fs::write(main.join("base.txt"), "one\n").unwrap();
    run_git(main, &["add", "base.txt"]);
    run_git(main, &["commit", "-m", "base"]);
    run_git(main, &["checkout", "-b", "topic"]);
    change(main, "topic\n");
    let topic = head_id(main);
    run_git(main, &["checkout", "main"]);
    fs::write(main.join("local"), "two\n").unwrap();
    run_git(main, &["add", "local"]);
    run_git(main, &["commit", "-m", "main"]);
    let target = head_id(main);
    assert_eq!(target.as_ref().len(), 64);
    let repo = GixBackend.open(main).unwrap();
    let before = state(main);
    let projections = repo
        .merge_sequence_preview(
            &target,
            &[
                topic.clone(),
                topic,
                CommitId("a".repeat(40).into()),
                target.clone(),
            ],
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(matches!(
        projections.as_slice(),
        [
            MergePrediction::MergeCommit,
            MergePrediction::AlreadyIncluded,
            MergePrediction::Unknown(_),
            MergePrediction::NotRun
        ]
    ));
    assert_eq!(state(main), before);
}

fn state(path: &Path) -> (String, Vec<u8>, String, Vec<u8>) {
    (
        git_stdout(path, &["show-ref", "--head"]),
        fs::read(path.join(".git/index")).unwrap(),
        git_stdout(path, &["count-objects", "-v"]),
        fs::read(path.join("base.txt")).unwrap(),
    )
}

#[test]
fn cumulative_merge_projects_both_parents_stops_and_respects_the_order_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let main = init_repo(dir.path());
    change(&main, "one\n2\n3\n4\n5\n6\n7\neight\n");
    let base = head_id(&main);
    let topic = |branch: &str, text: &str| {
        let dir = dir.path().join(branch);
        add_branch_worktree(&main, &dir, branch);
        change(&dir, text);
        head_id(&dir)
    };
    let a = topic("a", "A\n2\n3\n4\n5\n6\n7\neight\n");
    let b = topic("b", "B\n2\n3\n4\n5\n6\n7\neight\n");
    let c = topic("c", "one\n2\n3\n4\n5\n6\n7\nC\n");
    let repo = GixBackend.open(&main).unwrap();
    let token = CancellationToken::new();
    // Include unrelated staged and unstaged changes to catch writes to the checkout.
    fs::write(main.join("base.txt"), "already staged\n").unwrap();
    run_git(&main, &["add", "base.txt"]);
    fs::write(main.join("base.txt"), "keep local\n").unwrap();
    let before = state(&main);
    for source in [&a, &b, &c] {
        let preview = repo.integration_preview(&base, source, &token).unwrap();
        assert!(preview.conflict_paths.is_empty());
    }

    use MergePrediction::*;
    let run = |sources: &[CommitId]| repo.merge_sequence_preview(&base, sources, &token).unwrap();
    let conflict = Conflict(vec!["base.txt".into()]);
    assert_eq!(
        run(&[a.clone(), b.clone(), c.clone()]),
        [FastForward, conflict.clone(), NotRun]
    );
    // A and C touch different hunks of the same path. The temporary merge must
    // contain both parents and keep the edit from A when B arrives.
    assert_eq!(
        run(&[
            base.clone(),
            c.clone(),
            a.clone(),
            c.clone(),
            a.clone(),
            b.clone(),
            base.clone()
        ]),
        [
            AlreadyIncluded,
            FastForward,
            MergeCommit,
            AlreadyIncluded,
            AlreadyIncluded,
            conflict.clone(),
            NotRun
        ]
    );
    assert_eq!(run(&[b, c, a]), [FastForward, MergeCommit, conflict]);
    assert_eq!(state(&main), before);
    assert!(!main.join(".git/MERGE_HEAD").exists());
    assert!(!main.join(".git/ORIG_HEAD").exists());
}

#[test]
fn merge_sequence_rejects_noncommits_missing_objects_invalid_ids_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let main = init_repo(dir.path());
    let head = head_id(&main);
    let repo = GixBackend.open(&main).unwrap();
    let token = CancellationToken::new();
    let before = state(&main);
    for id in [
        "--help".to_owned(),
        "0".repeat(40),
        head.as_ref()[..12].to_string(),
        git_stdout(&main, &["rev-parse", "HEAD:base.txt"]),
        git_stdout(&main, &["rev-parse", "HEAD^{tree}"]),
    ] {
        let bad = CommitId(id.into());
        assert!(
            repo.merge_sequence_preview(&bad, std::slice::from_ref(&head), &token)
                .is_err()
        );
        assert!(matches!(
            repo.merge_sequence_preview(&head, &[head.clone(), bad, head.clone()], &token)
                .unwrap()
                .as_slice(),
            [
                MergePrediction::AlreadyIncluded,
                MergePrediction::Unknown(_),
                MergePrediction::NotRun
            ]
        ));
    }
    token.cancel();
    assert!(
        repo.merge_sequence_preview(&head, std::slice::from_ref(&head), &token)
            .is_err()
    );
    assert_eq!(state(&main), before);
}

#[test]
fn merge_sequence_is_local_even_with_signing_hooks_or_quoted_alternate_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(if cfg!(windows) {
        "a;b"
    } else {
        "a:b\" 有空白"
    });
    let main = init_repo(&root);
    let other = root.join("topic");
    add_branch_worktree(&main, &other, "topic");
    change(&other, "edit\n");
    fs::write(main.join("other"), "independent\n").unwrap();
    run_git(&main, &["add", "other"]);
    run_git(&main, &["commit", "-m", "diverge"]);
    run_git(&main, &["config", "commit.gpgSign", "true"]);
    run_git(&main, &["config", "gpg.program", "unavailable-by-design"]);
    run_git(&main, &["config", "core.hooksPath", "local-hooks"]);
    let repo = GixBackend.open(&other).unwrap();
    let before = state(&main);
    let token = CancellationToken::new();
    let topic = head_id(&other);
    let target = head_id(&main);
    assert!(
        repo.integration_preview(&target, &topic, &token)
            .unwrap()
            .merged_tree
            .is_some()
    );
    assert_eq!(
        repo.merge_sequence_preview(&target, &[topic.clone(), topic], &token)
            .unwrap(),
        [
            MergePrediction::MergeCommit,
            MergePrediction::AlreadyIncluded
        ]
    );
    assert_eq!(state(&main), before);
}
