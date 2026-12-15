//! The finish plan as part of the Worktrees page: the tab that names it,
//! leaving it for another view, and resuming it with its choices.

use super::worktree_finish::{
    FEAT_A_WT, FEAT_B_WT, click_control, open_popover, open_view, repo_with_worktrees,
};
use super::*;
use crate::localization::Language;
use crate::view::panels::tests::{app_state_with_repo, push_test_state};
use crate::view::test_support::redraw;
use gitcomet_state::model::{FinishMode, RepoId};
use std::path::PathBuf;

fn open_plan(
    cx: &mut gpui::TestAppContext,
    preselected: Vec<PathBuf>,
) -> (gpui::Entity<GitCometView>, &mut gpui::VisualTestContext) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(
        cx,
        app_state_with_repo(repo_with_worktrees(repo_id), repo_id),
    );
    cx.update(|window, app| {
        app.set_global(Language::English);
        window.refresh();
    });
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected,
                target: Some("main".into()),
                mode: None,
            },
        ),
    );
    (view, cx)
}

fn worktrees_tab(
    view: &gpui::Entity<GitCometView>,
    cx: &mut gpui::VisualTestContext,
) -> (bool, Option<String>) {
    cx.update(|_, app| {
        let tabs = view
            .read(app)
            .action_bar
            .read(app)
            .view_tabs_for_test()
            .cloned();
        let tabs = tabs.expect("the view tabs stay over the plan");
        assert!(!tabs.history_selected && tabs.selected.is_none());
        (tabs.worktrees_selected, tabs.worktrees_note)
    })
}

/// The planned sources in order, with their squash choice.
fn plan(
    view: &gpui::Entity<GitCometView>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<(String, bool)> {
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        finish
            .worktree_finish_setup
            .as_ref()
            .expect("an open plan")
            .selected_requests()
            .into_iter()
            .map(|source| (source.branch, source.squash))
            .collect()
    })
}

#[gpui::test]
fn the_worktrees_tab_names_the_plan_and_another_tab_parks_it(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    assert_eq!(worktrees_tab(&view, cx), (true, Some("Plan 1".into())));

    // The label follows the draft, not only the opening.
    click_control(cx, "worktree_finish_src_verb_2");
    click_control(cx, "worktree_finish_verb_finish");
    assert_eq!(worktrees_tab(&view, cx), (true, Some("Plan 2".into())));

    click_control(cx, "repository_view_history");
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(
            !finish.parked_plans.is_empty(),
            "leaving for History keeps the plan"
        );
        assert!(!view.read(app).worktree_page_selected());
    });

    click_control(cx, "repository_view_worktrees");
    assert!(cx.debug_bounds("worktree_workspace_page").is_some());
    assert!(
        cx.debug_bounds("worktree_workspace_finish_plan_banner")
            .is_some()
    );
    // What the banner's Resume asks for; the click itself needs a live
    // store and is covered by the worktree page tests.
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            RepoId(1),
            WorktreePopoverKind::FinishSetup {
                preselected: Vec::new(),
                target: None,
                mode: None,
            },
        ),
    );
    assert!(cx.debug_bounds("worktree_finish_workspace").is_some());
    assert_eq!(
        plan(&view, cx),
        [("feat/a".to_owned(), false), ("feat/b".to_owned(), false)]
    );
}

