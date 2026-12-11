use super::worktree_finish::{add_branch_worktree, head_id, init_repo};
use crate::git_cli::{git_output, git_stdout, run_git};
use gitcomet_core::services::{CancellationToken, GitBackend};
use gitcomet_core::worktree_sync::{
    WorktreeSyncBase as Base, WorktreeSyncOutcome as Outcome, WorktreeSyncStrategy as Strategy,
};
use gitcomet_git_gix::GixBackend;
use std::fs;
use std::path::{Path, PathBuf};

fn checkouts(root: &Path) -> (PathBuf, PathBuf) {
    let primary = init_repo(root);
    let linked = root.join("topic");
    add_branch_worktree(&primary, &linked, "topic");
    (primary, linked)
}

fn commit_file(worktree: &Path, file: &str, text: &str) {
    fs::write(worktree.join(file), text).unwrap();
    run_git(worktree, &["add", "--", file]);
    run_git(worktree, &["commit", "-m", file]);
}

#[test]
fn worktree_sync_fast_forward_only_updates_linked_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "new.txt", "incoming\n");
    let base = head_id(&primary);
    fs::write(primary.join("base.txt"), "staged\n").unwrap();
    run_git(&primary, &["add", "base.txt"]);
    fs::write(primary.join("base.txt"), "unstaged\n").unwrap();
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    assert_eq!((preview.ahead, preview.behind), (0, 1));
    assert!(!preview.dirty);
    assert_eq!(preview.recommended, Some(Strategy::FastForward));
    assert!(matches!(
        repo.sync_worktree(&preview, Strategy::FastForward).unwrap(),
        Outcome::Applied(_)
    ));
    assert_eq!(head_id(&linked), base);
    assert_eq!(
        git_stdout(&linked, &["symbolic-ref", "--short", "HEAD"]),
        "topic"
    );
    assert_eq!(fs::read(linked.join("new.txt")).unwrap(), b"incoming\n");
    assert!(git_stdout(&linked, &["status", "--porcelain"]).is_empty());
    assert_eq!(head_id(&primary), base);
    assert_eq!(git_stdout(&primary, &["show", ":base.txt"]), "staged");
    assert_eq!(fs::read(primary.join("base.txt")).unwrap(), b"unstaged\n");
}

#[test]
fn worktree_sync_rebase_restores_dirty_files() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "from-main", "main\n");
    commit_file(&linked, "from-topic", "topic\n");
    let old_tip = head_id(&linked);
    fs::write(linked.join("base.txt"), "local edits\n").unwrap();
    fs::write(linked.join("untracked"), "local file\n").unwrap();
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    assert_eq!((preview.ahead, preview.behind), (1, 1));
    assert!(preview.dirty);
    assert!(preview.available.contains(&Strategy::Rebase));
    assert!(matches!(
        repo.sync_worktree(&preview, Strategy::Rebase).unwrap(),
        Outcome::Applied(_)
    ));
    assert_ne!(head_id(&linked), old_tip);
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "HEAD^"]),
        head_id(&primary).as_ref()
    );
    assert_eq!(fs::read(linked.join("from-topic")).unwrap(), b"topic\n");
    assert_eq!(fs::read(linked.join("base.txt")).unwrap(), b"local edits\n");
    assert_eq!(fs::read(linked.join("untracked")).unwrap(), b"local file\n");
    assert!(git_stdout(&linked, &["stash", "list"]).is_empty());
}

#[test]
fn worktree_sync_merge_conflict_exposes_three_stages_and_can_abort() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "base.txt", "primary\n");
    commit_file(&linked, "base.txt", "topic\n");
    let primary_head = head_id(&primary);
    let topic_head = head_id(&linked);
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    let Outcome::Conflicted {
        first_unmerged_path,
        ..
    } = repo.sync_worktree(&preview, Strategy::Merge).unwrap()
    else {
        panic!("expected a merge conflict");
    };
    assert_eq!(first_unmerged_path, Path::new("base.txt"));
    let stages = repo
        .conflict_file_stages(&first_unmerged_path)
        .unwrap()
        .unwrap();
    assert_eq!(stages.base.as_deref(), Some("line1\nline2\n"));
    assert_eq!(stages.ours.as_deref(), Some("topic\n"));
    assert_eq!(stages.theirs.as_deref(), Some("primary\n"));
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "MERGE_HEAD"]),
        primary_head.as_ref()
    );
    repo.merge_abort_with_output().unwrap();
    assert_eq!(head_id(&linked), topic_head);
    assert_eq!(head_id(&primary), primary_head);
    assert_eq!(fs::read(linked.join("base.txt")).unwrap(), b"topic\n");
    assert!(git_stdout(&linked, &["status", "--porcelain"]).is_empty());
}

