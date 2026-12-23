use super::super::take_worktree_reads_for_tests;
use super::*;
use crate::repo::RacyClockSkew;
use crate::test_support::{git_success, init_test_repo, open_repo, write_file};
use gitcomet_core::domain::LineStats;
use std::{path::Path, time::Duration};

fn entry(path: impl AsRef<Path>) -> FileStatus {
    FileStatus {
        path: path.as_ref().into(),
        kind: FileStatusKind::Untracked,
        conflict: None,
    }
}

#[test]
fn concurrent_counts_match_serial_conversions_and_reuse_only_trusted_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_test_repo(dir);
    write_file(
        dir,
        ".gitattributes",
        "*.data text=auto ident\n*.wide working-tree-encoding=UTF-16LE-BOM\n",
    );
    git_success(dir, &["add", "."]);
    git_success(dir, &["commit", "-m", "attributes"]);
    let mut files = Vec::new();
    for i in 0..MIN_FILES {
        let name = format!("dir-{}/item-{i}.data", i % 7);
        write_file(
            dir,
            &name,
            if i % 3 == 0 {
                "\0binary"
            } else {
                "one\r\n$Id: here $\r\nthree"
            },
        );
        files.push(entry(name));
    }
    let wide: Vec<_> = [0xff, 0xfe]
        .into_iter()
        .chain("a\nb\n".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    std::fs::write(dir.join("utf.wide"), wide).unwrap();
    write_file(dir, "large", &"a\n".repeat(SMALL_FILE as usize / 2 + 1));
    std::fs::File::create(dir.join("too-large"))
        .unwrap()
        .set_len(super::super::COMMIT_STATS_MAX_BLOB_BYTES as u64 + 1)
        .unwrap();
    files.extend(["large", "too-large", "missing", "utf.wide"].map(entry));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("large", dir.join("link")).unwrap();
        files.push(entry("link"));
    }
    let _clock = RacyClockSkew::set(Duration::from_secs(30));
    let token = CancellationToken::new();
    let serial = open_repo(dir);
    let expected: std::collections::HashMap<_, _> = files
        .chunks(MIN_FILES - 1)
        .flat_map(|part| {
            serial
                .line_stats_for_entries_impl(part, &token)
                .unwrap()
                .unstaged
        })
        .collect();
    let opened = open_repo(dir);
    take_worktree_reads_for_tests();
    let first = opened.line_stats_for_entries_impl(&files, &token).unwrap();
    assert_eq!(take_worktree_reads_for_tests(), MIN_FILES + 2);
    assert_eq!(first.unstaged.len(), expected.len());
    for (path, stats) in expected {
        assert_eq!(first.unstaged[&path], stats, "{}", path.display());
    }
    assert_eq!(first.unstaged[Path::new("utf.wide")].additions, Some(2));
    assert_eq!(
        first.unstaged[Path::new("large")].additions,
        Some((SMALL_FILE / 2 + 1) as u32)
    );
    for name in ["too-large", "missing"] {
        assert_eq!(first.unstaged[Path::new(name)], LineStats::UNKNOWN);
    }
    let second = opened.line_stats_for_entries_impl(&files, &token).unwrap();
    assert_eq!(first, second);
    assert_eq!(
        take_worktree_reads_for_tests(),
        if cfg!(unix) { 0 } else { MIN_FILES + 2 }
    );
    write_file(dir, "missing", "now present\n");
    let edited = opened.line_stats_for_entries_impl(&files, &token).unwrap();
    assert_eq!(edited.unstaged[Path::new("missing")].additions, Some(1));
}

#[test]
fn each_helper_observes_the_read_clock_and_stops_on_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_test_repo(dir);
    let entries: Vec<_> = (0..16)
        .map(|i| {
            let name = format!("f{i}");
            write_file(dir, &name, "one\ntwo\n");
            entry(name)
        })
        .collect();
    let opened = open_repo(dir);
    let repo = opened.status_repo();
    let token = CancellationToken::new();
    let mut reader = WorktreeReader::new(&repo, dir);
    #[cfg(unix)]
    let _clock = RacyClockSkew::set_for_path(dir.join("f14"), Duration::from_secs(30));
    take_worktree_reads_for_tests();
    let slots = read_batch(&mut reader, &entries, &LineStatsMemo::default(), &token, 4);
    assert_eq!(take_worktree_reads_for_tests(), entries.len());
    for (i, slot) in slots.into_iter().enumerate() {
        let (id, added) = slot.expect("completed read");
        assert_eq!(id.is_some(), cfg!(unix) && i == 14);
        assert_eq!(added.stats().additions, Some(2));
    }
    token.cancel();
    let slots = read_batch(&mut reader, &entries, &LineStatsMemo::default(), &token, 4);
    assert!(slots.iter().all(Option::is_none));
    assert_eq!(take_worktree_reads_for_tests(), 0);
}

