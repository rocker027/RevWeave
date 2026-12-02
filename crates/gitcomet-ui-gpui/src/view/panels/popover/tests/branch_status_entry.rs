//! The branch status workspace opens from the command palette inside the root view update,
//! the same call chain as the Finish workspace entries.

use super::worktree_finish::{open_view, repo_with_worktrees};
use super::*;
use crate::view::panels::tests::app_state_with_repo;
use crate::view::test_support::redraw;
use gitcomet_state::model::RepoId;

#[gpui::test]
fn command_palette_entry_opens_branch_status_inside_root_view_update(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);

    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx);
        });
    });
    redraw(cx);

    cx.update(|_window, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(matches!(
            &workspace.route,
            Some((id, WorktreePopoverKind::BranchStatus)) if *id == repo_id
        ));
        assert!(
            workspace.branch_status.is_some(),
            "the draft is created on open"
        );
    });
    assert!(cx.debug_bounds("worktree_finish_workspace").is_some());
    assert!(cx.debug_bounds("branch_status_base_picker").is_some());
    assert!(cx.debug_bounds("branch_status_refresh").is_some());
    assert!(cx.debug_bounds("sidebar_pane").is_none());

    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
    assert!(cx.debug_bounds("sidebar_pane").is_some());
}
