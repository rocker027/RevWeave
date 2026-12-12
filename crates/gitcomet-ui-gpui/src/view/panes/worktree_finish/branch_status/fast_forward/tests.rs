use super::*;
use gitcomet_core::domain::{Branch, CommitId, RemoteBranch, RepoSpec, Worktree};
use gitcomet_state::model::Loadable;
use std::sync::Arc;

fn commit(fill: char) -> CommitId {
    CommitId(fill.to_string().repeat(40).into())
}

fn branch(name: &str) -> Branch {
    Branch {
        name: name.into(),
        target: commit('a'),
        upstream: None,
        divergence: None,
    }
}

fn worktree(path: &str, name: &str) -> Worktree {
    Worktree {
        path: path.into(),
        bare: false,
        head: Some(commit('a')),
        branch: Some(name.into()),
        detached: false,
    }
}

/// Primary checkout on `work`; `linked` adds worktrees.
fn repo(local: &[&str], remote: &[(&str, &str)], linked: Vec<Worktree>) -> RepoState {
    let mut repo = RepoState::new_opening(
        RepoId(1),
        RepoSpec {
            workdir: "/tmp/fast-forward".into(),
        },
    );
    repo.branches = Loadable::Ready(Arc::new(local.iter().map(|name| branch(name)).collect()));
    repo.remote_branches = Loadable::Ready(Arc::new(
        remote
            .iter()
            .map(|(remote, name)| RemoteBranch {
                remote: (*remote).into(),
                name: (*name).into(),
                target: commit('b'),
            })
            .collect(),
    ));
    let mut trees = vec![worktree("/tmp/fast-forward", "work")];
    trees.extend(linked);
    repo.worktrees = Loadable::Ready(Arc::new(trees));
    repo.head_branch = Loadable::Ready("work".into());
    repo
}

fn status(name: &str, ahead: usize, behind: usize) -> BranchBaseStatus {
    BranchBaseStatus {
        name: name.into(),
        tip: commit('a'),
        ahead,
        behind,
        likely_squashed: false,
        local_activity: None,
    }
}

fn base() -> model::BaseOption {
    model::BaseOption {
        refname: "refs/remotes/origin/master".into(),
        label: "origin/master".into(),
        tip: commit('b'),
    }
}

fn offer(repo: &RepoState, status: &BranchBaseStatus) -> Option<FastForward> {
    fast_forward(&AppState::test_default(), repo, &base(), status)
}

#[test]
fn a_contained_local_branch_fetches_the_base_into_itself() {
    let repo = repo(&["work", "kept"], &[("origin", "master")], vec![]);

    assert_eq!(
        offer(&repo, &status("kept", 0, 3)),
        Some(FastForward::Ready {
            refspec: "refs/remotes/origin/master:refs/heads/kept".into()
        })
    );
}

#[test]
fn a_protected_trunk_may_follow_the_base_too() {
    let repo = repo(&["work", "master"], &[("origin", "master")], vec![]);

    assert!(matches!(
        offer(&repo, &status("master", 0, 2)),
        Some(FastForward::Ready { .. })
    ));
}

#[test]
fn only_a_contained_branch_behind_the_base_is_offered() {
    let repo = repo(&["work", "kept"], &[("origin", "master")], vec![]);

    for (ahead, behind) in [(0, 0), (2, 0), (2, 3)] {
        assert_eq!(offer(&repo, &status("kept", ahead, behind)), None);
    }
}

#[test]
fn a_checked_out_branch_is_left_to_its_worktree() {
    let linked = repo(
        &["work", "kept"],
        &[("origin", "master")],
        vec![worktree("/tmp/wt/kept", "kept")],
    );
    let head = repo(&["work"], &[("origin", "master")], vec![]);

    assert_eq!(
        offer(&linked, &status("kept", 0, 3)),
        Some(FastForward::CheckedOut)
    );
    assert_eq!(
        offer(&head, &status("work", 0, 3)),
        Some(FastForward::CheckedOut)
    );
}

#[test]
fn remote_rows_unloaded_worktrees_and_missing_git_offer_nothing() {
    let remote = repo(
        &["work"],
        &[("origin", "master"), ("origin", "gone")],
        vec![],
    );
    let mut unloaded = repo(&["work", "kept"], &[("origin", "master")], vec![]);
    unloaded.worktrees = Loadable::NotLoaded;
    let loaded = repo(&["work", "kept"], &[("origin", "master")], vec![]);
    let mut no_git = AppState::test_default();
    no_git.git_runtime.availability =
        gitcomet_core::process::GitExecutableAvailability::Unavailable {
            detail: "missing".into(),
        };

    assert_eq!(offer(&remote, &status("origin/gone", 0, 3)), None);
    assert_eq!(offer(&unloaded, &status("kept", 0, 3)), None);
    assert_eq!(
        fast_forward(&no_git, &loaded, &base(), &status("kept", 0, 3)),
        None
    );
}
