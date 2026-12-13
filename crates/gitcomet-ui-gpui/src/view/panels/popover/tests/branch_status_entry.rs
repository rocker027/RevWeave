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

fn measured_branch_status_state(repo_id: RepoId, extra_contained: usize) -> Arc<AppState> {
    branch_status_with_name(repo_id, extra_contained, "contained-topic")
}

fn branch_status_with_name(
    repo_id: RepoId,
    extra_contained: usize,
    contained: &str,
) -> Arc<AppState> {
    use gitcomet_core::branch_status::BranchBaseStatus;
    use gitcomet_core::domain::{Branch, CommitId, RefMetadata, RemoteBranch};
    use gitcomet_state::model::{BranchStatusState, Loadable};
    use rustc_hash::FxHashMap;

    let commit = |fill: char| CommitId(Arc::from(fill.to_string().repeat(40)));
    let mut repo = repo_with_worktrees(repo_id);
    let mut branches = vec![
        Branch {
            name: "main".into(),
            target: commit('a'),
            upstream: None,
            divergence: None,
        },
        Branch {
            name: contained.into(),
            target: commit('b'),
            upstream: None,
            divergence: None,
        },
        Branch {
            name: "diverged-topic".into(),
            target: commit('c'),
            upstream: None,
            divergence: None,
        },
    ];
    repo.remote_branches = Loadable::Ready(Arc::new(vec![RemoteBranch {
        remote: "origin".into(),
        name: "main".into(),
        target: commit('a'),
    }]));
    let mut statuses = vec![
        BranchBaseStatus {
            name: contained.into(),
            tip: commit('b'),
            ahead: 0,
            behind: 3,
            likely_squashed: false,
            local_activity: Some(gitcomet_core::branch_status::LocalBranchActivity {
                committed_at: 1_700_000_000,
                missing_tracking_ref: Some("origin/old".into()),
            }),
        },
        BranchBaseStatus {
            name: "diverged-topic".into(),
            tip: commit('c'),
            ahead: 2,
            behind: 4,
            likely_squashed: false,
            local_activity: None,
        },
        BranchBaseStatus {
            name: "main".into(),
            tip: commit('a'),
            ahead: 0,
            behind: 0,
            likely_squashed: false,
            local_activity: None,
        },
    ];
    for i in 0..extra_contained {
        let name = format!("topic-{i:02}");
        branches.push(Branch {
            name: name.clone(),
            target: commit('b'),
            upstream: None,
            divergence: None,
        });
        statuses.push(BranchBaseStatus {
            name,
            tip: commit('b'),
            ahead: 0,
            behind: 3,
            likely_squashed: false,
            local_activity: None,
        });
    }
    // Measurements are returned in the same name order as the requested tips.
    statuses.sort_by(|a, b| a.name.cmp(&b.name));
    repo.branches = Loadable::Ready(Arc::new(branches));
    repo.branch_status = Some(BranchStatusState {
        base_ref: "refs/remotes/origin/main".into(),
        base_tip: commit('a'),
        generation: 1,
        cancellation: Default::default(),
        result: Loadable::Ready(Arc::new(statuses)),
    });
    let mut metadata = FxHashMap::default();
    metadata.insert(
        contained.to_owned(),
        RefMetadata {
            author: "Rune".to_owned(),
            committed_at: 1_700_000_000,
            summary: "fix: contained topic summary".to_owned(),
        },
    );
    repo.ref_metadata = Loadable::Ready(Arc::new(metadata));
    app_state_with_repo(repo, repo_id)
}

