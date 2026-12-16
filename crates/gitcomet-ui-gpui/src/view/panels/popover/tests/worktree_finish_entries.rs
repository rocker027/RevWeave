//! B2: every entry point of the Finish workspace must open without reading the root view.
//! The command palette (and any other root-side entry) opens the workspace while the root view is
//! being updated, where a root read is a GPUI double lease panic.

use super::branch::wait_until;
use super::worktree_finish::{FEAT_A_WT, MAIN_WT, open_view, repo_with_worktrees};
use super::*;
use crate::view::panels::tests::app_state_with_repo;
use crate::view::test_support::redraw;
use gitcomet_state::model::RepoId;
use std::path::PathBuf;

fn finish_setup_selection(
    view: &gpui::Entity<GitCometView>,
    cx: &mut gpui::VisualTestContext,
    repo_id: RepoId,
) -> Vec<PathBuf> {
    cx.update(|_window, app| {
        let root = view.read(app);
        assert!(root.popover_host.read(app).popover_kind_for_tests().is_none());
        let workspace = root.main_pane.read(app).worktree_finish.read(app);
        assert!(matches!(&workspace.route, Some((id, WorktreePopoverKind::FinishSetup { .. })) if *id == repo_id));
        workspace.worktree_finish_setup
            .as_ref()
            .expect("setup draft initialized")
            .rows
            .iter()
            .filter(|row| row.selected)
            .map(|row| row.path.clone())
            .collect()
    })
}

#[gpui::test]
fn b2_command_palette_entry_opens_finish_setup_inside_root_view_update(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);

    // Same call chain as the palette: `CommandPalette` updates the root view, which runs the
    // command and opens the workspace through the popover host.
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("finish-worktrees", Some(window), cx);
        });
    });
    redraw(cx);

    assert_eq!(
        finish_setup_selection(&view, cx, repo_id),
        Vec::<PathBuf>::new(),
        "the palette entry lists every worktree without preselecting one"
    );
    assert!(cx.debug_bounds("worktree_finish_confirm_go").is_some());
    assert!(cx.debug_bounds("worktree_finish_workspace").is_some());
    assert!(cx.debug_bounds("details_pane").is_none());
    assert!(cx.debug_bounds("sidebar_pane").is_none());
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
    assert!(
        cx.debug_bounds("worktree_workspace_page").is_some(),
        "leaving the plan lands on the worktree list"
    );
}

#[gpui::test]
fn action_bar_finish_button_opens_finish_setup_without_preselection(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);
    redraw(cx);

    let center = cx
        .debug_bounds("finish_worktrees")
        .expect("the action bar's Finish button")
        .center();
    cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    redraw(cx);

    assert_eq!(
        finish_setup_selection(&view, cx, repo_id),
        Vec::<PathBuf>::new(),
        "the toolbar entry lists every worktree without preselecting one"
    );
    assert!(cx.debug_bounds("worktree_finish_confirm_go").is_some());
}

#[gpui::test]
fn b2_context_menu_entry_opens_finish_setup_with_its_worktree_preselected(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);
    let host = cx.update(|_window, app| view.read(app).popover_host.clone());

    // The worktree row menu activates its entry inside the popover host, outside any root
    // view update.
    cx.update(|window, app| {
        host.update(app, |host, cx| {
            host.context_menu_activate_action(
                ContextMenuAction::OpenPopover {
                    kind: PopoverKind::worktree(
                        repo_id,
                        WorktreePopoverKind::FinishSetup {
                            preselected: vec![PathBuf::from(FEAT_A_WT)],
                            target: None,
                            mode: None,
                        },
                    ),
                },
                window,
                cx,
            );
        });
    });
    redraw(cx);

    assert_eq!(
        finish_setup_selection(&view, cx, repo_id),
        vec![PathBuf::from(FEAT_A_WT)]
    );
    assert!(cx.debug_bounds("worktree_finish_confirm_go").is_some());
}

/// A root-side entry with a preselected source previews immediately, so it needs the
/// running-terminal paths while the root view is still being updated.
#[gpui::test]
fn b2_root_side_entry_previews_with_live_terminal_paths_inside_root_view_update(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, Arc::clone(&state));
    let store = cx.update(|_window, app| {
        view.update(app, |this, _cx| {
            // The store reduces the preview only for a repository it knows.
            this.store.replace_snapshot_for_test(state);
            // What the root view reports whenever an embedded terminal opens or closes.
            this.store
                .set_running_terminal_paths(vec![PathBuf::from(MAIN_WT)]);
            Arc::clone(&this.store)
        })
    });

    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.open_popover_centered(
                PopoverKind::worktree(
                    repo_id,
                    WorktreePopoverKind::FinishSetup {
                        preselected: vec![PathBuf::from(FEAT_A_WT)],
                        target: Some("main".to_string()),
                        mode: None,
                    },
                ),
                window,
                cx,
            );
        });
    });
    redraw(cx);

    assert_eq!(
        finish_setup_selection(&view, cx, repo_id),
        vec![PathBuf::from(FEAT_A_WT)]
    );
    wait_until("the preview to carry the live terminal paths", || {
        store.snapshot().worktree_finish_runs.iter().any(|run| {
            run.origin_repo_id == repo_id
                && run.running_terminal_paths == vec![PathBuf::from(MAIN_WT)]
        })
    });
}

#[gpui::test]
fn worktree_finish_banner_reopens_in_the_linked_checkout_and_closes_on_tab_switch(
    cx: &mut gpui::TestAppContext,
) {
    use gitcomet_state::model::{ItemOutcome, ItemPhase, RunPhase, WorktreeFinishRunId};

    let origin = RepoId(1);
    let linked = RepoId(2);
    let run_id = WorktreeFinishRunId(7);
    let mut linked_repo = repo_with_worktrees(linked);
    linked_repo.spec.workdir = PathBuf::from(FEAT_A_WT);
    let mut state = app_state_with_repo(linked_repo, linked);
    Arc::make_mut(&mut state)
        .repos
        .push(repo_with_worktrees(origin));
    Arc::make_mut(&mut state)
        .worktree_finish_runs
        .push(super::worktree_finish::sample_run(
            origin,
            run_id,
            RunPhase::Finished,
            ItemPhase::Done(ItemOutcome::NothingNew),
        ));
    let (view, cx) = open_view(cx, state.clone());
    redraw(cx);
    let center = cx
        .debug_bounds("worktree_finish_banner")
        .expect("linked checkout shows the batch")
        .center();
    cx.simulate_mouse_move(center, None, Default::default());
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(center, gpui::MouseButton::Left, Default::default());
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_queue_detail").is_some());
    assert!(cx.debug_bounds("worktree_finish_queue_rows").is_none());
    cx.update(|_, app| {
        assert_eq!(
            view.read(app)
                .main_pane
                .read(app)
                .worktree_finish
                .read(app)
                .route,
            Some((linked, WorktreePopoverKind::FinishQueue { run_id }))
        );
    });
    Arc::make_mut(&mut state).active_repo = Some(origin);
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            crate::view::test_support::push_test_state(root, state, cx)
        });
    });
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
    assert!(cx.debug_bounds("worktree_finish_banner").is_some());
}
