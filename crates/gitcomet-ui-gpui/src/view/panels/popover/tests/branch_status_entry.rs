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

#[gpui::test]
fn open_branch_status_follows_shared_base_after_a_local_pick(cx: &mut gpui::TestAppContext) {
    use crate::view::panes::worktree_finish::branch_status::{self, model::BaseChoice};
    use crate::view::test_support::push_test_state;
    use gitcomet_state::model::{
        RepositoryKey, RepositoryPreferencesSnapshot, SharedRepositoryPreferences,
    };

    let repo_id = RepoId(1);
    let mut repo = repo_with_worktrees(repo_id);
    let state = app_state_with_repo(repo.clone(), repo_id);
    let (view, cx) = open_view(cx, state);
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx)
        });
    });
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.clone();
        workspace.update(app, |this, _| {
            branch_status::choose_base(this, repo_id, "refs/heads/feat/a".into());
        });
    });
    for (revision, name) in [(1, "feat/a"), (2, "feat/b")] {
        let refname = format!("refs/heads/{name}");
        repo.shared_preferences = Some(RepositoryPreferencesSnapshot {
            key: RepositoryKey::CommonDir(repo.common_dir.as_ref().unwrap().to_path_buf()),
            revision,
            preferences: Arc::new(SharedRepositoryPreferences {
                branch_status_base: Some(refname.clone()),
                ..Default::default()
            }),
        });
        let snapshot = app_state_with_repo(repo.clone(), repo_id);
        cx.update(|_, app| view.update(app, |this, cx| push_test_state(this, snapshot, cx)));
        redraw(cx);
        cx.update(|_, app| {
            let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
            assert!(matches!(branch_status::current_base(workspace, repo_id),
                Some(BaseChoice::Ready(base)) if base.refname == refname));
        });
    }
}