#[gpui::test]
fn branch_status_copy_replaces_file_payload_with_exact_name_or_full_commit(
    cx: &mut gpui::TestAppContext,
) {
    let name = "feature/審查+fix";
    let (view, cx) = open_view(cx, branch_status_with_name(RepoId(1), 0, name));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx)
        });
    });
    redraw(cx);
    let row = cx
        .debug_bounds("branch_status_row_feature/審查+fix")
        .unwrap()
        .center();
    cx.simulate_click(row, Default::default());
    redraw(cx);
    let sha = "b".repeat(40);
    for (id, expected) in [
        ("branch_status_copy_name", name),
        ("branch_status_copy_sha", sha.as_str()),
        ("branch_status_menu_copy", name),
    ] {
        cx.update(|_, app| {
            view.update(app, |_, cx| {
                crate::clipboard::write_files(
                    cx,
                    vec!["prior.txt".into()],
                    gpui::FileTransferOperation::Copy,
                );
                assert!(crate::clipboard::read_files(cx).is_some());
            })
        });
        let revision = crate::clipboard::files_revision();
        if id == "branch_status_menu_copy" {
            cx.simulate_mouse_down(row, gpui::MouseButton::Right, Default::default());
            cx.simulate_mouse_up(row, gpui::MouseButton::Right, Default::default());
            redraw(cx);
        }
        let target = cx.debug_bounds(id).expect(id).center();
        cx.simulate_click(target, Default::default());
        redraw(cx);
        assert_ne!(crate::clipboard::files_revision(), revision, "{id}");
        cx.update(|_, app| {
            view.update(app, |_, cx| {
                assert!(crate::clipboard::read_files(cx).is_none());
                assert_eq!(
                    crate::clipboard::read_text(cx).as_deref(),
                    Some(expected),
                    "{id}"
                );
            })
        });
        assert!(cx.debug_bounds("branch_status_menu_copy").is_none());
    }
}

#[gpui::test]
fn branch_status_nested_checks_and_context_actions_wait_for_a_completed_click(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = open_view(cx, measured_branch_status_state(RepoId(1), 0));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx)
        });
    });
    redraw(cx);
    let check = cx
        .debug_bounds("branch_status_check_contained-topic")
        .unwrap()
        .center();
    let row = cx
        .debug_bounds("branch_status_row_contained-topic")
        .unwrap()
        .center();
    let other = cx
        .debug_bounds("branch_status_row_diverged-topic")
        .unwrap()
        .center();
    cx.simulate_mouse_down(check, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(other, gpui::MouseButton::Left, Default::default());
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace.branch_status.as_ref().unwrap();
        assert!(draft.checked.is_empty());
        assert_eq!(draft.selected.as_deref(), Some("main"));
    });
    cx.simulate_click(check, Default::default());
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace.branch_status.as_ref().unwrap();
        assert!(draft.checked.contains("contained-topic"));
        assert_eq!(draft.selected.as_deref(), Some("main"));
    });
    cx.simulate_mouse_down(row, gpui::MouseButton::Right, Default::default());
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_menu_copy").is_none());
    cx.simulate_mouse_up(other, gpui::MouseButton::Right, Default::default());
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_menu_copy").is_none());
    cx.simulate_mouse_down(row, gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(row, gpui::MouseButton::Right, Default::default());
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_menu_copy").is_some());
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace.branch_status.as_ref().unwrap();
        assert_eq!(draft.selected.as_deref(), Some("contained-topic"));
        assert!(draft.checked.contains("contained-topic"));
        assert!(!draft.confirm_open);
    });
}

