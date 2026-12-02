use super::*;
use gitcomet_core::domain::{Branch, RemoteBranch, RepoSpec, UpstreamDivergence, Worktree};
use gitcomet_state::model::{BranchStatusState, Loadable};
use std::sync::Arc;

fn commit(fill: char) -> CommitId {
    CommitId(fill.to_string().repeat(40).into())
}

fn branch(name: &str, fill: char) -> Branch {
    Branch {
        name: name.into(),
        target: commit(fill),
        upstream: None,
        divergence: None,
    }
}

fn repo(local: Vec<Branch>, remote: &[(&str, &str, char)]) -> RepoState {
    let mut repo = RepoState::new_opening(
        RepoId(1),
        RepoSpec {
            workdir: "/tmp/branch-status".into(),
        },
    );
    repo.branches = Loadable::Ready(Arc::new(local));
    repo.remote_branches = Loadable::Ready(Arc::new(
        remote
            .iter()
            .map(|(remote, name, fill)| RemoteBranch {
                remote: (*remote).into(),
                name: (*name).into(),
                target: commit(*fill),
            })
            .collect(),
    ));
    repo.head_branch = Loadable::Ready("work".into());
    repo
}

fn status(name: &str, fill: char, ahead: usize, behind: usize) -> BranchBaseStatus {
    BranchBaseStatus {
        name: name.into(),
        tip: commit(fill),
        ahead,
        behind,
        likely_squashed: false,
    }
}

#[test]
fn base_options_list_local_then_remote_without_symbolic_head() {
    let repo = repo(
        vec![branch("main", 'a')],
        &[("origin", "HEAD", 'b'), ("origin", "main", 'b')],
    );

    let options = base_options(&repo);

    let refs: Vec<_> = options
        .iter()
        .map(|option| option.refname.as_str())
        .collect();
    assert_eq!(refs, ["refs/heads/main", "refs/remotes/origin/main"]);
    assert_eq!(options[1].label, "origin/main");
    assert_eq!(options[1].tip, commit('b'));
}

#[test]
fn the_default_base_prefers_the_remote_trunk_over_the_stale_local_one() {
    let repo = repo(
        vec![branch("dev", 'a'), branch("master", 'a')],
        &[("origin", "master", 'b')],
    );

    let BaseChoice::Ready(base) = choose_base(&base_options(&repo), None) else {
        panic!("expected a default base");
    };

    assert_eq!(base.refname, "refs/remotes/origin/master");
}

#[test]
fn a_saved_base_that_disappeared_is_reported_not_replaced() {
    let repo = repo(vec![branch("main", 'a')], &[]);

    let choice = choose_base(&base_options(&repo), Some("refs/heads/release"));

    assert_eq!(choice, BaseChoice::Missing("refs/heads/release".into()));
}

#[test]
fn no_trunk_and_nothing_saved_leaves_the_base_unset() {
    let repo = repo(vec![branch("topic", 'a')], &[]);

    assert_eq!(choose_base(&base_options(&repo), None), BaseChoice::Unset);
}

fn measured(repo: &mut RepoState, base: &BaseOption, statuses: Vec<BranchBaseStatus>) {
    repo.branch_status = Some(BranchStatusState {
        base_ref: base.refname.clone(),
        base_tip: base.tip.clone(),
        generation: 1,
        cancellation: Default::default(),
        result: Loadable::Ready(Arc::new(statuses)),
    });
}

#[test]
fn a_measurement_is_stale_once_any_branch_or_the_base_moves() {
    let mut repo = repo(vec![branch("old", 'c'), branch("topic", 'd')], &[]);
    let base = BaseOption {
        refname: "refs/heads/main".into(),
        label: "main".into(),
        tip: commit('a'),
    };
    measured(
        &mut repo,
        &base,
        vec![status("old", 'c', 0, 3), status("topic", 'd', 1, 0)],
    );
    let tips = local_tips(&repo);

    assert!(measurement_is_current(&repo, &base, &tips).is_some());

    let moved_branch = vec![
        ("old".to_owned(), commit('c')),
        ("topic".to_owned(), commit('e')),
    ];
    assert!(measurement_is_current(&repo, &base, &moved_branch).is_none());

    let moved_base = BaseOption {
        tip: commit('f'),
        ..base.clone()
    };
    assert!(measurement_is_current(&repo, &moved_base, &tips).is_none());

    let one_branch_gone = vec![("old".to_owned(), commit('c'))];
    assert!(measurement_is_current(&repo, &base, &one_branch_gone).is_none());
}

#[test]
fn locks_cover_base_head_worktree_and_trunk_names() {
    let mut repo = repo(
        vec![
            branch("main", 'a'),
            branch("work", 'b'),
            branch("held", 'c'),
            branch("topic", 'd'),
            branch("release", 'e'),
        ],
        &[],
    );
    repo.worktrees = Loadable::Ready(Arc::new(vec![Worktree {
        path: "/tmp/held".into(),
        bare: false,
        head: Some(commit('c')),
        branch: Some("held".into()),
        detached: false,
    }]));
    let state = AppState::test_default();
    let lock = |name| row_lock(&state, &repo, "refs/heads/release", name);

    assert_eq!(lock("release"), Some(RowLock::Base));
    assert_eq!(lock("work"), Some(RowLock::Head));
    assert_eq!(lock("held"), Some(RowLock::Worktree));
    assert_eq!(lock("main"), Some(RowLock::Protected));
    assert_eq!(lock("topic"), None);
}

#[test]
fn only_unlocked_contained_branches_enter_the_deletion_batch() {
    let repo = repo(vec![branch("work", 'b')], &[]);
    let state = AppState::test_default();
    let statuses = vec![
        status("same", 'a', 0, 0),
        status("old", 'c', 0, 4),
        status("ahead", 'd', 2, 0),
        status("work", 'b', 0, 1),
        status("master", 'e', 0, 9),
    ];
    let checked = ["same", "old", "ahead", "work", "master"]
        .into_iter()
        .map(str::to_owned)
        .collect();

    let batch = deletion_batch(
        &state,
        &repo,
        "refs/remotes/origin/main",
        &statuses,
        &checked,
    );

    assert_eq!(
        batch,
        [
            ("same".to_owned(), commit('a')),
            ("old".to_owned(), commit('c'))
        ]
    );
}

#[test]
fn unpushed_counts_come_from_the_upstream_divergence() {
    let mut ahead = branch("topic", 'a');
    ahead.divergence = Some(UpstreamDivergence {
        ahead: 2,
        behind: 0,
    });
    let repo = repo(vec![ahead, branch("plain", 'b')], &[]);

    assert_eq!(unpushed(&repo, "topic"), 2);
    assert_eq!(unpushed(&repo, "plain"), 0);
}
