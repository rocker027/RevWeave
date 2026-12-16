use super::*;
use crate::test_support::{git_stdout, git_success, init_test_repo, open_repo, write_file};
use gitcomet_core::services::GitRepository;

#[test]
fn change_search_keeps_data_literal_and_distinguishes_edits_from_count_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path();
    init_test_repo(path);
    let put = |name: &str, contents: &str, title: &str| {
        write_file(path, name, contents);
        git_success(path, &["add", "--", name]);
        git_success(path, &["commit", "-m", title]);
    };
    let needle = "--foo.*[a](b)+$";
    put("a.txt", "--foo.*[a](b)+$ = a\n", "add");
    put("a.txt", "--foo.*[a](b)+$ = b\n", "change");
    put("a.txt", "--foo.*[a](b)+$ = b\n--fooab\n", "decoy");
    git_success(path, &["checkout", "-b", "topic"]);
    put("other file", needle, "other");
    git_success(path, &["checkout", "-"]);
    let before = git_stdout(path, &["rev-parse", "HEAD"]);
    let opened = open_repo(path);
    let token = CancellationToken::new();
    let mut query = ChangeQuery {
        text: needle.into(),
        ..Default::default()
    };
    let find = |q: &ChangeQuery| {
        opened
            .search_changes(q, &token)
            .unwrap()
            .commits
            .into_iter()
            .map(|r| r.subject)
            .collect::<Vec<_>>()
    };
    assert_eq!(find(&query), ["change", "add"]);
    query.mode = ChangeMatch::OccurrenceCount;
    assert_eq!(find(&query), ["add"]);
    query.all_local_branches = true;
    query.path = Some("other file".into());
    assert_eq!(find(&query), ["other"]);
    for literal in ["*.txt", ":(glob)*", "--all"] {
        query.path = Some(literal.into());
        assert!(find(&query).is_empty());
    }
    for invalid in ["/absolute", "../outside", "a/../b", "x\0x", ""] {
        query.path = Some(invalid.into());
        assert!(
            opened.search_changes(&query, &token).is_err(),
            "{invalid:?}"
        );
    }
    query.path = None;
    for invalid in ["", "x\nx", "x\0x", &"x".repeat(1025)] {
        query.text = invalid.into();
        assert!(
            opened.search_changes(&query, &token).is_err(),
            "{invalid:?}"
        );
    }
    query.text = "--output=bad".into();
    assert!(find(&query).is_empty());
    assert!(!path.join("bad").exists());
    token.cancel();
    assert!(matches!(
        opened.search_changes(&query, &token).unwrap_err().kind(),
        ErrorKind::Cancelled
    ));
    assert_eq!(git_stdout(path, &["rev-parse", "HEAD"]), before);
    assert!(git_stdout(path, &["status", "--porcelain"]).is_empty());
}

#[test]
fn change_search_bounds_the_output_and_rejects_malformed_commit_ids() {
    let record = format!("{}\0subject\0", "e".repeat(40));
    let rows = parse(record.repeat(MAX_RESULTS + 1).as_bytes()).unwrap();
    assert_eq!(rows.commits.len(), MAX_RESULTS);
    assert!(rows.truncated);
    assert!(!parse(record.as_bytes()).unwrap().truncated);
    assert!(parse(&b""[..]).unwrap().commits.is_empty());
    assert!(parse(&b"HEAD\0subject\0"[..]).is_err());
    assert!(parse(format!("{}\0incomplete", "a".repeat(40)).as_bytes()).is_err());
    assert!(parse(&vec![0u8; MAX_BYTES as usize + 1][..]).is_err());
}
