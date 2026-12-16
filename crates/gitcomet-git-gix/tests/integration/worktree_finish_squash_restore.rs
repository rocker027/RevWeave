//! F4': a scoped squash abort must not restore an owned file over a directory that still
//! holds data the squash does not own.

use super::worktree_finish::{add_branch_worktree, head_id, init_repo};
use crate::git_cli::git_stdout;
use crate::git_cli::run_git;
use gitcomet_core::services::{CancellationToken, GitBackend};
use gitcomet_git_gix::GixBackend;
use std::fs;
use std::path::{Path, PathBuf};

fn squash_abort_site_state(repo: &Path) -> (String, String, bool) {
    (
        git_stdout(
            repo,
            &[
                "status",
                "--porcelain=v2",
                "--ignored",
                "--untracked-files=all",
            ],
        ),
        git_stdout(repo, &["ls-files", "--stage"]),
        repo.join(".git/SQUASH_MSG").is_file(),
    )
}

#[test]
fn f4_abort_squash_merge_paths_refuses_directory_to_file_restore_with_unowned_descendants() {
    let dir = tempfile::tempdir().expect("tempdir");
    let main_repo = init_repo(dir.path());
    fs::write(main_repo.join(".gitignore"), "*.ignored\n").expect("write gitignore");
    fs::write(
        main_repo.join("slot"),
        "same contents for rename detection\n",
    )
    .expect("slot");
    run_git(&main_repo, &["add", ".gitignore", "slot"]);
    run_git(&main_repo, &["commit", "-m", "track slot file"]);
    let feat_wt = dir.path().join("wt-feat");
    add_branch_worktree(&main_repo, &feat_wt, "feat/slot-dir");

    fs::write(main_repo.join("base.txt"), "main change\n").expect("main change");
    run_git(&main_repo, &["add", "base.txt"]);
    run_git(&main_repo, &["commit", "-m", "main edits base"]);
    let main_head = head_id(&main_repo);

    fs::remove_file(feat_wt.join("slot")).expect("remove slot file");
    fs::create_dir(feat_wt.join("slot")).expect("mkdir slot");
    fs::write(
        feat_wt.join("slot/owned.txt"),
        "same contents for rename detection\n",
    )
    .expect("write slot/owned.txt");
    fs::write(feat_wt.join("base.txt"), "feat change\n").expect("feat change");
    run_git(&feat_wt, &["add", "-A"]);
    run_git(&feat_wt, &["commit", "-m", "move slot under its old path"]);
    let feat_head = head_id(&feat_wt);

    let opened = GixBackend.open(&main_repo).expect("open main");
    let step = opened.squash_merge_at(&feat_head).expect("squash conflict");
    assert!(!step.succeeded);
    let baseline = opened
        .finish_snapshot(&CancellationToken::new())
        .expect("conflict snap")
        .dirty_entries
        .expect("baseline dirty entries");
    // Same ownership the state layer derives: every baseline path plus rename origins.
    let mut owned_paths: Vec<PathBuf> = baseline
        .iter()
        .flat_map(|entry| std::iter::once(entry.path.clone()).chain(entry.orig_path.clone()))
        .collect();
    owned_paths.sort();
    owned_paths.dedup();
    assert!(
        owned_paths.contains(&PathBuf::from("slot")),
        "{owned_paths:?}"
    );
    assert!(
        owned_paths.contains(&PathBuf::from("slot/owned.txt")),
        "{owned_paths:?}"
    );
    assert!(main_repo.join("slot").is_dir());

    for (name, contents) in [
        (
            "slot/local.ignored",
            "ignored data written after the pause\n",
        ),
        ("slot/notes.txt", "untracked note written after the pause\n"),
    ] {
        let extra = main_repo.join(name);
        fs::write(&extra, contents).expect("write post-pause data");
        let before = squash_abort_site_state(&main_repo);
        let err = opened
            .abort_squash_merge_paths(&owned_paths)
            .expect_err("restoring slot as a file must not delete unowned descendants");
        assert!(
            err.to_string().contains(name),
            "refusal must name the blocking entry '{name}': {err}"
        );
        assert_eq!(
            fs::read_to_string(&extra).expect("post-pause data preserved"),
            contents
        );
        assert_eq!(
            squash_abort_site_state(&main_repo),
            before,
            "refused abort must leave index, worktree, conflict state and SQUASH_MSG untouched"
        );
        assert!(before.2, "SQUASH_MSG must remain for manual recovery");
        assert!(
            before.0.contains("u UU") && before.0.contains("R100 slot/owned.txt\tslot"),
            "conflict entries must remain: {}",
            before.0
        );
        fs::remove_file(&extra).expect("remove post-pause data");
    }

    // Positive control: once the directory holds only squash-owned entries, the restore runs.
    opened
        .abort_squash_merge_paths(&owned_paths)
        .expect("provable directory-to-file restore");
    assert_eq!(head_id(&main_repo), main_head);
    assert!(main_repo.join("slot").is_file());
    assert_eq!(
        fs::read_to_string(main_repo.join("base.txt")).expect("read base"),
        "main change\n"
    );
    assert_eq!(git_stdout(&main_repo, &["status", "--porcelain"]), "");
}