#[test]
fn tracked_entries_and_competing_readers_keep_serial_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_test_repo(dir);
    write_file(dir, "in-index", "tracked\n");
    git_success(dir, &["add", "in-index"]);
    let opened = open_repo(dir);
    let repo = opened.status_repo();
    let index = repo.index_or_empty().unwrap();
    let mut reader = WorktreeReader::new(&repo, dir);
    let token = CancellationToken::new();
    let memo = MemoScan::default();
    let mut entries = vec![entry("not-yet-present"); MIN_FILES];
    entries[1] = entry("in-index");
    assert!(prepare(&mut reader, &index, &entries, &memo, &token).is_none());
    entries[1] = entry("modified");
    entries[1].kind = FileStatusKind::Modified;
    assert!(prepare(&mut reader, &index, &entries, &memo, &token).is_none());
    entries[1] = entry("another");
    let _held = READERS.lock().unwrap();
    assert!(prepare(&mut reader, &index, &entries, &memo, &token).is_none());
}

#[cfg(unix)]
#[test]
fn clean_drivers_run_once_in_order_and_lfs_payloads_stay_unread() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_test_repo(dir);
    write_file(
        dir,
        ".gitattributes",
        "*.custom filter=strip\n*.payload filter=lfs\n",
    );
    git_success(dir, &["add", "."]);
    git_success(dir, &["commit", "-m", "attributes"]);
    let marker = |name: &str| {
        gitcomet_core::text_utils::shell_single_quote(&dir.join(name).to_string_lossy())
    };
    git_success(
        dir,
        &[
            "config",
            "filter.strip.clean",
            &format!("echo %f >> {}; tr -d '\\000'", marker("invocations")),
        ],
    );
    git_success(
        dir,
        &[
            "config",
            "filter.lfs.clean",
            &format!("touch {}; cat", marker("ran-lfs")),
        ],
    );
    let mut entries: Vec<_> = (0..MIN_FILES)
        .map(|i| entry(format!("absent-{i}")))
        .collect();
    for (i, name) in [
        (1, "first.custom"),
        (MIN_FILES / 2, "second.custom"),
        (MIN_FILES - 1, "big.payload"),
    ] {
        write_file(dir, name, "a\n\0b\n");
        entries[i] = entry(name);
    }
    let token = CancellationToken::new();
    let opened = open_repo(dir);
    let repo = opened.status_repo();
    let mut reader = WorktreeReader::new(&repo, dir);
    assert!(
        prepare(
            &mut reader,
            &repo.index_or_empty().unwrap(),
            &entries,
            &MemoScan::default(),
            &token
        )
        .is_none()
    );
    let result = opened
        .line_stats_for_entries_impl(&entries, &token)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("invocations")).unwrap(),
        "first.custom\nsecond.custom\n"
    );
    assert!(!dir.join("ran-lfs").exists());
    assert_eq!(
        result.unstaged[Path::new("first.custom")].additions,
        Some(2)
    );
    assert_eq!(
        result.unstaged[Path::new("big.payload")],
        LineStats::UNKNOWN
    );
}

#[cfg(unix)]
#[test]
fn resuming_a_partial_scan_rechecks_known_paths_and_reads_only_misses() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_test_repo(dir);
    let mut files = Vec::new();
    for i in 0..MIN_FILES {
        let name = format!("item-{i}");
        write_file(dir, &name, "old\n");
        files.push(entry(name));
    }
    let _clock = RacyClockSkew::set(Duration::from_secs(30));
    let token = CancellationToken::new();
    let repo = open_repo(dir);
    let known = [files[1].clone(), files[MIN_FILES - 2].clone()];
    repo.line_stats_for_entries_impl(&known, &token).unwrap();
    write_file(dir, "item-1", "new\nline\n");
    take_worktree_reads_for_tests();
    let result = repo.line_stats_for_entries_impl(&files, &token).unwrap();
    assert_eq!(take_worktree_reads_for_tests(), MIN_FILES - 1);
    assert_eq!(result.unstaged[&known[0].path].additions, Some(2));
    assert_eq!(result.unstaged[&known[1].path].additions, Some(1));
}