#[gpui::test]
fn a_parked_plan_resumes_from_a_row_with_its_target_mode_order_and_squash(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into(), FEAT_B_WT.into()]);
    click_control(cx, "worktree_finish_mode_rebase");
    // Moving up swaps the rows' places: feat/b is row 1 afterwards.
    click_control(cx, "worktree_finish_src_up_2");
    click_control(cx, "worktree_finish_src_verb_1");
    click_control(cx, "worktree_finish_verb_squash");
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.clone();
        finish.update(app, |finish, _| {
            // A target other than the primary checkout's branch.
            finish.worktree_finish_setup.as_mut().unwrap().target_branch = "release".into();
        })
    });
    let chosen = [("feat/b".to_owned(), true), ("feat/a".to_owned(), false)];
    assert_eq!(plan(&view, cx), chosen);

    click_control(cx, "repository_view_history");
    // A worktree row opens the plan with no target of its own.
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            RepoId(1),
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into()],
                target: None,
                mode: None,
            },
        ),
    );
    assert_eq!(plan(&view, cx), chosen);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "release");
        assert_eq!(draft.mode, FinishMode::RebaseOnto);
        assert!(finish.parked_plans.is_empty());
    });

    // Cancel discards the plan: the next Finish starts fresh.
    click_control(cx, "worktree_finish_setup_cancel");
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            RepoId(1),
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into()],
                target: None,
                mode: None,
            },
        ),
    );
    assert_eq!(plan(&view, cx), [("feat/a".to_owned(), false)]);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(
            finish.worktree_finish_setup.as_ref().unwrap().target_branch,
            "main"
        );
    });
}

#[gpui::test]
fn switching_to_another_checkout_of_the_repository_keeps_the_plan(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into(), FEAT_B_WT.into()]);
    click_control(cx, "worktree_finish_mode_rebase");

    // A linked checkout of the same repository becomes the active tab.
    let mut linked = repo_with_worktrees(RepoId(2));
    linked.spec.workdir = PathBuf::from(FEAT_B_WT);
    linked.head_branch = Loadable::Ready("feat/b".into());
    let state = Arc::new(AppState {
        repos: vec![repo_with_worktrees(RepoId(1)), linked],
        active_repo: Some(RepoId(2)),
        ..AppState::test_default()
    });
    cx.update(|_, app| view.update(app, |root, cx| push_test_state(root, state, cx)));
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(!finish.parked_plans.is_empty(), "the switch parks the plan");
    });

    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            RepoId(2),
            WorktreePopoverKind::FinishSetup {
                preselected: Vec::new(),
                target: None,
                mode: None,
            },
        ),
    );
    assert_eq!(
        plan(&view, cx),
        [("feat/a".to_owned(), false), ("feat/b".to_owned(), false)]
    );
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(
            draft.repo_id,
            RepoId(2),
            "the plan is bound to the new checkout"
        );
        assert_eq!(draft.mode, FinishMode::RebaseOnto);
    });
}

#[gpui::test]
fn escape_closes_a_row_menu_and_keeps_the_plan(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    click_control(cx, "worktree_finish_src_verb_2");
    assert!(cx.debug_bounds("worktree_finish_verb_menu").is_some());
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_verb_menu").is_none());
    assert!(cx.debug_bounds("worktree_finish_workspace").is_some());
    assert_eq!(plan(&view, cx), [("feat/a".to_owned(), false)]);
}

fn finish_setup(preselected: Vec<PathBuf>) -> WorktreePopoverKind {
    WorktreePopoverKind::FinishSetup {
        preselected,
        target: None,
        mode: None,
    }
}

#[gpui::test]
fn another_entry_over_an_open_plan_resumes_it(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    let repo = RepoId(1);
    // The toolbar's Finish while the plan is open.
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo, finish_setup(Vec::new())),
    );
    assert_eq!(plan(&view, cx), [("feat/a".to_owned(), false)]);
    // Branch status in between, then a row's Finish for another source.
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo, WorktreePopoverKind::BranchStatus),
    );
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo, finish_setup(vec![FEAT_B_WT.into()])),
    );
    assert_eq!(
        plan(&view, cx),
        [("feat/a".to_owned(), false), ("feat/b".to_owned(), false)]
    );
}