#[test]
fn scoped_squash_abort_preserves_partial_staging_and_refuses_mixed_unsafe_paths() {
    use crate::git_cli::{git_cmd, run_checked};

    let dir = tempfile::tempdir().unwrap();
    let main = init_repo(dir.path());
    #[cfg(unix)]
    let restored = "-還原\n[ab].txt";
    #[cfg(not(unix))]
    let restored = "-還原[ab].txt";
    let added = "fresh[ab].txt";
    let neighbor = "fresha.txt";
    fs::write(main.join(restored), "original\n").unwrap();
    fs::write(main.join(neighbor), "original neighbor\n").unwrap();
    fs::write(main.join(".gitignore"), "*.ignored\n").unwrap();
    fs::create_dir(main.join("sub")).unwrap();
    fs::write(main.join("sub/note"), "tracked child\n").unwrap();
    run_git(&main, &["add", "-A"]);
    run_git(&main, &["commit", "-m", "track literal filenames"]);
    let original = head_id(&main);

    run_git(&main, &["checkout", "-b", "incoming"]);
    fs::write(main.join(restored), "squashed\n").unwrap();
    fs::write(main.join(added), "new file\n").unwrap();
    run_git(&main, &["add", "-A"]);
    run_git(&main, &["commit", "-m", "change and add owned paths"]);
    run_git(&main, &["checkout", "main"]);
    run_git(&main, &["merge", "--squash", "incoming"]);
    fs::write(main.join(neighbor), "staged only\n").unwrap();
    run_git(&main, &["add", neighbor]);
    fs::write(main.join(neighbor), "unstaged changes\n").unwrap();
    fs::write(main.join("sub/note"), "unstaged child\n").unwrap();
    fs::write(main.join("notes"), b"\0local data\n").unwrap();
    fs::write(main.join("keep.ignored"), b"\xffignored data\n").unwrap();
    let unrelated = || {
        [neighbor, "sub/note", "notes", "keep.ignored"]
            .map(|name| fs::read(main.join(name)).unwrap())
    };
    let msg = main.join(".git/SQUASH_MSG");
    let snapshot = || {
        (
            head_id(&main),
            run_checked(&mut git_cmd(&main), &["ls-files", "--stage", "-z"]).stdout,
            fs::read(&msg).unwrap(),
            fs::read(main.join(restored)).unwrap(),
            fs::read(main.join(added)).unwrap(),
            unrelated(),
        )
    };
    let original_unrelated = unrelated();
    let before = snapshot();
    assert_eq!(before.0, original);
    assert_eq!(git_stdout(&main, &["show", ":fresha.txt"]), "staged only");
    let repo = GixBackend.open(&main).unwrap();
    let owned = [PathBuf::from(restored), PathBuf::from(added)];
    for invalid in [
        PathBuf::new(),
        main.join("sub/note"),
        "../file".into(),
        "sub".into(),
    ] {
        let mut paths = owned.to_vec();
        paths.push(invalid.clone());
        repo.abort_squash_merge_paths(&paths)
            .expect_err("reject the full list");
        assert_eq!(snapshot(), before, "partial restore for {invalid:?}");
    }

    let lock = main.join(".git/index.lock");
    fs::write(&lock, "another writer").unwrap();
    repo.abort_squash_merge_paths(&owned)
        .expect_err("index is locked");
    assert_eq!(
        snapshot(),
        before,
        "failed Git write must leave recovery data"
    );
    assert_eq!(fs::read(&lock).unwrap(), b"another writer");
    fs::remove_file(lock).unwrap();

    repo.abort_squash_merge_paths(&owned).unwrap();
    assert_eq!(head_id(&main), original);
    assert_eq!(fs::read(main.join(restored)).unwrap(), b"original\n");
    assert!(!main.join(added).exists());
    assert!(!msg.exists());
    assert_eq!(unrelated(), original_unrelated);
    assert_eq!(
        git_stdout(&main, &["diff", "--cached", "--name-only"]),
        neighbor
    );
    assert_eq!(git_stdout(&main, &["show", ":fresha.txt"]), "staged only");
}

fn pending_squash(root: &Path, label: &str) -> PathBuf {
    let repo = init_repo(root);
    fs::write(repo.join("draft"), format!("{label} original\n")).unwrap();
    run_git(&repo, &["add", "draft"]);
    run_git(&repo, &["commit", "-m", "track draft"]);
    run_git(&repo, &["checkout", "-b", "incoming"]);
    fs::write(repo.join("base.txt"), format!("{label} modified\n")).unwrap();
    fs::write(repo.join("added"), format!("{label} added\n")).unwrap();
    run_git(&repo, &["add", "base.txt", "added"]);
    run_git(&repo, &["commit", "-m", "incoming changes"]);
    run_git(&repo, &["checkout", "main"]);
    run_git(&repo, &["merge", "--squash", "incoming"]);
    fs::write(repo.join("draft"), format!("{label} staged\n")).unwrap();
    run_git(&repo, &["add", "draft"]);
    fs::write(repo.join("draft"), format!("{label} unstaged\n")).unwrap();
    fs::write(repo.join("notes"), format!("{label} untracked\n")).unwrap();
    repo
}

