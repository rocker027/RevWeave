use super::*;
use gitcomet_core::domain::{Branch, CommitId, RemoteBranch, RepoSpec, Worktree};
use gitcomet_state::model::{Loadable, RepoId};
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

fn tracking(name: &str, remote: &str, upstream: &str) -> Branch {
    Branch {
        upstream: Some(Upstream {
            remote: remote.into(),
            branch: upstream.into(),
        }),
        ..branch(name, 'f')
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

/// Primary checkout on `main`; `worktrees` adds linked ones.
fn repo(local: Vec<Branch>, remote: &[(&str, &str)], worktrees: Vec<Worktree>) -> RepoState {
    let mut repo = RepoState::new_opening(
        RepoId(1),
        RepoSpec {
            workdir: "/tmp/finish-action".into(),
        },
    );
    repo.branches = Loadable::Ready(Arc::new(local));
    repo.remote_branches = Loadable::Ready(Arc::new(
        remote
            .iter()
            .map(|(remote, name)| RemoteBranch {
                remote: (*remote).into(),
                name: (*name).into(),
                target: commit('e'),
            })
            .collect(),
    ));
    let mut trees = vec![worktree("/tmp/finish-action", "main")];
    trees.extend(worktrees);
    repo.worktrees = Loadable::Ready(Arc::new(trees));
    repo.head_branch = Loadable::Ready("main".into());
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

/// A base at the same commit as every local branch named by it, unless a
/// test says otherwise.
fn base(refname: &str) -> model::BaseOption {
    model::BaseOption {
        refname: refname.into(),
        label: refname.trim_start_matches("refs/remotes/").into(),
        tip: commit('b'),
    }
}

fn offer(repo: &RepoState, refname: &str, status: &BranchBaseStatus) -> Option<FinishOffer> {
    finish_offer(&AppState::test_default(), repo, &base(refname), status)
}

const LOCAL_BASE: &str = "refs/heads/main";

#[test]
fn an_ahead_branch_without_a_worktree_is_checked_out_first_and_only_merged() {
    let repo = repo(vec![branch("main", 'b'), branch("feat", 'a')], &[], vec![]);

    assert_eq!(
        offer(&repo, LOCAL_BASE, &status("feat", 2, 0)),
        Some(FinishOffer {
            source: FinishSource::Create {
                branch: "feat".into(),
                checkout: WorktreeCheckout::Existing {
                    reference: "feat".into()
                },
            },
            target: Some("main".into()),
            can_rebase: false,
            target_differs: false,
        })
    );
}

#[test]
fn a_diverged_branch_in_a_worktree_finishes_there_and_may_rebase() {
    let repo = repo(
        vec![branch("main", 'b'), branch("feat", 'a')],
        &[],
        vec![worktree("/tmp/wt/feat", "feat")],
    );

    assert_eq!(
        offer(&repo, LOCAL_BASE, &status("feat", 2, 3)),
        Some(FinishOffer {
            source: FinishSource::Worktree("/tmp/wt/feat".into()),
            target: Some("main".into()),
            can_rebase: true,
            target_differs: false,
        })
    );
}

#[test]
fn a_remote_only_branch_gets_a_tracking_branch_and_is_never_rebased() {
    let repo = repo(vec![branch("main", 'b')], &[("origin", "feat")], vec![]);

    assert_eq!(
        offer(&repo, LOCAL_BASE, &status("origin/feat", 2, 3)),
        Some(FinishOffer {
            source: FinishSource::Create {
                branch: "feat".into(),
                checkout: WorktreeCheckout::TrackRemote {
                    name: "feat".into(),
                    upstream: Upstream {
                        remote: "origin".into(),
                        branch: "feat".into(),
                    },
                },
            },
            target: Some("main".into()),
            can_rebase: false,
            target_differs: false,
        })
    );
}

#[test]
fn contained_same_and_likely_squashed_rows_offer_nothing() {
    let repo = repo(vec![branch("main", 'b'), branch("feat", 'a')], &[], vec![]);
    let squashed = BranchBaseStatus {
        likely_squashed: true,
        ..status("feat", 2, 3)
    };

    assert_eq!(offer(&repo, LOCAL_BASE, &status("feat", 0, 0)), None);
    assert_eq!(offer(&repo, LOCAL_BASE, &status("feat", 0, 4)), None);
    assert_eq!(offer(&repo, LOCAL_BASE, &squashed), None);
}

#[test]
fn nothing_is_offered_before_the_worktree_list_is_loaded() {
    let mut repo = repo(vec![branch("main", 'b'), branch("feat", 'a')], &[], vec![]);
    repo.worktrees = Loadable::NotLoaded;

    assert_eq!(offer(&repo, LOCAL_BASE, &status("feat", 2, 0)), None);
}

#[test]
fn the_base_row_itself_offers_nothing() {
    let repo = repo(vec![branch("main", 'b'), branch("dev", 'a')], &[], vec![]);

    assert_eq!(offer(&repo, "refs/heads/dev", &status("dev", 1, 0)), None);
}

#[test]
fn a_remote_base_targets_the_local_branch_tracking_it_then_the_same_name() {
    let tracked = repo(
        vec![
            tracking("hotfix", "origin", "main"),
            tracking("main", "origin", "main"),
            branch("feat", 'a'),
        ],
        &[("origin", "main")],
        vec![],
    );
    let other_tracker = repo(
        vec![tracking("trunk", "origin", "main"), branch("feat", 'a')],
        &[("origin", "main")],
        vec![],
    );
    let tracks_elsewhere = repo(
        vec![tracking("main", "upstream", "main"), branch("feat", 'a')],
        &[("origin", "main"), ("upstream", "main")],
        vec![],
    );
    let same_name = repo(
        vec![branch("main", 'b'), branch("feat", 'a')],
        &[("origin", "main")],
        vec![],
    );
    let none = repo(vec![branch("feat", 'a')], &[("origin", "main")], vec![]);
    let base = "refs/remotes/origin/main";

    let target = |repo: &RepoState| offer(repo, base, &status("feat", 1, 0)).and_then(|o| o.target);
    assert_eq!(
        target(&tracked).as_deref(),
        Some("main"),
        "the tracking branch of the same name wins"
    );
    assert_eq!(target(&other_tracker).as_deref(), Some("trunk"));
    assert_eq!(target(&same_name).as_deref(), Some("main"));
    assert_eq!(
        target(&tracks_elsewhere),
        None,
        "main tracks another remote"
    );
    assert_eq!(target(&none), None, "no local branch to merge into");
}

const ROOT: &str = "/state/branch-status-worktrees";

fn pending(path: &str) -> PendingFinish {
    PendingFinish {
        row: "feat".into(),
        branch: "feat".into(),
        path: path.into(),
        target: "main".into(),
        mode: FinishMode::MergeInto,
        base_ref: LOCAL_BASE.into(),
        log_seq: 0,
        started: false,
    }
}

fn advance(pending: &PendingFinish, repo: &RepoState, checked_out: bool) -> PendingStep {
    advance_pending(
        pending,
        repo,
        Some(LOCAL_BASE),
        checked_out,
        Path::new(ROOT),
    )
}

#[test]
fn a_waiting_finish_opens_once_the_branch_has_a_worktree() {
    let made = repo(
        vec![],
        &[],
        vec![worktree("/state/branch-status-worktrees/feat-2", "feat")],
    );
    let other = repo(vec![], &[], vec![worktree("/tmp/elsewhere", "feat")]);

    assert_eq!(
        advance(&pending("/state/branch-status-worktrees/feat"), &made, true),
        PendingStep::Open {
            path: "/state/branch-status-worktrees/feat-2".into(),
            remove_after: true,
        }
    );
    assert_eq!(
        advance(
            &pending("/state/branch-status-worktrees/feat"),
            &other,
            false
        ),
        PendingStep::Open {
            path: "/tmp/elsewhere".into(),
            remove_after: false,
        },
        "a worktree the user made is never removed by this finish"
    );
}

#[test]
fn a_waiting_finish_is_abandoned_only_after_its_command_ran_and_left_no_worktree() {
    let mut repo = repo(vec![], &[], vec![]);
    let waiting = pending("/state/branch-status-worktrees/feat");

    assert_eq!(
        advance(&waiting, &repo, false),
        PendingStep::Wait { started: false },
        "the request may not have been taken up yet"
    );
    repo.worktrees_in_flight = 1;
    assert_eq!(
        advance(&waiting, &repo, false),
        PendingStep::Wait { started: true }
    );
    repo.worktrees_in_flight = 0;
    let started = PendingFinish {
        started: true,
        ..waiting
    };
    assert_eq!(
        advance(&started, &repo, true),
        PendingStep::Wait { started: true },
        "made, but the worktree list has not refreshed yet"
    );
    assert_eq!(advance(&started, &repo, false), PendingStep::Abandon);
}

#[test]
fn a_new_worktree_folder_is_sanitized_and_never_reused() {
    let root = Path::new("/state/branch-status-worktrees");
    let taken = [root.join("feat_a_b"), root.join("feat_a_b-2")];

    assert_eq!(
        new_worktree_path(root, "feat/a b", |path| taken.iter().any(|t| t == path)),
        root.join("feat_a_b-3")
    );
    assert_eq!(
        new_worktree_path(root, "fix-1.2", |_| false),
        root.join("fix-1.2")
    );
}

#[test]
fn a_finish_waits_for_the_branch_list_and_drops_when_the_base_changes() {
    let mut repo = repo(
        vec![],
        &[],
        vec![worktree("/state/branch-status-worktrees/feat", "feat")],
    );
    let waiting = pending("/state/branch-status-worktrees/feat");
    repo.branches = Loadable::Loading;

    assert_eq!(
        advance(&waiting, &repo, true),
        PendingStep::Wait { started: false },
        "the setup cannot be prepared without branches"
    );
    assert_eq!(
        advance_pending(&waiting, &repo, None, true, Path::new(ROOT)),
        PendingStep::Wait { started: false },
        "a base unknown while its list reloads keeps the wait"
    );
    assert_eq!(
        advance_pending(
            &waiting,
            &repo,
            Some("refs/heads/dev"),
            true,
            Path::new(ROOT)
        ),
        PendingStep::Abandon
    );
}

#[test]
fn a_command_finishing_since_the_request_counts_as_taken_up() {
    let mut repo = repo(vec![], &[], vec![]);
    let mut feedback = (*repo.feedback).clone();
    feedback.command_log_seq = 1;
    repo.feedback = Arc::new(feedback);

    assert_eq!(
        advance(
            &pending("/state/branch-status-worktrees/feat"),
            &repo,
            false
        ),
        PendingStep::Abandon,
        "a failure seen only as a log entry still ends the wait"
    );
}

#[test]
fn nothing_is_offered_while_git_is_unavailable() {
    let repo = repo(vec![branch("main", 'b'), branch("dev", 'a')], &[], vec![]);
    let mut unavailable = AppState::test_default();
    unavailable.git_runtime.availability =
        gitcomet_core::process::GitExecutableAvailability::Unavailable {
            detail: "missing".into(),
        };

    assert_eq!(
        finish_offer(&unavailable, &repo, &base(LOCAL_BASE), &status("dev", 1, 0)),
        None
    );
}

#[test]
fn a_worktree_row_without_a_local_target_still_opens_the_finish_without_one() {
    let repo = repo(
        vec![branch("feat", 'a')],
        &[("origin", "main")],
        vec![worktree("/tmp/wt/feat", "feat")],
    );

    assert_eq!(
        offer(&repo, "refs/remotes/origin/main", &status("feat", 2, 3)),
        Some(FinishOffer {
            source: FinishSource::Worktree("/tmp/wt/feat".into()),
            target: None,
            can_rebase: false,
            target_differs: false,
        })
    );
}

#[test]
fn a_local_target_away_from_the_measured_base_is_flagged() {
    let repo = repo(
        vec![tracking("main", "origin", "main"), branch("feat", 'a')],
        &[("origin", "main")],
        vec![],
    );

    let offer = offer(&repo, "refs/remotes/origin/main", &status("feat", 1, 0)).unwrap();
    assert!(offer.target_differs, "local main is at f, the base at b");
}

#[test]
fn only_worktrees_under_the_view_root_count_as_made_here() {
    let root = Path::new(ROOT);
    assert!(made_here(&root.join("feat"), root));
    assert!(!made_here(Path::new("/tmp/wt/feat"), root));
}
