//! A review describes the work to do. A newer status may invalidate it but
//! must not silently turn a restore into a removal, or grow its scope.
use super::*;
use crate::git_cli::git_stdout;
use gitcomet_core::domain::{DiscardTarget, FileStatus, Submodule, SubmoduleStatus};

fn target(entry: &FileStatus, area: DiffArea) -> DiscardTarget {
    DiscardTarget {
        entry: entry.clone(),
        area,
        submodule: None,
    }
}

#[test]
fn reviewed_discard_checks_all_paths_before_removing_any_file() {
    test_git_env::ensure_initialized();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    init_conflict_fixture(repo);
    write(repo, "first.txt", "added");
    run_git(repo, &["add", "first.txt"]);
    write(repo, "second.txt", "selected");
    let opened = GixBackend.open(repo).unwrap();
    let status = opened.status(&CancellationToken::new()).unwrap();
    let first = target(&status.staged[0], DiffArea::Staged);
    let second = target(&status.unstaged[0], DiffArea::Unstaged);
    assert_eq!(first.entry.kind, FileStatusKind::Added);
    assert_eq!(second.entry.kind, FileStatusKind::Untracked);
    let before = git_stdout(repo, &["ls-files", "--stage"]);
    let mut wrong_area = second.clone();
    wrong_area.area = DiffArea::Staged;
    let mut wrong_kind = second.clone();
    wrong_kind.entry.kind = FileStatusKind::Modified;
    let mut missing = second.clone();
    missing.entry.path = "not-present".into();
    let mut module = second.clone();
    module.submodule = Some(Box::new(Submodule {
        path: second.entry.path.clone(),
        recorded_head: CommitId("0".repeat(40).into()),
        checked_out_head: None,
        status: SubmoduleStatus::NotInitialized,
    }));
    for invalid in [first.clone(), wrong_area, wrong_kind, missing, module] {
        let error = opened
            .discard_reviewed_changes(&[first.clone(), invalid])
            .expect_err("invalid review");
        assert!(
            error.to_string().contains("review") || error.to_string().contains("Review"),
            "{error}"
        );
        assert_eq!(git_stdout(repo, &["ls-files", "--stage"]), before);
        assert_eq!(fs::read_to_string(repo.join("first.txt")).unwrap(), "added");
        assert_eq!(
            fs::read_to_string(repo.join("second.txt")).unwrap(),
            "selected"
        );
    }

    // Unrelated work created after review is left untouched. Do not turn a
    // selection into a fresh "all changes" query in the worker.
    write(repo, "later.txt", "leave alone");
    opened.discard_reviewed_changes(&[first, second]).unwrap();
    assert!(!repo.join("first.txt").exists());
    assert!(!repo.join("second.txt").exists());
    assert!(git_stdout(repo, &["ls-files", "--stage"]).is_empty());
    assert_eq!(
        fs::read_to_string(repo.join("later.txt")).unwrap(),
        "leave alone"
    );
}

#[test]
fn reviewed_discard_does_not_remove_a_staged_addition_that_was_edited_again() {
    test_git_env::ensure_initialized();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    init_conflict_fixture(repo);
    write(repo, "file.txt", "staged");
    run_git(repo, &["add", "file.txt"]);
    let opened = GixBackend.open(repo).unwrap();
    let status = opened.status(&CancellationToken::new()).unwrap();
    let removal = target(&status.staged[0], DiffArea::Staged);
    write(repo, "file.txt", "new edits");
    assert!(opened.discard_reviewed_changes(&[removal]).is_err());
    assert_eq!(
        fs::read_to_string(repo.join("file.txt")).unwrap(),
        "new edits"
    );
    assert_eq!(git_stdout(repo, &["show", ":file.txt"]), "staged");
    let status = opened.status(&CancellationToken::new()).unwrap();
    let restoration = target(&status.unstaged[0], DiffArea::Unstaged);
    opened.discard_reviewed_changes(&[restoration]).unwrap();
    assert_eq!(fs::read_to_string(repo.join("file.txt")).unwrap(), "staged");
    assert_eq!(git_stdout(repo, &["show", ":file.txt"]), "staged");
}

#[test]
fn reviewed_discard_checks_the_conflict_side_before_resolving() {
    test_git_env::ensure_initialized();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    setup_both_modified_text_conflict(repo, "conflicted.txt", "ours\n", "theirs\n");
    let opened = GixBackend.open(repo).unwrap();
    let status = opened.status(&CancellationToken::new()).unwrap();
    let actual = target(&status.unstaged[0], DiffArea::Unstaged);
    assert_eq!(actual.entry.conflict, Some(FileConflictKind::BothModified));
    let mut stale = actual.clone();
    stale.entry.conflict = Some(FileConflictKind::DeletedByUs);
    let index = git_stdout(repo, &["ls-files", "--stage"]);
    let file = repo.join("conflicted.txt");
    let contents = fs::read(&file).unwrap();
    assert!(opened.discard_reviewed_changes(&[stale]).is_err());
    assert_eq!(git_stdout(repo, &["ls-files", "--stage"]), index);
    assert_eq!(fs::read(&file).unwrap(), contents);
    opened.discard_reviewed_changes(&[actual]).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "ours\n");
    assert!(git_stdout(repo, &["ls-files", "--unmerged"]).is_empty());
}

#[test]
fn reviewed_discard_protects_unselected_files_under_a_conflicted_path() {
    test_git_env::ensure_initialized();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    setup_both_modified_text_conflict(repo, "conflicted.txt", "ours\n", "theirs\n");
    write(repo, "other.txt", "selected");
    let opened = GixBackend.open(repo).unwrap();
    let status = opened.status(&CancellationToken::new()).unwrap();
    let reviewed: Vec<_> = status
        .unstaged
        .iter()
        .map(|entry| target(entry, DiffArea::Unstaged))
        .collect();
    assert_eq!(reviewed.len(), 2);
    let index = git_stdout(repo, &["ls-files", "--stage"]);
    let file = repo.join("conflicted.txt");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let unselected = file.join("keep.txt");
    fs::write(&unselected, "unselected").unwrap();
    let result = opened.discard_reviewed_changes(&reviewed);
    assert_eq!(
        fs::read_to_string(&unselected).as_deref().ok(),
        Some("unselected"),
        "a conflict checkout must not remove an unselected file ({result:?})"
    );
    assert!(result.is_err());
    assert_eq!(git_stdout(repo, &["ls-files", "--stage"]), index);
    assert_eq!(
        fs::read_to_string(repo.join("other.txt")).unwrap(),
        "selected"
    );
}

#[cfg(unix)]
#[test]
fn reviewed_discard_preserves_literal_path_bytes() {
    test_git_env::ensure_initialized();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    init_conflict_fixture(repo);
    let chosen = "report[1]\n.txt";
    let untouched = "report1\n.txt";
    write(repo, chosen, "chosen");
    write(repo, untouched, "keep");
    let opened = GixBackend.open(repo).unwrap();
    let status = opened.status(&CancellationToken::new()).unwrap();
    let entry = status
        .unstaged
        .iter()
        .find(|s| s.path == Path::new(chosen))
        .unwrap();
    opened
        .discard_reviewed_changes(&[target(entry, DiffArea::Unstaged)])
        .unwrap();
    assert!(!repo.join(chosen).exists());
    assert_eq!(fs::read_to_string(repo.join(untouched)).unwrap(), "keep");
}
