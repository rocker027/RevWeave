use super::*;
use gitcomet_core::domain::{
    CommitId, FileConflictKind, FileStatus, RepoSpec, Submodule, SubmoduleStatus,
};

fn entry(path: &str, kind: FileStatusKind) -> FileStatus {
    FileStatus {
        path: path.into(),
        kind,
        conflict: None,
    }
}

fn repository(staged: Vec<FileStatus>, worktree: Vec<FileStatus>) -> RepoState {
    let mut repo = RepoState::new_opening(
        RepoId(10),
        RepoSpec {
            workdir: "review".into(),
        },
    );
    repo.staged_status = Loadable::Ready(Arc::new(staged));
    repo.worktree_status = Loadable::Ready(Arc::new(worktree));
    repo.submodules = Loadable::Ready(Arc::new(vec![]));
    repo
}

fn module(path: &str) -> Submodule {
    Submodule {
        path: path.into(),
        recorded_head: CommitId("a".repeat(40).into()),
        checked_out_head: None,
        status: SubmoduleStatus::HeadMismatch,
    }
}

#[test]
fn discard_review_all_uses_only_the_snapshot_that_was_shown() {
    use FileStatusKind::{Modified, Untracked};
    let mut repo = repository(
        vec![],
        vec![
            entry("module", Modified),
            entry("restore", Modified),
            entry("delete", Untracked),
        ],
    );
    repo.submodules = Loadable::Ready(Arc::new(vec![module("module")]));
    let plan = Plan::all(&repo).unwrap();
    assert!(plan.same_worktree(&repo));
    assert_eq!(plan.skipped_submodules, 1);
    assert_eq!(plan.path(&plan.items[0]), Path::new("delete"));
    assert_eq!(plan.path(&plan.items[1]), Path::new("restore"));
    let mut refreshed = repo.clone();
    refreshed.submodules = Loadable::Ready(Arc::new(vec![module("restore")]));
    assert!(!plan.same_worktree(&refreshed));
    assert_ne!(Plan::all(&refreshed).unwrap(), plan);

    // Same size and revision, different files. A later snapshot may be
    // re-reviewed but can never be indexed by the earlier dialog.
    repo.worktree_status = Loadable::Ready(Arc::new(vec![
        entry("module", Modified),
        entry("new", Modified),
        entry("other", Untracked),
    ]));
    assert!(!plan.same_worktree(&repo));
    assert_ne!(Plan::all(&repo).unwrap(), plan);
    let targets = plan.reviewed_targets();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].entry, entry("restore", Modified));
    assert_eq!(targets[1].entry, entry("delete", Untracked));
    assert!(
        targets
            .iter()
            .all(|t| t.area == DiffArea::Unstaged && t.submodule.is_none())
    );
}

#[test]
fn discard_review_single_matches_the_same_file_in_a_batch() {
    use FileStatusKind::{Added, Modified};
    let repo = repository(
        vec![entry("file", Added), entry("other", Added)],
        vec![entry("file", Modified)],
    );
    let single = Plan::from_paths(&repo, DiffArea::Staged, vec!["file".into()]).unwrap();
    let batch =
        Plan::from_paths(&repo, DiffArea::Staged, vec!["file".into(), "other".into()]).unwrap();
    assert_eq!(single.reviewed_targets()[0], batch.reviewed_targets()[0]);
    assert_eq!(single.items[0].action, Action::Restore);
    assert_eq!(
        Plan::from_paths(&repo, DiffArea::Unstaged, vec!["other".into()]),
        Err(Problem::Missing),
    );
}

