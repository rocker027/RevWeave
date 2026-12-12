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
        local_activity: None,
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
    let tips = measured_tips(&repo);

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
    let tips = [
        ("main", 'a'),
        ("work", 'b'),
        ("held", 'c'),
        ("topic", 'd'),
        ("release", 'e'),
    ];
    let lock = |name: &str| {
        let fill = tips
            .iter()
            .find(|(n, _)| *n == name)
            .map_or('z', |(_, f)| *f);
        row_lock(
            &state,
            &repo,
            "refs/heads/release",
            &status(name, fill, 0, 1),
        )
    };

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
        false,
    );

    assert_eq!(
        batch,
        [
            deletion("same", 'a', false, None),
            deletion("old", 'c', false, None)
        ]
    );
}

fn deletion(
    name: &str,
    fill: char,
    allow_unmerged: bool,
    worktree: Option<&str>,
) -> MeasuredBranchDeletion {
    MeasuredBranchDeletion {
        name: name.into(),
        tip: commit(fill),
        allow_unmerged,
        worktree: worktree.map(std::path::PathBuf::from),
    }
}

#[test]
fn the_unmerged_switch_adds_only_unmerged_branches_without_the_containment_guard() {
    let repo = repo(vec![branch("work", 'b')], &[]);
    let state = AppState::test_default();
    let mut squashed = status("squashed", 'f', 2, 3);
    squashed.likely_squashed = true;
    let statuses = vec![
        status("old", 'c', 0, 4),
        status("ahead", 'd', 2, 0),
        status("diverged", 'e', 1, 5),
        squashed,
        status("master", 'g', 3, 3),
    ];
    let checked = ["old", "ahead", "diverged", "squashed", "master"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let base = "refs/remotes/origin/main";

    let off = deletion_batch(&state, &repo, base, &statuses, &checked, false);
    let on = deletion_batch(&state, &repo, base, &statuses, &checked, true);

    assert_eq!(off, [deletion("old", 'c', false, None)]);
    assert_eq!(
        on,
        [
            deletion("old", 'c', false, None),
            deletion("ahead", 'd', true, None),
            deletion("diverged", 'e', true, None),
            deletion("squashed", 'f', true, None),
        ]
    );
    assert_eq!(deletable_names(&state, &repo, base, &statuses), ["old"]);
}

fn worktree(path: &str, name: &str, fill: char) -> Worktree {
    Worktree {
        path: path.into(),
        bare: false,
        head: Some(commit(fill)),
        branch: Some(name.into()),
        detached: false,
    }
}

#[test]
fn only_a_linked_worktree_at_the_measured_tip_and_closed_is_removed_with_its_branch() {
    let mut repo = repo(vec![branch("work", 'b')], &[]);
    repo.worktrees = Loadable::Ready(Arc::new(vec![
        worktree("/tmp/primary", "primary", 'a'),
        worktree("/tmp/branch-status", "work", 'b'),
        worktree("/tmp/linked", "linked", 'c'),
        worktree("/tmp/moved", "moved", 'd'),
        worktree("/tmp/open", "open", 'e'),
    ]));
    let mut state = AppState::test_default();
    let mut open_tab = RepoState::new_opening(
        RepoId(2),
        RepoSpec {
            workdir: "/tmp/open".into(),
        },
    );
    open_tab.head_branch = Loadable::Ready("open".into());
    state.repos.push(open_tab);
    let base = "refs/heads/main";
    let check = |name: &str, fill: char| {
        let status = status(name, fill, 0, 1);
        (
            row_lock(&state, &repo, base, &status),
            removable_worktree(&state, &repo, &status).map(|path| path.to_path_buf()),
        )
    };

    assert_eq!(check("linked", 'c'), (None, Some("/tmp/linked".into())));
    // Git lists the primary worktree first; it is never removed from here.
    assert_eq!(check("primary", 'a'), (Some(RowLock::Worktree), None));
    // The worktree moved past the measured tip.
    assert_eq!(check("moved", 'f'), (Some(RowLock::Worktree), None));
    assert_eq!(check("open", 'e'), (Some(RowLock::Worktree), None));
    let checked = ["linked"].into_iter().map(str::to_owned).collect();
    assert_eq!(
        deletion_batch(
            &state,
            &repo,
            base,
            &[status("linked", 'c', 0, 1)],
            &checked,
            false
        ),
        [deletion("linked", 'c', false, Some("/tmp/linked"))]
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

#[test]
fn group_check_state_distinguishes_none_partial_and_all() {
    let checkable = vec!["a".to_owned(), "b".to_owned()];
    assert_eq!(
        group_check_state(&checkable, &BTreeSet::new()),
        GroupCheckState::Unchecked
    );
    assert_eq!(
        group_check_state(&checkable, &["a".to_owned()].into()),
        GroupCheckState::Partial
    );
    assert_eq!(
        group_check_state(&checkable, &["a".to_owned(), "b".to_owned()].into()),
        GroupCheckState::Checked
    );
    assert_eq!(
        group_check_state(&[], &["a".to_owned()].into()),
        GroupCheckState::Unchecked
    );
}

#[test]
fn matches_query_handles_case_and_cjk_branch_names() {
    assert!(matches_query("国际化", ""));
    assert!(matches_query("国际化", "  国际  "));
    assert!(matches_query("coorsray/coo-47-注入检测方案", "注入检测"));
    assert!(matches_query("Rune/Fix_Crash", "fix_crash"));
    assert!(!matches_query("develop", "master"));
}

#[test]
fn visible_names_follow_display_order_and_collapsed_groups() {
    let statuses = vec![
        status("diverged-b", 'b', 2, 3),
        status("contained-a", 'a', 0, 5),
        status("国际化", 'c', 0, 2),
    ];
    let collapsed: BTreeSet<BranchBaseState> = [BranchBaseState::Diverged].into();

    assert_eq!(
        visible_names(&statuses, None, "", &collapsed),
        ["contained-a", "国际化"]
    );
    assert_eq!(
        visible_names(
            &statuses,
            Some(BranchBaseState::Contained),
            "国际",
            &BTreeSet::new()
        ),
        ["国际化"]
    );
}

#[test]
fn step_selection_clamps_within_visible_rows() {
    let visible = ["first", "second", "third"];
    assert_eq!(step_selection(&visible, None, true), Some("first".into()));
    assert_eq!(step_selection(&visible, None, false), Some("third".into()));
    assert_eq!(
        step_selection(&visible, Some("first"), false),
        Some("first".into())
    );
    assert_eq!(
        step_selection(&visible, Some("first"), true),
        Some("second".into())
    );
    assert_eq!(
        step_selection(&visible, Some("third"), true),
        Some("third".into())
    );
    assert_eq!(step_selection(&[], Some("first"), true), None);
}

mod remote;

#[test]
fn branch_lifecycle_fails_closed_on_current_linked_locked_or_unknown_rows() {
    use gitcomet_core::branch_status::LocalBranchActivity;
    let mut r = repo(
        vec![
            branch("topic", 'a'),
            branch("main", 'a'),
            branch("work", 'a'),
        ],
        &[],
    );
    let mut contained = status("topic", 'a', 0, 2);
    let state = AppState::test_default();
    let now = 1_800_000_000;
    let matches = |r: &RepoState, status: &BranchBaseStatus, filter| {
        lifecycle_matches(&state, r, "refs/heads/main", status, filter, now)
    };
    assert!(!matches(&r, &contained, Lifecycle::Contained));
    r.worktrees = Loadable::Ready(Arc::new(vec![worktree("/repo", "work", 'a')]));
    assert!(matches(&r, &contained, Lifecycle::Contained));
    for name in ["main", "work", "origin/only"] {
        assert!(!matches(&r, &status(name, 'a', 0, 2), Lifecycle::Contained));
    }
    assert!(!matches(
        &r,
        &status("topic", 'b', 0, 1),
        Lifecycle::Contained
    ));
    assert!(!matches(&r, &contained, Lifecycle::OldTip));
    assert!(!matches(&r, &contained, Lifecycle::MissingUpstream));
    contained.local_activity = Some(LocalBranchActivity {
        committed_at: now - 30 * 86400,
        missing_tracking_ref: Some("origin/previous".into()),
    });
    assert!(matches(&r, &contained, Lifecycle::OldTip));
    assert!(!old_tip(&contained, now - 1));
    assert!(matches(&r, &contained, Lifecycle::MissingUpstream));
    contained.likely_squashed = true;
    contained.ahead = 1;
    assert!(!matches(&r, &contained, Lifecycle::Contained));
    r.worktrees = Loadable::Ready(Arc::new(vec![
        worktree("/repo", "work", 'a'),
        worktree("/linked", "topic", 'a'),
    ]));
    assert!(!matches(&r, &contained, Lifecycle::OldTip));
    assert!(!matches(&r, &contained, Lifecycle::MissingUpstream));
}
