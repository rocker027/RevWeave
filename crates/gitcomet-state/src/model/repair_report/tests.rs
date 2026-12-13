use super::*;
use gitcomet_core::domain::CommitId;
use gitcomet_core::worktree_finish::{ConflictOperation, FinishConflictStop, FinishOperation};

fn file(path: &str, code: &str) -> WorktreeEntryDigest {
    WorktreeEntryDigest {
        path: path.into(),
        orig_path: None,
        status_code: code.into(),
        index_identity: "index".into(),
        worktree_digest: Some("digest".into()),
    }
}

fn paused() -> FinishSnapshot {
    let head = CommitId("a".repeat(40).into());
    FinishSnapshot {
        worktree_exists: true,
        head: Some(head.clone()),
        branch: Some("main".into()),
        operation: FinishOperation::Merge,
        has_merge_head: true,
        conflict_stop: Some(FinishConflictStop {
            head,
            operation: ConflictOperation::Merge {
                source: CommitId("b".repeat(40).into()),
            },
        }),
        unmerged: vec!["a".into(), "b".into()],
        dirty_entries: Some(vec![
            file("a", "u UU"),
            file("b", "u UU"),
            file("already staged", "1 M."),
            file("gone", "1 D."),
        ]),
        ignored_fingerprint: Some(IgnoredFilesFingerprint::empty_verified()),
        untracked_fingerprint: Some(IgnoredFilesFingerprint::empty_verified()),
        ..FinishSnapshot::default()
    }
}

#[test]
fn repair_report_tracks_markers_staging_renames_and_external_changes() {
    let before = paused();
    let mut after = before.clone();
    after.unmerged.remove(0);
    after.conflict_marker_paths = vec!["a".into()];
    let mut rename = file("extra\nfile", "2 R.");
    rename.orig_path = Some("prior".into());
    after.dirty_entries = Some(vec![
        file("already staged", "1 M."),
        file("b", "u UU"),
        file("a", "1 MM"),
        rename,
    ]);
    after.untracked_paths = vec!["new".into()];
    after.untracked_count = 1;
    let report = RepairReport::between(&before, &after).unwrap();
    let row = |path: &str| {
        report
            .files
            .iter()
            .find(|f| f.path == Path::new(path))
            .unwrap()
    };
    assert_eq!(report.files.len(), 6);
    assert!(row("a").markers && row("a").staged && row("a").unstaged && row("a").unresolved());
    assert!(row("b").unmerged && !row("b").staged && row("b").original);
    assert!(!row("extra\nfile").original && row("extra\nfile").staged);
    assert!(!row("prior").inspectable() && !row("gone").inspectable());
    assert!(row("new").untracked && report.has_extra_changes());
    assert_eq!(report.untracked, RepairEvidence::Changed);
    assert!(!report.incomplete());
    assert!(report.summary().contains("extra\\nfile"));
}

#[test]
fn repair_report_never_claims_resolution_for_a_different_stop_or_partial_snapshot() {
    let before = paused();
    let mut after = before.clone();
    after.conflict_stop = None;
    assert!(RepairReport::between(&before, &after).is_none());
    after = before.clone();
    after.branch = Some("replaced".into());
    assert!(RepairReport::between(&before, &after).is_none());
    after = before.clone();
    after.dirty_entries = None;
    after.unmerged.clear();
    after.untracked_fingerprint = None;
    after.ignored_fingerprint = Some(IgnoredFilesFingerprint::Unverifiable("budget".into()));
    let report = RepairReport::between(&before, &after).unwrap();
    assert!(report.incomplete() && !report.tracked_verified);
    assert!(!report.summary().contains("未發現"));
    assert!(report.files.iter().all(|f| !f.inspectable()));
}

#[test]
fn repair_report_detects_content_edits_even_with_identical_names_and_codes() {
    let before = paused();
    let mut after = before.clone();
    after.dirty_entries.as_mut().unwrap()[2].index_identity = "replacement".into();
    after.untracked_fingerprint = Some(IgnoredFilesFingerprint::Verified {
        entry_count: 1,
        digest: "new".into(),
    });
    let report = RepairReport::between(&before, &after).unwrap();
    assert_eq!(report.untracked, RepairEvidence::Changed);
    assert_eq!(report.files.len(), 3);
    assert!(
        report
            .files
            .iter()
            .any(|f| !f.original && f.path == Path::new("already staged"))
    );
    let mut outside = report.files[0].clone();
    outside.path = "../escape".into();
    assert!(!outside.inspectable());
}
