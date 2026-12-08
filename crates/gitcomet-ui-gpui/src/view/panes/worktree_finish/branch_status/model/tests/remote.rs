//! Remote-only rows: which remote branches get a row of their own, how they
//! lock, and how their deletion is kept apart from local deletion.

use super::*;
use gitcomet_core::domain::Upstream;

fn tracking(name: &str, fill: char, remote: &str, upstream: &str) -> Branch {
    Branch {
        upstream: Some(Upstream {
            remote: remote.into(),
            branch: upstream.into(),
        }),
        ..branch(name, fill)
    }
}

fn labels(repo: &RepoState) -> Vec<String> {
    remote_only_branches(repo)
        .into_iter()
        .map(|branch| branch.label)
        .collect()
}

#[test]
fn only_remote_branches_no_local_branch_stands_for_get_a_row() {
    let repo = repo(
        vec![
            tracking("topic", 'a', "origin", "topic"),
            tracking("renamed", 'a', "origin", "old-name"),
            branch("same", 'a'),
            branch("origin/clash", 'a'),
        ],
        &[
            ("origin", "HEAD", 'b'),
            ("origin", "topic", 'b'),
            ("origin", "old-name", 'b'),
            ("origin", "same", 'b'),
            ("origin", "clash", 'b'),
            ("origin", "feature", 'c'),
            ("upstream", "topic", 'd'),
            ("upstream", "extra", 'e'),
        ],
    );

    assert_eq!(
        labels(&repo),
        ["origin/feature", "upstream/extra"],
        "a local branch's name stands for that name on every remote"
    );
}

#[test]
fn remote_rows_are_measured_with_local_rows_and_go_stale_when_the_remote_moves() {
    let mut repo = repo(vec![branch("old", 'c')], &[("origin", "gone", 'd')]);
    let base = BaseOption {
        refname: "refs/remotes/origin/main".into(),
        label: "origin/main".into(),
        tip: commit('a'),
    };
    let tips = measured_tips(&repo);
    assert_eq!(
        tips,
        [
            ("old".to_owned(), commit('c')),
            ("origin/gone".to_owned(), commit('d'))
        ]
    );
    measured(
        &mut repo,
        &base,
        vec![status("old", 'c', 0, 3), status("origin/gone", 'd', 0, 2)],
    );
    assert!(measurement_is_current(&repo, &base, &measured_tips(&repo)).is_some());

    repo.remote_branches = Loadable::Ready(Arc::new(vec![RemoteBranch {
        remote: "origin".into(),
        name: "gone".into(),
        target: commit('e'),
    }]));

    assert!(measurement_is_current(&repo, &base, &measured_tips(&repo)).is_none());
}

#[test]
fn a_remote_row_locks_only_as_the_base_or_a_protected_trunk() {
    let repo = repo(
        vec![branch("work", 'b')],
        &[
            ("origin", "main", 'a'),
            ("origin", "dev", 'a'),
            ("origin", "feature", 'c'),
        ],
    );
    let state = AppState::test_default();
    let lock = |name: &str| {
        row_lock(
            &state,
            &repo,
            "refs/remotes/origin/main",
            &status(name, 'a', 0, 1),
        )
    };

    assert_eq!(lock("origin/main"), Some(RowLock::Base));
    assert_eq!(lock("origin/dev"), Some(RowLock::Protected));
    assert_eq!(lock("origin/feature"), None);
}