#[test]
#[ignore = "review and confirmation preparation timing probe"]
fn timing_discard_preparation() {
    use std::time::Instant;
    for (n, modules) in [(200, 0), (50_000, 64)] {
        let mut repo = repository(
            vec![],
            (0..n)
                .map(|i| {
                    entry(
                        &format!("src/file-{i:05}"),
                        if i >= modules && i % 4 == 1 {
                            FileStatusKind::Untracked
                        } else {
                            FileStatusKind::Modified
                        },
                    )
                })
                .collect(),
        );
        let entries = repo.worktree_status_entries().unwrap();
        repo.submodules = Loadable::Ready(Arc::new(
            entries[..modules]
                .iter()
                .map(|f| module(f.path.to_str().unwrap()))
                .collect(),
        ));
        for sample in 0..12 {
            let start = Instant::now();
            let plan = Plan::all(&repo).unwrap();
            let plan_us = start.elapsed().as_micros();
            let start = Instant::now();
            assert!(plan.same_worktree(&repo));
            let message = plan.message(repo.id, repo.lifetime_id());
            let message_us = start.elapsed().as_micros();
            let Msg::DiscardReviewed { targets, .. } = message else {
                panic!("missing review")
            };
            assert_eq!(plan.skipped_submodules, modules);
            assert_eq!(targets.len(), n - modules);
            assert!(
                targets
                    .iter()
                    .map(|t| &t.entry)
                    .eq(&repo.worktree_status_entries().unwrap()[modules..])
            );
            assert!(
                plan.items
                    .iter()
                    .all(|item| plan.path(item) == targets[item.target].entry.path)
            );
            eprintln!(
                "discard_preparation files={n} modules={modules} sample={sample} plan_us={plan_us} message_us={message_us} eligible={}",
                targets.len()
            );
        }
    }
}

#[test]
fn discard_review_puts_deletions_first_but_keeps_the_reviewed_order_for_git() {
    use FileStatusKind::{Added, Modified};
    let repo = repository(
        vec![
            entry("a/file", Added),
            entry("b/file", Added),
            entry("c/file", Modified),
        ],
        vec![entry("a/file", Modified)],
    );
    let plan = Plan::from_paths(
        &repo,
        DiffArea::Staged,
        vec!["a/file".into(), "b/file".into(), "c/file".into()],
    )
    .unwrap();
    assert_eq!(
        (plan.items.len(), plan.deletions, plan.skipped_staged),
        (2, 1, 1)
    );
    assert_eq!(plan.items[0].action, Action::RemoveAdded);
    assert_eq!(plan.items[0].target, 1);
    assert_eq!(plan.items[1].action, Action::Restore);
    assert_eq!(plan.items[1].target, 0);
    assert_eq!(
        plan.summary(Language::English),
        "2 files affected, including 1 to delete."
    );
    assert_eq!(
        plan.action_label(Language::TraditionalChinese),
        "捨棄並刪除"
    );
    let notes = plan.notes(Language::TraditionalChinese).join(" ");
    assert!(notes.contains("暫存區與磁碟") && notes.contains("略過 1 個"));
    assert!(
        plan.notes(Language::English)
            .join(" ")
            .contains("Unstage first")
    );
    let Msg::DiscardReviewed {
        repo_id,
        targets,
        lifetime,
    } = plan.message(repo.id, repo.lifetime_id())
    else {
        panic!("missing review");
    };
    assert_eq!(repo_id, repo.id);
    assert_eq!(lifetime, repo.lifetime_id());
    assert!(Arc::ptr_eq(&targets, &plan.reviewed_targets()));
    assert_eq!(targets[0].entry, entry("a/file", Modified));
    assert_eq!(targets[0].area, DiffArea::Unstaged);
    assert_eq!(targets[1].entry, entry("b/file", Added));
    assert_eq!(targets[1].area, DiffArea::Staged);
}

#[test]
fn discard_review_warns_when_ours_would_remove_a_conflict() {
    use FileConflictKind::*;
    for (conflict, deletes) in [
        (BothDeleted, true),
        (AddedByThem, true),
        (DeletedByUs, true),
        (AddedByUs, false),
        (DeletedByThem, false),
        (BothAdded, false),
        (BothModified, false),
    ] {
        let mut file = entry("conflicted", FileStatusKind::Conflicted);
        file.conflict = Some(conflict);
        let repo = repository(vec![], vec![file.clone()]);
        let plan = Plan::from_paths(&repo, DiffArea::Unstaged, vec!["conflicted".into()]).unwrap();
        assert_eq!(plan.reviewed_targets()[0].entry, file);
        assert_eq!(plan.items[0].action.deletes(), deletes);
        assert_eq!(plan.deletions, usize::from(deletes));
        assert_eq!(
            plan.action_label(Language::English),
            if deletes { "Delete" } else { "Discard" }
        );
        assert!(plan.notes(Language::English)[0].contains("ours"));
        assert!(plan.notes(Language::TraditionalChinese)[0].contains("我方"));
    }
}