#[gpui::test]
fn each_repository_keeps_its_own_plan(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    let mut other = repo_with_worktrees(RepoId(3));
    other.spec.workdir = PathBuf::from("/tmp/ws-other/main");
    other.common_dir = Some(Arc::from(Path::new("/tmp/ws-other/main/.git")));
    let switch_to = |active: u64, cx: &mut gpui::VisualTestContext| {
        let state = Arc::new(AppState {
            repos: vec![repo_with_worktrees(RepoId(1)), other.clone()],
            active_repo: Some(RepoId(active)),
            ..AppState::test_default()
        });
        cx.update(|_, app| view.update(app, |root, cx| push_test_state(root, state, cx)));
        redraw(cx);
    };
    switch_to(3, cx);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(RepoId(3), finish_setup(vec![FEAT_B_WT.into()])),
    );
    assert_eq!(plan(&view, cx), [("feat/b".to_owned(), false)]);
    switch_to(1, cx);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(
            finish.parked_plans.len(),
            2,
            "both repositories keep a plan"
        );
    });
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(RepoId(1), finish_setup(Vec::new())),
    );
    assert_eq!(plan(&view, cx), [("feat/a".to_owned(), false)]);
}

#[gpui::test]
fn escape_and_back_keep_the_plan_until_cancel(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    cx.simulate_keystrokes("s");
    redraw(cx);
    let chosen = [("feat/a".to_owned(), true)];
    assert_eq!(plan(&view, cx), chosen);
    for escape in [true, false] {
        if escape {
            cx.simulate_keystrokes("escape");
        } else {
            cx.update(|_, app| view.update(app, |root, cx| root.dispatch_global_nav(false, cx)));
        }
        redraw(cx);
        assert!(cx.debug_bounds("worktree_workspace_page").is_some());
        assert!(
            cx.debug_bounds("worktree_workspace_finish_plan_banner")
                .is_some()
        );
        open_popover(
            &view,
            cx,
            PopoverKind::worktree(RepoId(1), finish_setup(vec![])),
        );
        assert_eq!(plan(&view, cx), chosen);
    }
    click_control(cx, "worktree_finish_setup_cancel");
    assert!(
        cx.debug_bounds("worktree_workspace_finish_plan_banner")
            .is_none()
    );
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(RepoId(1), finish_setup(vec![])),
    );
    assert!(plan(&view, cx).is_empty());
}

#[gpui::test]
fn dragging_adds_and_reorders_sources_with_their_options(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    cx.simulate_keystrokes("s");
    redraw(cx);
    let drag = |cx: &mut gpui::VisualTestContext, from, to| {
        let start = cx.debug_bounds(from).unwrap().center();
        let end = cx.debug_bounds(to).unwrap().center();
        let left = gpui::MouseButton::Left;
        cx.simulate_mouse_move(start, None, Default::default());
        cx.simulate_mouse_down(start, left, Default::default());
        cx.simulate_mouse_move(
            start + gpui::point(px(6.), px(0.)),
            Some(left),
            Default::default(),
        );
        cx.simulate_mouse_move(end, Some(left), Default::default());
        cx.simulate_mouse_up(end, left, Default::default());
        redraw(cx);
    };
    drag(cx, "worktree_finish_grip_2", "worktree_finish_plan_header");
    assert_eq!(
        plan(&view, cx),
        [("feat/b".into(), false), ("feat/a".into(), true)]
    );
    drag(cx, "worktree_finish_grip_1", "worktree_finish_row_2");
    assert_eq!(
        plan(&view, cx),
        [("feat/a".into(), true), ("feat/b".into(), false)]
    );
}

#[gpui::test]
fn an_explicit_destination_updates_the_batch_and_excludes_the_target(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = open_plan(cx, vec![FEAT_A_WT.into()]);
    let open_at = |cx: &mut gpui::VisualTestContext, target: &str| {
        open_popover(
            &view,
            cx,
            PopoverKind::worktree(
                RepoId(1),
                WorktreePopoverKind::FinishSetup {
                    preselected: vec![FEAT_B_WT.into()],
                    target: Some(target.into()),
                    mode: Some(FinishMode::RebaseOnto),
                },
            ),
        );
    };
    click_control(cx, "repository_view_history");
    open_at(cx, "main");
    assert_eq!(
        plan(&view, cx),
        [("feat/a".into(), false), ("feat/b".into(), false)]
    );
    open_at(cx, "feat/a");
    assert_eq!(plan(&view, cx), [("feat/b".into(), false)]);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "feat/a");
        assert_eq!(draft.mode, FinishMode::RebaseOnto);
    });
}