#[test]
fn checked_remote_rows_leave_the_local_batch_for_a_guarded_remote_batch() {
    let repo = repo(
        vec![branch("work", 'b'), branch("old", 'c')],
        &[("origin", "gone", 'd'), ("origin", "wip", 'e')],
    );
    let state = AppState::test_default();
    let statuses = vec![
        status("old", 'c', 0, 4),
        status("origin/gone", 'd', 0, 2),
        status("origin/wip", 'e', 3, 1),
    ];
    let checked: BTreeSet<String> = ["old", "origin/gone", "origin/wip"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let base = "refs/remotes/origin/main";

    let local = deletion_batch(&state, &repo, base, &statuses, &checked, false);
    let remote = remote_deletion_batch(&state, &repo, base, &statuses, &checked, false);

    assert_eq!(local, [deletion("old", 'c', false, None)]);
    assert_eq!(remote.len(), 1, "the diverged remote row needs the switch");
    assert_eq!(remote[0].branch.remote, "origin");
    assert_eq!(remote[0].branch.branch, "gone");
    assert_eq!(remote[0].branch.tip, commit('d'));
    assert!(!remote[0].unmerged);

    let unmerged = remote_deletion_batch(&state, &repo, base, &statuses, &checked, true);
    assert_eq!(unmerged.len(), 2);
    assert!(
        unmerged[1].unmerged,
        "origin/wip has commits the base lacks"
    );
}

#[test]
fn the_guard_is_the_measured_tip_not_the_current_tracking_ref() {
    let repo = repo(vec![], &[("origin", "gone", 'f')]);
    let state = AppState::test_default();
    let statuses = vec![status("origin/gone", 'd', 0, 2)];
    let checked: BTreeSet<String> = ["origin/gone".to_owned()].into();

    let remote = remote_deletion_batch(
        &state,
        &repo,
        "refs/remotes/origin/main",
        &statuses,
        &checked,
        false,
    );

    assert_eq!(remote[0].branch.tip, commit('d'));
}

#[test]
fn the_one_click_cleanup_never_includes_remote_rows() {
    let repo = repo(vec![branch("work", 'b')], &[("origin", "gone", 'd')]);
    let state = AppState::test_default();
    let statuses = vec![status("old", 'c', 0, 4), status("origin/gone", 'd', 0, 2)];

    let names = deletable_names(&state, &repo, "refs/remotes/origin/main", &statuses);

    assert_eq!(names, ["old"]);
}

#[test]
fn a_remote_row_has_no_upstream_unpushed_count_or_worktree() {
    let mut repo = repo(vec![branch("work", 'b')], &[("origin", "gone", 'd')]);
    repo.worktrees = Loadable::Ready(Arc::new(vec![worktree("/tmp/w", "gone", 'd')]));

    assert!(upstream_info(&repo, "origin/gone").is_none());
    assert_eq!(unpushed(&repo, "origin/gone"), 0);
    assert!(holding_worktree(&repo, "origin/gone").is_none());
}

#[test]
fn two_remote_branches_with_the_same_label_get_no_row() {
    let repo = repo(
        vec![],
        &[("a/b", "x", 'a'), ("a", "b/x", 'b'), ("a", "solo", 'c')],
    );

    assert_eq!(labels(&repo), ["a/solo"]);
    assert!(remote_only(&repo, "a/b/x").is_none());
    assert_eq!(
        remote_only(&repo, "a/solo").map(|b| b.branch),
        Some("solo".into())
    );
}

#[test]
fn the_per_row_lookup_agrees_with_the_listed_rows() {
    let repo = repo(
        vec![
            tracking("topic", 'a', "origin", "topic"),
            branch("same", 'a'),
            branch("origin/clash", 'a'),
        ],
        &[
            ("origin", "HEAD", 'b'),
            ("origin", "topic", 'b'),
            ("origin", "same", 'b'),
            ("origin", "clash", 'b'),
            ("origin", "feature", 'c'),
        ],
    );
    let listed = labels(&repo);

    for name in [
        "origin/HEAD",
        "origin/topic",
        "origin/same",
        "origin/clash",
        "origin/feature",
        "topic",
    ] {
        assert_eq!(
            remote_only(&repo, name).is_some(),
            listed.iter().any(|label| label == name),
            "{name}"
        );
    }
}

#[test]
fn a_local_row_turning_into_the_remote_row_at_the_same_tip_changes_the_request_key() {
    let base = BaseOption {
        refname: "refs/remotes/origin/main".into(),
        label: "origin/main".into(),
        tip: commit('a'),
    };
    let with_local = repo(
        vec![branch("origin/topic", 'c')],
        &[("origin", "topic", 'c')],
    );
    let remote_only_now = repo(vec![], &[("origin", "topic", 'c')]);
    let tips = measured_tips(&with_local);
    assert_eq!(
        tips,
        measured_tips(&remote_only_now),
        "same names and tips on both sides"
    );

    assert_ne!(
        request_key(&with_local, &base, &tips),
        request_key(&remote_only_now, &base, &tips),
        "a check on the local row must be cleared once the row is remote"
    );
}

#[test]
fn each_row_is_marked_local_worktree_or_remote_only() {
    let mut repo = repo(
        vec![branch("work", 'b'), branch("held", 'c')],
        &[("origin", "gone", 'd')],
    );
    repo.worktrees = Loadable::Ready(Arc::new(vec![worktree("/tmp/held", "held", 'c')]));

    assert_eq!(row_kind(&repo, "work"), RowKind::Local);
    assert_eq!(
        row_kind(&repo, "held"),
        RowKind::Worktree(std::path::PathBuf::from("/tmp/held"))
    );
    assert_eq!(row_kind(&repo, "origin/gone"), RowKind::RemoteOnly);
}