#[test]
fn discard_review_rejects_missing_or_duplicate_paths_and_conflicted_modules() {
    let mut repo = repository(vec![], vec![entry("module", FileStatusKind::Modified)]);
    for paths in [
        vec!["unknown".into()],
        vec!["module".into(), "module".into()],
    ] {
        assert!(Plan::from_paths(&repo, DiffArea::Unstaged, paths).is_err());
    }
    let module = Submodule {
        path: "module".into(),
        recorded_head: CommitId("a".repeat(40).into()),
        checked_out_head: Some(CommitId("b".repeat(40).into())),
        status: SubmoduleStatus::HeadMismatch,
    };
    repo.submodules = Loadable::Ready(Arc::new(vec![module.clone()]));
    let read = |repo: &RepoState| Plan::from_paths(repo, DiffArea::Unstaged, vec!["module".into()]);
    let plan = read(&repo).unwrap();
    assert_eq!(plan.items[0].action, Action::ResetSubmodule);
    assert_eq!(
        plan.reviewed_targets()[0].submodule.as_deref(),
        Some(&module)
    );
    assert!(plan.notes(Language::English)[0].contains("may be lost"));
    repo.worktree_status =
        Loadable::Ready(Arc::new(vec![entry("module", FileStatusKind::Conflicted)]));
    assert_eq!(read(&repo), Err(Problem::ConflictedSubmodule));
    repo.worktree_status = Loadable::Ready(Arc::new(Vec::new()));
    repo.staged_status = Loadable::Ready(Arc::new(vec![
        entry("file", FileStatusKind::Added),
        entry("module", FileStatusKind::Added),
    ]));
    assert_eq!(
        Plan::from_paths(
            &repo,
            DiffArea::Staged,
            vec!["file".into(), "module".into()]
        ),
        Err(Problem::AddedSubmodule)
    );
    assert!(
        Problem::AddedSubmodule
            .message(Language::TraditionalChinese)
            .contains(".gitmodules")
    );
}

#[test]
fn discard_review_escapes_unusual_names_without_changing_the_git_target() {
    let ordinary = "src/目錄/兩 字.txt";
    assert_eq!(path_label(Path::new(ordinary)).as_ref(), ordinary);
    for name in [
        "leading\nOK",
        "ab\tcd",
        "safe\u{202e}txt",
        "a\u{2066}b",
        "zero\u{200b}width",
        "a\\nb",
        "name\"",
    ] {
        let label = path_label(Path::new(name));
        assert_ne!(label.as_ref(), name);
        assert!(!label.contains(['\n', '\t', '\u{202e}', '\u{2066}', '\u{200b}']));
        let repo = repository(vec![], vec![entry(name, FileStatusKind::Untracked)]);
        let plan = Plan::from_paths(&repo, DiffArea::Unstaged, vec![name.into()]).unwrap();
        assert_eq!(plan.reviewed_targets()[0].entry.path.as_os_str(), name);
        assert_eq!(plan.action_label(Language::TraditionalChinese), "刪除");
        assert!(plan.notes(Language::English)[0].contains("Trash"));
    }
    assert_ne!(
        path_label(Path::new("a\nb")),
        path_label(Path::new("a\\nb"))
    );
}

#[cfg(unix)]
#[test]
fn discard_review_distinguishes_invalid_utf8_names() {
    use std::os::unix::ffi::OsStrExt;
    let show = |bytes: &[u8]| path_label(Path::new(std::ffi::OsStr::from_bytes(bytes)));
    assert_ne!(show(b"file-\xff"), show(b"file-\xfe"));
    assert_ne!(show(b"file-\xff"), show("file-�".as_bytes()));
}