fn pending_files(repo: &Path) -> [Vec<u8>; 6] {
    [
        ".git/index",
        ".git/SQUASH_MSG",
        "base.txt",
        "added",
        "draft",
        "notes",
    ]
    .map(|file| fs::read(repo.join(file)).unwrap())
}

#[test]
fn scoped_squash_abort_refuses_redirected_repository_targets() {
    const CHILD: &str = "GITCOMET_SCOPED_SQUASH_REDIRECT_TEST";
    if let Ok(key) = std::env::var(CHILD) {
        let root = std::env::current_dir().unwrap();
        let selected = root.join("main");
        let other = root.join("other/main");
        assert_eq!(
            fs::read(other.join("notes")).unwrap(),
            b"neighbor untracked\n"
        );
        assert_eq!(
            fs::read(selected.join("notes")).unwrap(),
            b"selected untracked\n"
        );
        let repo = GixBackend.open(&selected).expect("open selected worktree");
        let result = repo.abort_squash_merge_paths(&["base.txt".into(), "added".into()]);
        assert_eq!(
            fs::read(other.join("base.txt")).unwrap(),
            b"neighbor modified\n",
            "{key}"
        );
        assert_eq!(
            fs::read(other.join("added")).unwrap(),
            b"neighbor added\n",
            "{key}"
        );
        let error = result.expect_err("redirected squash abort").to_string();
        assert!(
            error.contains(&key),
            "unexpected refusal for {key}: {error}"
        );
        assert!(!error.contains(root.to_string_lossy().as_ref()));
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let selected = pending_squash(dir.path(), "selected");
    let other = pending_squash(&dir.path().join("other"), "neighbor");
    let snapshot = |repo: &Path| (head_id(repo), pending_files(repo));
    let before = (snapshot(&selected), snapshot(&other));
    let other_git = other.join(".git");
    let child = || {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        crate::test_git_env::apply(&mut cmd);
        cmd.current_dir(dir.path());
        cmd
    };
    let check = |key: &str, cmd: &mut std::process::Command| {
        gitcomet_core::test_support::child_test::run(
            cmd.env(CHILD, key),
            module_path!(),
            "scoped_squash_abort_refuses_redirected_repository_targets",
        );
        assert_eq!((snapshot(&selected), snapshot(&other)), before, "{key}");
    };
    for (key, value) in [
        ("GIT_WORK_TREE", other.clone()),
        ("GIT_DIR", other_git.clone()),
        ("GIT_COMMON_DIR", other_git.clone()),
        ("GIT_INDEX_FILE", other_git.join("index")),
        ("GIT_OBJECT_DIRECTORY", other_git.join("objects")),
        (
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            other_git.join("objects"),
        ),
        ("GIT_NAMESPACE", "other".into()),
        (
            "GIT_CONFIG_PARAMETERS",
            "'core.worktree=../../other/main'".into(),
        ),
    ] {
        check(key, child().env(key, value));
    }
    check(
        "GIT_DIR",
        child()
            .env("GIT_DIR", &other_git)
            .env("GIT_WORK_TREE", &other),
    );
    check(
        "GIT_CONFIG_COUNT",
        child()
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.worktree")
            .env("GIT_CONFIG_VALUE_0", &other),
    );
    run_git(&selected, &["config", "core.worktree", "../../other/main"]);
    check("core.worktree", &mut child());
}

#[test]
fn scoped_squash_abort_targets_only_the_selected_linked_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let main = pending_squash(dir.path(), "main");
    let linked = dir.path().join("linked worktree");
    add_branch_worktree(&main, &linked, "linked");
    run_git(&linked, &["merge", "--squash", "incoming"]);
    let msg = linked.join(git_stdout(
        &linked,
        &["rev-parse", "--git-path", "SQUASH_MSG"],
    ));
    assert!(msg.is_file());
    let main_state = || (head_id(&main), pending_files(&main));
    let before = main_state();
    let original = head_id(&linked);
    let repo = GixBackend.open(&linked).unwrap();
    repo.abort_squash_merge_paths(&["base.txt".into(), "added".into()])
        .unwrap();
    assert_eq!(head_id(&linked), original);
    assert_eq!(
        fs::read(linked.join("base.txt")).unwrap(),
        b"line1\nline2\n"
    );
    assert!(!linked.join("added").exists());
    assert!(!msg.exists());
    assert_eq!(git_stdout(&linked, &["status", "--porcelain"]), "");
    assert_eq!(main_state(), before);
}