#[gpui::test]
fn redesigned_branch_status_supports_auto_select_search_keyboard_and_direct_confirm(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(cx, measured_branch_status_state(repo_id, 0));

    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx);
        });
    });
    redraw(cx);

    assert!(cx.debug_bounds("branch_status_search").is_some());
    assert!(cx.debug_bounds("branch_status_list").is_some());
    assert!(cx.debug_bounds("branch_status_detail").is_some());
    assert!(cx.debug_bounds("branch_status_allow_unmerged").is_some());
    assert!(cx.debug_bounds("branch_status_delete_all").is_some());
    assert!(
        cx.debug_bounds("branch_status_row_contained-topic")
            .is_some()
    );
    assert!(
        cx.debug_bounds("branch_status_row_diverged-topic")
            .is_some()
    );

    // Default selection chooses the first visible branch ("main"), and Down/Space moves to
    // "contained-topic" and checks it.
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace.branch_status.as_ref().unwrap();
        assert_eq!(draft.selected.as_deref(), Some("main"));
        assert!(draft.checked.is_empty());
    });
    cx.simulate_keystrokes("down");
    redraw(cx);
    cx.simulate_keystrokes("space");
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace.branch_status.as_ref().unwrap();
        assert_eq!(draft.selected.as_deref(), Some("contained-topic"));
        assert!(draft.checked.contains("contained-topic"));
    });

    // Keyword filter narrows visible rows.
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.clone();
        workspace.update(app, |this, cx| {
            this.branch_status_filter_input
                .update(cx, |input, cx| input.set_text("diverged", cx));
        });
    });
    redraw(cx);
    assert!(
        cx.debug_bounds("branch_status_row_diverged-topic")
            .is_some()
    );
    assert!(
        cx.debug_bounds("branch_status_row_contained-topic")
            .is_none()
    );
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(
            workspace
                .branch_status
                .as_ref()
                .unwrap()
                .selected
                .as_deref(),
            Some("diverged-topic")
        );
    });

    // Footer switch toggles allow_unmerged, and "Clean all contained" opens confirmation directly.
    let switch_center = cx
        .debug_bounds("branch_status_allow_unmerged")
        .unwrap()
        .center();
    cx.simulate_click(switch_center, gpui::Modifiers::default());
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(workspace.branch_status.as_ref().unwrap().allow_unmerged);
    });

    let clean_center = cx
        .debug_bounds("branch_status_delete_all")
        .unwrap()
        .center();
    cx.simulate_click(clean_center, gpui::Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_confirm").is_some());
}

#[gpui::test]
fn branch_status_check_slots_follow_zoom_and_title_bar_controls_stay_fixed(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = open_view(cx, measured_branch_status_state(RepoId(1), 0));
    cx.simulate_resize(gpui::size(gpui::px(1600.0), gpui::px(1000.0)));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx);
        });
    });
    redraw(cx);
    let profile = cx.debug_bounds("commit_profile_button").unwrap().size;
    for zoom in [80, 100, 150] {
        crate::view::panels::tests::set_ui_scale_percent_for_test(cx, &view, zoom);
        redraw(cx);
        let scale = crate::ui_scale::UiScale::from_percent(zoom);
        let check = cx
            .debug_bounds("branch_status_check_contained-topic")
            .unwrap();
        let row = cx
            .debug_bounds("branch_status_row_contained-topic")
            .unwrap();
        // Each edge is snapped to the nearest device pixel by layout.
        let pixel = cx.update(|window, _| gpui::px(1.0 / window.scale_factor()));
        assert!(
            (check.size.width - scale.px(20.0)).abs() <= pixel,
            "zoom {zoom}"
        );
        assert!(
            (check.size.height - scale.px(18.0)).abs() <= pixel,
            "zoom {zoom}"
        );
        assert!(row.contains(&check.center()));
        assert_eq!(
            cx.debug_bounds("commit_profile_button").unwrap().size,
            profile
        );
    }
}

#[gpui::test]
fn branch_status_arrow_keys_reveal_the_selected_row(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(cx, measured_branch_status_state(repo_id, 24));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx);
        });
    });
    redraw(cx);

    let viewport = cx.debug_bounds("branch_status_list").unwrap();
    assert!(
        cx.debug_bounds("branch_status_row_topic-23")
            .is_none_or(|row| row.top() >= viewport.bottom())
    );

    for (key, expected, selector) in [
        ("down", "topic-23", "branch_status_row_topic-23"),
        ("up", "main", "branch_status_row_main"),
    ] {
        cx.simulate_keystrokes(&[key; 25].join(" "));
        redraw(cx);
        cx.update(|_, app| {
            let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
            assert_eq!(
                workspace
                    .branch_status
                    .as_ref()
                    .unwrap()
                    .selected
                    .as_deref(),
                Some(expected)
            );
        });
        let row = cx.debug_bounds(selector).expect(selector);
        assert!(
            row.top() >= viewport.top() && row.bottom() <= viewport.bottom(),
            "{expected} should be fully visible: {row:?} in {viewport:?}"
        );
    }
}