#[test]
fn worktree_sync_autostash_conflict_survives_successful_rebase_exit() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "base.txt", "upstream edit\n");
    commit_file(&linked, "topic.txt", "committed topic change\n");
    fs::write(linked.join("base.txt"), "unstashed edit\n").unwrap();
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    let Outcome::Conflicted {
        output,
        first_unmerged_path,
    } = repo.sync_worktree(&preview, Strategy::Rebase).unwrap()
    else {
        panic!("the rebase succeeded but applying its autostash conflicted");
    };
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(first_unmerged_path, Path::new("base.txt"));
    let stages = repo
        .conflict_file_stages(&first_unmerged_path)
        .unwrap()
        .unwrap();
    assert_eq!(stages.ours.as_deref(), Some("upstream edit\n"));
    assert_eq!(stages.theirs.as_deref(), Some("unstashed edit\n"));
    assert_eq!(
        git_stdout(&linked, &["show", "stash@{0}:base.txt"]),
        "unstashed edit"
    );
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "HEAD^"]),
        head_id(&primary).as_ref()
    );
}

#[test]
fn worktree_sync_rejects_changed_head_or_base() {
    for advance_primary in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (primary, linked) = checkouts(dir.path());
        commit_file(&primary, "incoming", "first\n");
        commit_file(&linked, "topic", "topic\n");
        let repo = GixBackend.open(&linked).unwrap();
        let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
        commit_file(
            if advance_primary { &primary } else { &linked },
            "later",
            "later\n",
        );
        let heads = (head_id(&primary), head_id(&linked));
        assert!(repo.sync_worktree(&preview, Strategy::Merge).is_err());
        assert_eq!((head_id(&primary), head_id(&linked)), heads);
        assert!(git_stdout(&linked, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
fn worktree_sync_tracks_primary_upstream_and_refuses_changed_or_gone_ref() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    // Both tracking refs have the same OID. The choice of ref itself must
    // still match the preview when the action executes.
    let initial = head_id(&primary);
    commit_file(&primary, "published", "published\n");
    let published = head_id(&primary);
    run_git(&primary, &["remote", "add", "origin", "."]);
    for reference in ["refs/remotes/origin/release", "refs/remotes/origin/next"] {
        run_git(&primary, &["update-ref", reference, published.as_ref()]);
    }
    run_git(
        &primary,
        &["update-ref", "refs/remotes/origin/topic", initial.as_ref()],
    );
    run_git(
        &primary,
        &["branch", "--set-upstream-to=origin/topic", "topic"],
    );
    run_git(
        &primary,
        &["branch", "--set-upstream-to=origin/release", "main"],
    );
    commit_file(&primary, "local-only", "unpublished\n");
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Upstream).unwrap();
    assert_eq!(preview.base_head, published);
    assert_eq!((preview.ahead, preview.behind), (0, 1));
    run_git(
        &primary,
        &["branch", "--set-upstream-to=origin/next", "main"],
    );
    assert!(repo.sync_worktree(&preview, Strategy::FastForward).is_err());
    let fresh = repo.preview_worktree_sync(Base::Upstream).unwrap();
    assert_ne!(preview.base_ref, fresh.base_ref);
    run_git(&primary, &["update-ref", "-d", "refs/remotes/origin/next"]);
    assert!(repo.sync_worktree(&fresh, Strategy::FastForward).is_err());
    assert!(repo.preview_worktree_sync(Base::Upstream).is_err());
    assert_eq!(head_id(&linked), initial);
    run_git(
        &primary,
        &["branch", "--set-upstream-to=origin/release", "main"],
    );
    let fresh = repo.preview_worktree_sync(Base::Upstream).unwrap();
    assert!(matches!(
        repo.sync_worktree(&fresh, Strategy::FastForward).unwrap(),
        Outcome::Applied(_)
    ));
    assert_eq!(head_id(&linked), published);
    assert!(!linked.join("local-only").exists());
}

#[test]
fn worktree_sync_rejects_primary_and_inapplicable_fast_forward() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    assert!(
        GixBackend
            .open(&primary)
            .unwrap()
            .preview_worktree_sync(Base::Primary)
            .is_err()
    );
    commit_file(&primary, "from-main", "main\n");
    commit_file(&linked, "from-topic", "topic\n");
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    assert!(!preview.available.contains(&Strategy::FastForward));
    let original = head_id(&linked);
    assert!(repo.sync_worktree(&preview, Strategy::FastForward).is_err());
    assert_eq!(head_id(&linked), original);
    assert!(
        !git_output(&linked, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .status
            .success()
    );
}

#[test]
fn worktree_sync_preserves_ignored_and_untracked_files_at_incoming_paths() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "incoming", "incoming data\n");
    fs::write(linked.join("incoming"), b"private\0contents\n").unwrap();
    let original = head_id(&linked);
    let repo = GixBackend.open(&linked).unwrap();
    for ignored in [false, true] {
        if ignored {
            fs::write(primary.join(".git/info/exclude"), "/incoming\n").unwrap();
        }
        assert_eq!(
            git_output(&linked, &["check-ignore", "-q", "incoming"])
                .status
                .success(),
            ignored
        );
        let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
        assert!(preview.available.contains(&Strategy::FastForward));
        assert!(repo.sync_worktree(&preview, Strategy::FastForward).is_err());
        assert_eq!(
            fs::read(linked.join("incoming")).unwrap(),
            b"private\0contents\n"
        );
        assert_eq!(head_id(&linked), original);
    }
}