#[gpui::test]
fn rebasing_a_branch_without_a_worktree_opens_the_finish_once_its_worktree_is_listed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::view::test_support::push_test_state;
    use gitcomet_core::domain::Worktree;
    use gitcomet_state::model::{FinishMode, Loadable};

    let repo_id = RepoId(1);
    let state = measured_branch_status_state(repo_id, 0);
    let (view, cx) = open_view(cx, state.clone());
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx);
        });
    });
    redraw(cx);
    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.clone();
        workspace.update(app, |this, cx| {
            this.branch_status_filter_input
                .update(cx, |input, cx| input.set_text("diverged", cx));
        });
    });
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_merge").is_some());
    let rebase = cx.debug_bounds("branch_status_rebase").unwrap().center();
    cx.simulate_click(rebase, gpui::Modifiers::default());
    redraw(cx);

    let pending = cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        workspace
            .branch_status
            .as_ref()
            .and_then(|draft| draft.pending_finish.clone())
            .expect("the finish waits for its worktree")
    });
    assert_eq!(pending.branch, "diverged-topic");
    assert_eq!(
        pending.target, "main",
        "the local branch of the origin/main base"
    );
    assert_eq!(pending.mode, FinishMode::RebaseOnto);
    assert!(cx.debug_bounds("branch_status_finish_wait").is_some());

    let mut repo = state.repos[0].clone();
    let mut trees = repo.worktrees.ready().unwrap().to_vec();
    trees.push(Worktree {
        path: pending.path.clone(),
        bare: false,
        head: None,
        branch: Some("diverged-topic".into()),
        detached: false,
    });
    repo.worktrees = Loadable::Ready(Arc::new(trees));
    let listed = app_state_with_repo(repo, repo_id);
    cx.update(|_, app| view.update(app, |this, cx| push_test_state(this, listed, cx)));
    redraw(cx);

    cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(
            workspace.route,
            Some((
                repo_id,
                WorktreePopoverKind::FinishSetup {
                    preselected: vec![pending.path.clone()],
                    target: Some("main".into()),
                    mode: Some(FinishMode::RebaseOnto),
                }
            ))
        );
        let setup = workspace.worktree_finish_setup.as_ref().expect("setup");
        let source = setup
            .rows
            .iter()
            .find(|row| row.path == pending.path)
            .expect("the new worktree is a source");
        assert!(source.selected, "preselected");
        assert!(source.remove_after, "the folder made for the finish goes");
        assert_eq!(setup.target_branch, "main");
    });
}

#[gpui::test]
fn branch_lifecycle_filters_agree_with_selection_and_do_not_preselect_deletions(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(cx, measured_branch_status_state(repo_id, 0));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.execute_command("branch-status", Some(window), cx)
        });
    });
    redraw(cx);
    cx.simulate_keystrokes("down");
    redraw(cx);
    cx.simulate_keystrokes("space");
    redraw(cx);
    for selector in [
        "branch_life_old",
        "branch_life_missing",
        "branch_life_contained",
    ] {
        let center = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(center, gpui::Modifiers::default());
        redraw(cx);
        cx.simulate_keystrokes("down");
        redraw(cx);
        assert!(cx.debug_bounds("branch_status_row_main").is_none());
        assert!(
            cx.debug_bounds("branch_status_row_diverged-topic")
                .is_none()
        );
        assert!(
            cx.debug_bounds("branch_status_row_contained-topic")
                .is_some()
        );
        cx.update(|_, app| {
            let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
            let draft = workspace.branch_status.as_ref().unwrap();
            assert_eq!(draft.selected.as_deref(), Some("contained-topic"));
            assert!(draft.checked.is_empty() && !draft.confirm_open && !draft.allow_unmerged);
        });
    }
    let center = cx.debug_bounds("branch_life_contained").unwrap().center();
    cx.simulate_click(center, gpui::Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("branch_status_row_main").is_some());
}