#[test]
fn worktree_sync_rebase_preserves_local_file_at_an_intermediate_replay_path() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "from-main", "advance primary\n");
    commit_file(&linked, "temporary", "introduced by topic\n");
    run_git(&linked, &["rm", "temporary"]);
    run_git(&linked, &["commit", "-m", "remove the temporary file"]);
    let original = head_id(&linked);
    let repo = GixBackend.open(&linked).unwrap();
    fs::write(linked.join("temporary"), b"local\0data\n").unwrap();
    for ignored in [false, true] {
        if ignored {
            fs::write(primary.join(".git/info/exclude"), "/temporary\n").unwrap();
        }
        assert_eq!(
            git_output(&linked, &["check-ignore", "-q", "temporary"])
                .status
                .success(),
            ignored
        );
        // Neither tip contains this path. Replaying the first topic commit
        // would still write to the directory where the local file lives.
        let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
        assert_eq!((preview.ahead, preview.behind), (2, 1));
        assert!(preview.available.contains(&Strategy::Rebase));
        assert!(repo.sync_worktree(&preview, Strategy::Rebase).is_err());
        assert_eq!(
            fs::read(linked.join("temporary")).unwrap(),
            b"local\0data\n"
        );
        assert_eq!(head_id(&linked), original);
        assert_eq!(
            git_stdout(&linked, &["symbolic-ref", "--short", "HEAD"]),
            "topic"
        );
    }
}

#[test]
fn worktree_sync_rebase_preserves_ignored_file_at_renamed_replay_destination() {
    let dir = tempfile::tempdir().unwrap();
    let primary = init_repo(dir.path());
    fs::create_dir(primary.join("src")).unwrap();
    for name in ["a", "b", "c"] {
        fs::write(primary.join("src").join(name), name).unwrap();
    }
    fs::write(primary.join(".gitignore"), "/dst/z\n").unwrap();
    run_git(&primary, &["add", "src", ".gitignore"]);
    run_git(&primary, &["commit", "-m", "track the source directory"]);
    let linked = dir.path().join("topic");
    add_branch_worktree(&primary, &linked, "topic");

    run_git(&primary, &["mv", "src", "dst"]);
    run_git(&primary, &["commit", "-m", "rename src to dst"]);
    commit_file(&linked, "src/z", "intermediate topic file\n");
    run_git(&linked, &["rm", "src/z"]);
    run_git(&linked, &["commit", "-m", "remove intermediate file"]);

    // Replaying the intermediate commit across the directory rename can send
    // src/z to dst/z although neither tip contains either file.
    fs::create_dir(linked.join("dst")).unwrap();
    let local_file = linked.join("dst/z");
    fs::write(&local_file, b"local data\0private\n").unwrap();
    assert!(
        git_output(&linked, &["check-ignore", "-q", "dst/z"])
            .status
            .success()
    );
    let heads = (head_id(&primary), head_id(&linked));
    let index = git_stdout(&linked, &["ls-files", "--stage"]);
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    assert!(preview.available.contains(&Strategy::Rebase));
    assert!(repo.sync_worktree(&preview, Strategy::Rebase).is_err());

    assert_eq!(fs::read(&local_file).unwrap(), b"local data\0private\n");
    assert!(!linked.join("src/z").exists());
    assert_eq!((head_id(&primary), head_id(&linked)), heads);
    assert_eq!(git_stdout(&linked, &["ls-files", "--stage"]), index);
    assert_eq!(
        git_stdout(&linked, &["symbolic-ref", "--short", "HEAD"]),
        "topic"
    );
    assert!(!repo.rebase_in_progress(&CancellationToken::new()).unwrap());
}

#[test]
fn worktree_sync_rebase_preserves_other_branch_when_update_refs_is_configured() {
    let dir = tempfile::tempdir().unwrap();
    let (primary, linked) = checkouts(dir.path());
    commit_file(&primary, "from-main", "advance primary\n");
    commit_file(&linked, "first", "first topic change\n");
    let saved = head_id(&linked);
    run_git(&linked, &["branch", "checkpoint"]);
    commit_file(&linked, "second", "second topic change\n");
    run_git(&linked, &["config", "rebase.updateRefs", "true"]);
    let repo = GixBackend.open(&linked).unwrap();
    let preview = repo.preview_worktree_sync(Base::Primary).unwrap();
    assert!(matches!(
        repo.sync_worktree(&preview, Strategy::Rebase).unwrap(),
        Outcome::Applied(_)
    ));
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "HEAD~2"]),
        head_id(&primary).as_ref()
    );
    assert_ne!(git_stdout(&linked, &["rev-parse", "HEAD^"]), saved.as_ref());
    assert_eq!(
        git_stdout(&linked, &["rev-parse", "refs/heads/checkpoint"]),
        saved.as_ref()
    );
}
