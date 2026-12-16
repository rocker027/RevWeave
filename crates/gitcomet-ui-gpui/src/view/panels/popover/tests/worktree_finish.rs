use super::*;
use crate::localization::Language;
use crate::view::panels::tests::{app_state_with_repo, opening_repo_state};
use crate::view::test_support::{push_test_state, redraw};
use gitcomet_core::domain::{Branch, CommitId, Worktree};
use gitcomet_core::worktree_finish::{
    AgentDispatchAvailability, FinishOperation, FinishSnapshot, InstalledAgent, IntegrationPreview,
    TreeId,
};
use gitcomet_state::model::{
    AgentDispatchState, CleanupOutcome, DriftKind, FinishMode, FinishSource, FinishTarget,
    ItemOutcome, ItemPhase, Loadable, RepoId, RepoState, RunPhase, TargetHost, WorktreeFinishRun,
    WorktreeFinishRunId,
};
use std::path::PathBuf;

pub(super) const MAIN_WT: &str = "/tmp/ws-finish/main";
pub(super) const FEAT_A_WT: &str = "/tmp/ws-finish/wt-a";
pub(super) const FEAT_B_WT: &str = "/tmp/ws-finish/wt-b";

fn wt(path: &str, branch: Option<&str>) -> Worktree {
    Worktree {
        bare: false,
        path: PathBuf::from(path),
        head: Some(CommitId(Arc::from(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ))),
        branch: branch.map(str::to_string),
        detached: branch.is_none(),
    }
}

fn branch(name: &str) -> Branch {
    Branch {
        name: name.to_string(),
        target: CommitId(Arc::from("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
        upstream: None,
        divergence: None,
    }
}

pub(super) fn repo_with_worktrees(repo_id: RepoId) -> RepoState {
    let mut repo = opening_repo_state(repo_id, Path::new(MAIN_WT));
    repo.common_dir = Some(Arc::from(Path::new(MAIN_WT).join(".git")));
    repo.head_branch = Loadable::Ready("main".to_string());
    repo.branches = Loadable::Ready(Arc::new(vec![
        branch("main"),
        branch("feat/a"),
        branch("feat/b"),
    ]));
    repo.worktrees = Loadable::Ready(Arc::new(vec![
        wt(MAIN_WT, Some("main")),
        wt(FEAT_A_WT, Some("feat/a")),
        wt(FEAT_B_WT, Some("feat/b")),
    ]));
    repo
}

pub(super) fn open_view(
    cx: &mut gpui::TestAppContext,
    state: Arc<AppState>,
) -> (gpui::Entity<GitCometView>, &mut gpui::VisualTestContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store, events, None, window, cx)
    });
    cx.update(|window, app| {
        crate::app::bind_text_input_keys_for_test(app);
        view.update(app, |this, cx| {
            push_test_state(this, state, cx);
        });
        let _ = window.draw(app);
    });
    (view, cx)
}

pub(super) fn open_popover(
    view: &gpui::Entity<GitCometView>,
    cx: &mut gpui::VisualTestContext,
    kind: PopoverKind,
) {
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.popover_host.update(cx, |host, cx| {
                host.open_popover_centered(kind, window, cx);
            });
        });
    });
    redraw(cx);
}

pub(super) fn click_control(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let center = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    cx.simulate_click(center, gpui::Modifiers::default());
    redraw(cx);
}

pub(super) fn sample_run(
    repo_id: RepoId,
    run_id: WorktreeFinishRunId,
    phase: RunPhase,
    item_phase: ItemPhase,
) -> WorktreeFinishRun {
    WorktreeFinishRun {
        id: run_id,
        origin_repo_id: repo_id,
        common_dir: PathBuf::from(MAIN_WT).join(".git"),
        mode: FinishMode::MergeInto,
        target: FinishTarget {
            branch: "main".to_string(),
            initial_head: Some(CommitId("1111111111111111111111111111111111111111".into())),
            locked_head: Some(CommitId("1111111111111111111111111111111111111111".into())),
            host: TargetHost::OpenTab {
                repo_id,
                path: PathBuf::from(MAIN_WT),
            },
            snapshot: None,
        },
        sources: vec![FinishSource {
            path: PathBuf::from(FEAT_A_WT),
            branch: "feat/a".to_string(),
            locked_head: Some(CommitId("2222222222222222222222222222222222222222".into())),
            initial_snapshot: Some(FinishSnapshot {
                worktree_exists: true,
                head: Some(CommitId("2222222222222222222222222222222222222222".into())),
                branch: Some("feat/a".to_string()),
                ..Default::default()
            }),
            initial_active_sessions: Vec::new(),
            squash: false,
            remove_after: false,
            squash_message: None,
            preview: Loadable::Ready(IntegrationPreview {
                ahead: 1,
                behind: 0,
                merged_tree: Some(TreeId::from("tree_ok")),
                target_tree: Some(TreeId::from("tree_target")),
                ..Default::default()
            }),
            phase: item_phase,
            result_head: Some(CommitId("2222222222222222222222222222222222222222".into())),
            expected_merged_tree: None,
            had_conflict: false,
            conflict_stops: 0,
            conflict_stop: None,
            user_reviewed_resolution: false,
            dispatched_agent: false,
            agent_review: None,
            agent_receipt_unknown: false,
            pending_retry_operation_id: None,
            conflict_baseline_entries: None,
            pending_squash_range: None,
            cleanup_disqualified: None,
            cleanup: CleanupOutcome::NotRequested,
            cleanup_notes: Vec::new(),
            last_git_output: None,
        }],
        phase,
        preview_blockers: Vec::new(),
        preview_warnings: Vec::new(),
        agent_dispatch: AgentDispatchState {
            availability: Some(AgentDispatchAvailability::Available {
                executable: PathBuf::from("/usr/local/bin/orca"),
            }),
            installed: Loadable::Ready(vec![InstalledAgent {
                id: "claude".to_string(),
                name: "Claude".to_string(),
                is_default: true,
            }]),
            last_error: None,
        },
        temp_worktree_kept_note: None,
        cleanup_agent_check_unverified: false,
        running_terminal_paths: Vec::new(),
        resume_from: 0,
        next_agent_request_id: 1,
        pending_recheck_id: None,
        last_error: None,
    }
}

#[gpui::test]
fn worktree_finish_allows_tab_shortcuts_over_a_conflict_resolver(cx: &mut gpui::TestAppContext) {
    let first = RepoId(1);
    let second = RepoId(2);
    let mut repo = repo_with_worktrees(first);
    crate::view::panels::tests::set_test_conflict_status(
        &mut repo,
        "conflict.txt",
        gitcomet_core::domain::DiffArea::Unstaged,
    );
    let state = Arc::new(AppState {
        repos: vec![
            repo,
            opening_repo_state(second, Path::new("/tmp/ws-finish/other")),
        ],
        active_repo: Some(first),
        ..AppState::test_default()
    });
    let (view, cx) = open_view(cx, state.clone());
    cx.update(|_, app| {
        crate::app::bind_app_keys_for_test(app);
        view.read(app).store.replace_snapshot_for_test(state);
    });
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            first,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![],
                target: None,
                mode: None,
            },
        ),
    );
    assert!(cx.debug_bounds("worktree_finish_workspace").is_some());
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .diff_renderer
                .read(app)
                .is_conflict_resolver_active()
        );
    });
    cx.simulate_keystrokes("secondary-2");
    crate::view::test_support::drain_store_worker(&view, cx);
    cx.update(|_, app| assert_eq!(view.read(app).store.snapshot().active_repo, Some(second)));
}

#[gpui::test]
fn setup_initializes_after_worktrees_load_without_reopening(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let mut loading = repo_with_worktrees(repo_id);
    loading.worktrees = Loadable::Loading;
    loading.branches = Loadable::Loading;
    let (view, cx) = open_view(cx, app_state_with_repo(loading, repo_id));
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![PathBuf::from(FEAT_A_WT)],
                target: Some("main".to_string()),
                mode: Some(FinishMode::RebaseOnto),
            },
        ),
    );
    assert!(cx.debug_bounds("worktree_finish_setup_cancel").is_some());
    let mut only_worktrees = repo_with_worktrees(repo_id);
    only_worktrees.branches = Loadable::Loading;
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            push_test_state(this, app_state_with_repo(only_worktrees, repo_id), cx)
        })
    });
    redraw(cx);
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .main_pane
                .read(app)
                .worktree_finish
                .read(app)
                .worktree_finish_setup
                .is_none()
        );
        view.update(app, |this, cx| {
            push_test_state(
                this,
                app_state_with_repo(repo_with_worktrees(repo_id), repo_id),
                cx,
            );
        });
    });
    redraw(cx);
    cx.update(|_, app| {
        let host = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = host.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "main");
        assert_eq!(draft.mode, FinishMode::RebaseOnto);
        assert_eq!(draft.selected_requests().len(), 1);
        assert_eq!(draft.selected_requests()[0].path, Path::new(FEAT_A_WT));
    });
}

#[gpui::test]
fn t_u1_u2_u3_setup_defaults_unchecked_and_renders_mode_and_summary(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);

    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![PathBuf::from(FEAT_A_WT)],
                target: Some("main".to_string()),
                mode: None,
            },
        ),
    );

    // T-U1: Both per-source checkboxes default to false.
    cx.update(|_window, app| {
        let host = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = host
            .worktree_finish_setup
            .as_ref()
            .expect("setup draft initialized");
        assert_eq!(draft.target_branch, "main");
        assert_eq!(draft.mode, FinishMode::MergeInto);
        for row in &draft.rows {
            assert!(!row.squash, "Squash must default to unchecked");
            assert!(!row.remove_after, "Remove folder must default to unchecked");
        }
        assert!(
            draft.rows[1].selected,
            "preselected worktree should be checked"
        );
    });

    // The plan list shows from the start, also for a single source.
    let source_list = cx
        .debug_bounds("worktree_finish_sources_list")
        .expect("source list");
    let detail = cx
        .debug_bounds("worktree_finish_source_detail")
        .expect("selected source detail");
    assert!(
        source_list.right() <= detail.left(),
        "worktrees and details occupy separate columns"
    );
    let inspect = cx
        .debug_bounds("worktree_finish_src_inspect_2")
        .expect("second source")
        .center();
    cx.simulate_mouse_move(inspect, None, gpui::Modifiers::default());
    cx.simulate_click(inspect, gpui::Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_add_source_2").is_some());
    assert!(cx.debug_bounds("worktree_finish_src_squash_2").is_none());
    assert!(cx.debug_bounds("worktree_finish_src_squash_1").is_none());
    cx.update(|_window, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(editor.selected_path.as_deref(), Some(Path::new(FEAT_B_WT)));
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.selected_requests().len(), 1);
        assert_eq!(draft.selected_requests()[0].path, Path::new(FEAT_A_WT));
    });
    // Only included sources can be reordered. Text editing keeps those keys.
    assert!(cx.debug_bounds("worktree_finish_src_up_2").is_none());
    click_control(cx, "worktree_finish_add_source_2");
    assert!(cx.debug_bounds("worktree_finish_src_up_2").is_some());
    cx.update(|window, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let focus = editor.focus.clone();
        window.focus(&focus, app);
    });
    cx.simulate_keystrokes("alt-up");
    redraw(cx);
    let row_paths = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
            editor
                .worktree_finish_setup
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .map(|row| row.path.clone())
                .collect::<Vec<_>>()
        })
    };
    let reordered = vec![
        PathBuf::from(MAIN_WT),
        PathBuf::from(FEAT_B_WT),
        PathBuf::from(FEAT_A_WT),
    ];
    assert_eq!(row_paths(cx), reordered);
    click_control(cx, "worktree_finish_target_picker");
    click_control(cx, "worktree_finish_target_filter");
    cx.simulate_keystrokes("alt-down");
    redraw(cx);
    assert_eq!(row_paths(cx), reordered);
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_target_list").is_none());
    assert!(cx.debug_bounds("worktree_finish_target_picker").is_some());
    assert!(cx.debug_bounds("worktree_finish_mode_merge").is_some());
    assert!(cx.debug_bounds("worktree_finish_mode_rebase").is_some());
    assert!(cx.debug_bounds("worktree_finish_confirm_summary").is_some());
    assert!(cx.debug_bounds("worktree_finish_confirm_go").is_some());
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_workspace").is_none());
}

#[gpui::test]
fn t_u6_queue_panel_and_action_bar_banner_show_state_specific_controls(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let run_id = WorktreeFinishRunId(77);
    let mut state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::Paused { current: 0 },
            ItemPhase::PausedConflict {
                site: PathBuf::from(MAIN_WT),
                stops: 1,
                before_head: CommitId("1111111111111111111111111111111111111111".into()),
                snapshot: FinishSnapshot {
                    worktree_exists: true,
                    operation: FinishOperation::Merge,
                    unmerged: vec![PathBuf::from("conflict.rs")],
                    ..Default::default()
                },
            },
        ));
    let (view, cx) = open_view(cx, state);

    // Persistent Action Bar banner must be rendered while run is paused!
    assert!(
        cx.debug_bounds("worktree_finish_banner").is_some(),
        "action bar must display persistent Worktree Finish banner"
    );

    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo_id, WorktreePopoverKind::FinishQueue { run_id }),
    );
    assert!(cx.debug_bounds("worktree_finish_queue_detail").is_some());
    assert!(
        cx.debug_bounds("worktree_finish_actual_conflicts")
            .is_some()
    );
    assert!(cx.debug_bounds("worktree_finish_resolve_with_ai").is_some());
    assert!(cx.debug_bounds("worktree_finish_open_site").is_some());
    assert!(cx.debug_bounds("worktree_finish_recheck").is_some());
    assert!(cx.debug_bounds("worktree_finish_load_agents").is_some());
    assert!(
        cx.debug_bounds("worktree_finish_dispatch_agent_0")
            .is_some()
    );
    assert!(cx.debug_bounds("worktree_finish_skip").is_some());
    assert!(cx.debug_bounds("worktree_finish_abort_remaining").is_some());

    // Starting another finish while paused should resume the same queue.
    cx.simulate_keystrokes("escape");
    redraw(cx);
    click_control(cx, "finish_worktrees");
    assert!(
        cx.debug_bounds("worktree_finish_actual_conflicts")
            .is_some()
    );
    assert!(cx.debug_bounds("worktree_finish_queue_rows").is_none());
    assert!(cx.debug_bounds("worktree_finish_confirm_go").is_none());

    // Switch to AdoptCommit drift state -> Adopt & Rollback controls appear
    let mut adopt_state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut adopt_state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::Paused { current: 0 },
            ItemPhase::NeedsDecision {
                site: PathBuf::from(MAIN_WT),
                drift: DriftKind::AdoptCommit {
                    before_head: CommitId("1111111111111111111111111111111111111111".into()),
                    after_head: CommitId("3333333333333333333333333333333333333333".into()),
                    rebased_range: None,
                    snapshot: FinishSnapshot::default(),
                },
            },
        ));
    cx.update(|window, app| {
        view.update(app, |this, cx| push_test_state(this, adopt_state, cx));
        let _ = window.draw(app);
    });
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_adopt_commit").is_some());
    assert!(cx.debug_bounds("worktree_finish_rollback_commit").is_some());

    // Switch to Finished -> Dismiss button appears
    let mut done_state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut done_state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::Finished,
            ItemPhase::Done(ItemOutcome::NothingNew),
        ));
    cx.update(|window, app| {
        view.update(app, |this, cx| push_test_state(this, done_state, cx));
        let _ = window.draw(app);
    });
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_dismiss_run").is_some());
}

#[gpui::test]
fn queue_refreshes_when_a_manual_poll_recovers_without_a_phase_change(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let run_id = WorktreeFinishRunId(77);
    let mut state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::Paused { current: 0 },
            ItemPhase::AgentDispatched {
                site: MAIN_WT.into(),
                stops: 1,
                before_head: CommitId("target".into()),
                agent_id: "claude".into(),
                session_id: Some("original".into()),
                operation_id: None,
                launched_at: SystemTime::UNIX_EPOCH,
                last_polled_at: Some(SystemTime::now()),
                pending_poll_id: None,
                agent_state: None,
                last_assistant_message: None,
                timed_out: true,
                snapshot: FinishSnapshot::default(),
            },
        ));
    let queue = PopoverKind::worktree(repo_id, WorktreePopoverKind::FinishQueue { run_id });
    let (view, cx) = open_view(cx, state.clone());
    open_popover(&view, cx, queue);
    assert!(cx.debug_bounds("worktree_finish_agent_message").is_none());
    let ItemPhase::AgentDispatched {
        agent_state,
        timed_out,
        last_assistant_message,
        ..
    } = &mut Arc::make_mut(&mut state).worktree_finish_runs[0].sources[0].phase
    else {
        unreachable!()
    };
    *timed_out = false;
    *agent_state = Some(gitcomet_core::worktree_finish::AgentSessionState::Working);
    *last_assistant_message = Some("Resolving conflict.rs".into());
    cx.update(|_window, app| {
        view.update(app, |this, cx| push_test_state(this, state, cx));
    });
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_agent_message").is_some());
}

#[test]
fn t_u4_u5_entries_include_worktree_row_section_palette_and_branch_drop() {
    let repo_id = RepoId(1);
    let section_en =
        super::super::context_menu::worktree_section::model(repo_id, Language::English);
    assert!(section_en.items.iter().any(|item| matches!(
        item,
        ContextMenuItem::Entry { label, disabled: false, .. } if label.as_ref() == "Finish worktrees…"
    )));
    let section_zh =
        super::super::context_menu::worktree_section::model(repo_id, Language::TraditionalChinese);
    assert!(section_zh.items.iter().any(|item| matches!(
        item,
        ContextMenuItem::Entry { label, disabled: false, .. } if label.as_ref() == "收尾工作樹…"
    )));

    let row_en = super::super::context_menu::worktree::model(
        repo_id,
        Path::new(FEAT_A_WT),
        Some("feat/a"),
        false,
        false,
        false,
        Language::English,
    );
    assert!(row_en.items.iter().any(|item| matches!(
        item,
        ContextMenuItem::Entry { label, disabled: false, .. } if label.as_ref() == "Finish into…"
    )));
    // F10: protected worktree disables Remove… and Finish into…
    let row_protected = super::super::context_menu::worktree::model(
        repo_id,
        Path::new(FEAT_A_WT),
        Some("feat/a"),
        false,
        false,
        true,
        Language::English,
    );
    assert!(row_protected.items.iter().any(|item| matches!(
        item,
        ContextMenuItem::Entry { label, disabled: true, .. } if label.as_ref() == "Remove…"
    )));
    assert!(row_protected.items.iter().any(|item| matches!(
        item,
        ContextMenuItem::Entry { label, disabled: true, .. } if label.as_ref() == "Finish into…"
    )));

    // T-U5: Branch drop with neither end checked out in current tab, but source has a worktree
    let source = BranchMenuTarget::local("feat/a");
    let target = BranchMenuTarget::local("feat/b");
    let facts = super::super::context_menu::branch_drop::BranchDropFacts {
        current: Some("main"),
        current_upstream: None,
        merge_allowed: true,
        history_rewrite_busy: false,
        annex_pushes: false,
        source_worktree: Some(PathBuf::from(FEAT_A_WT)),
        target_worktree: Some(PathBuf::from(FEAT_B_WT)),
    };
    let (items, _) = super::super::context_menu::branch_drop::drop_items(
        repo_id,
        &super::super::context_menu::branch_drop::BranchDropEnd {
            target: &source,
            reference: "feat/a".to_string(),
        },
        &super::super::context_menu::branch_drop::BranchDropEnd {
            target: &target,
            reference: "feat/b".to_string(),
        },
        &facts,
        Language::English,
    );
    let enabled_entries: Vec<_> = items
        .iter()
        .filter(|i| {
            matches!(
                i,
                ContextMenuItem::Entry {
                    disabled: false,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(
        enabled_entries.len(),
        2,
        "T-U5: cross-worktree Finish & Rebase entries must be enabled"
    );
}

#[gpui::test]
fn f6_f7_setup_selects_and_filters_over_12_target_branches_with_unchecked_options(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let mut repo = repo_with_worktrees(repo_id);
    let mut branches = vec![branch("main")];
    for idx in 1..=15 {
        branches.push(branch(&format!("release-{idx:02}")));
    }
    repo.branches = Loadable::Ready(Arc::new(branches));
    let state = app_state_with_repo(repo, repo_id);
    let (view, cx) = open_view(cx, state);

    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![PathBuf::from(FEAT_A_WT), PathBuf::from(FEAT_B_WT)],
                target: Some("main".to_string()),
                mode: None,
            },
        ),
    );

    // F7: multi-source setup keeps MergeInto default and both per-source checkboxes false.
    cx.update(|_window, app| {
        let host = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = host
            .worktree_finish_setup
            .as_ref()
            .expect("setup draft initialized");
        assert_eq!(draft.mode, FinishMode::MergeInto);
        assert_eq!(draft.selected_requests().len(), 2);
        for req in draft.selected_requests() {
            assert!(!req.squash, "F7: squash must default to false");
            assert!(!req.remove_after, "F7: remove_after must default to false");
        }
    });

    // F6: A branch beyond the first twelve is searchable and selectable.
    assert!(cx.debug_bounds("worktree_finish_target_filter").is_none());
    click_control(cx, "worktree_finish_target_picker");
    assert!(
        cx.debug_bounds("worktree_finish_target_filter").is_some(),
        "F6: target branch filter input must be rendered"
    );
    assert!(cx.debug_bounds("worktree_finish_target_1").is_some());
    cx.simulate_input("15");
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_target_15").is_some());
    assert!(cx.debug_bounds("worktree_finish_target_1").is_none());
    click_control(cx, "worktree_finish_target_15");
    assert!(cx.debug_bounds("worktree_finish_target_list").is_none());
    click_control(cx, "worktree_finish_target_picker");
    assert!(cx.debug_bounds("worktree_finish_target_1").is_some());
    cx.simulate_keystrokes("escape");
    redraw(cx);
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "release-15");
        assert_eq!(draft.selected_requests().len(), 2);
    });

    // F7: opening batch FinishSetup without preselected sources also keeps Squash and Remove unchecked.
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: Vec::new(),
                target: None,
                mode: None,
            },
        ),
    );
    cx.update(|_window, app| {
        let host = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = host
            .worktree_finish_setup
            .as_ref()
            .expect("batch setup draft initialized");
        assert_eq!(draft.mode, FinishMode::MergeInto);
        assert!(
            draft
                .rows
                .iter()
                .all(|row| !row.squash && !row.remove_after)
        );
    });
}

#[gpui::test]
fn target_picker_repreviews_merge_and_rebase_and_confirms_only_the_current_target(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state.clone());
    let store = cx.update(|_, app| view.read(app).store.clone());
    store.replace_snapshot_for_test(state.clone());
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into(), FEAT_B_WT.into()],
                target: Some("main".into()),
                mode: None,
            },
        ),
    );

    click_control(cx, "worktree_finish_target_picker");
    click_control(cx, "worktree_finish_target_2");
    assert!(cx.debug_bounds("worktree_finish_target_list").is_none());
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "feat/b");
        assert!(
            !draft
                .rows
                .iter()
                .find(|row| row.path == Path::new(FEAT_B_WT))
                .unwrap()
                .selected
        );
    });

    let requested_preview = |cx: &mut gpui::VisualTestContext, mode| {
        crate::view::test_support::drain_store_worker(&view, cx);
        let snapshot = store.snapshot();
        let preview = snapshot
            .worktree_finish_runs
            .last()
            .expect("preview request");
        assert_eq!(preview.target.branch, "feat/b");
        assert_eq!(preview.mode, mode);
        assert_eq!(preview.sources.len(), 1);
        assert_eq!(preview.sources[0].branch, "feat/a");
        preview.id
    };
    let show_ready_preview = |cx: &mut gpui::VisualTestContext, id, branch: &str, mode| {
        let mut run = sample_run(
            repo_id,
            id,
            RunPhase::AwaitingConfirm { fingerprint: 8 },
            ItemPhase::Queued,
        );
        run.mode = mode;
        run.target.branch = branch.to_owned();
        if mode == FinishMode::RebaseOnto {
            run.target.host = TargetHost::NotNeeded;
        } else if branch == "feat/b" {
            run.target.host = TargetHost::LinkedWorktree {
                path: FEAT_B_WT.into(),
            };
        }
        let mut snapshot = state.clone();
        Arc::make_mut(&mut snapshot).worktree_finish_runs.push(run);
        store.replace_snapshot_for_test(snapshot.clone());
        cx.update(|_, app| {
            view.update(app, |this, cx| push_test_state(this, snapshot, cx));
        });
        redraw(cx);
    };

    let merge_id = requested_preview(cx, FinishMode::MergeInto);
    // A delayed preview can be ready and have exactly the right sources but target main.
    show_ready_preview(cx, WorktreeFinishRunId(800), "main", FinishMode::MergeInto);
    click_control(cx, "worktree_finish_confirm_go");
    assert!(cx.debug_bounds("worktree_finish_target_picker").is_some());

    show_ready_preview(cx, merge_id, "feat/b", FinishMode::MergeInto);
    click_control(cx, "worktree_finish_mode_rebase");
    let rebase_id = requested_preview(cx, FinishMode::RebaseOnto);
    assert_ne!(merge_id, rebase_id);
    show_ready_preview(cx, merge_id, "feat/b", FinishMode::MergeInto);
    click_control(cx, "worktree_finish_confirm_go");
    assert!(cx.debug_bounds("worktree_finish_target_picker").is_some());

    show_ready_preview(cx, rebase_id, "feat/b", FinishMode::RebaseOnto);
    click_control(cx, "worktree_finish_confirm_go");
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert_eq!(
            editor.route,
            Some((
                repo_id,
                WorktreePopoverKind::FinishQueue { run_id: rebase_id }
            ))
        );
    });
    crate::view::test_support::drain_store_worker(&view, cx);
    let snapshot = store.snapshot();
    let confirmed = snapshot.worktree_finish_runs.last().unwrap();
    assert_eq!(confirmed.id, rebase_id);
    assert_eq!(confirmed.target.branch, "feat/b");
    assert!(!confirmed.is_initial_draft());
}

#[gpui::test]
fn setup_compares_order_and_custom_squash_message_against_the_preview(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into(), FEAT_B_WT.into()],
                target: Some("main".into()),
                mode: None,
            },
        ),
    );
    let mut draft = cx.update(|_, app| {
        view.read(app)
            .main_pane
            .read(app)
            .worktree_finish
            .read(app)
            .worktree_finish_setup
            .clone()
            .unwrap()
    });
    let mut run = sample_run(
        repo_id,
        WorktreeFinishRunId(811),
        RunPhase::AwaitingConfirm { fingerprint: 2 },
        ItemPhase::Queued,
    );
    let mut second = run.sources[0].clone();
    second.path = FEAT_B_WT.into();
    second.branch = "feat/b".into();
    run.sources.push(second);
    assert!(draft.matches_run(&run));
    draft.rows.swap(1, 2);
    assert!(!draft.matches_run(&run));
    run.sources.swap(0, 1);
    draft.rows[1].squash = true;
    draft.rows[1].squash_message = Some("Updated squash message".into());
    run.sources[0].squash = true;
    run.sources[0].squash_message = Some("Original squash message".into());
    assert!(!draft.matches_run(&run));
    run.sources[0]
        .squash_message
        .clone_from(&draft.rows[1].squash_message);
    assert!(draft.matches_run(&run));
}

#[gpui::test]
fn f5_f8_queue_ui_hides_dispatch_while_launching_and_shows_reconfirm_after_refresh(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let run_id = WorktreeFinishRunId(88);

    // F5: while AgentLaunching is in flight, dispatch buttons must NOT be rendered.
    let mut launching_state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut launching_state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::Paused { current: 0 },
            ItemPhase::AgentLaunching {
                site: PathBuf::from(MAIN_WT),
                stops: 1,
                before_head: CommitId("1111111111111111111111111111111111111111".into()),
                agent_id: "claude".to_string(),
                request_id: 1,
                started_at: std::time::SystemTime::UNIX_EPOCH,
                snapshot: FinishSnapshot::default(),
            },
        ));
    let (view, cx) = open_view(cx, launching_state);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo_id, WorktreePopoverKind::FinishQueue { run_id }),
    );
    assert!(
        cx.debug_bounds("worktree_finish_agent_launching").is_some(),
        "F5: launching indicator must be rendered"
    );
    assert!(
        cx.debug_bounds("worktree_finish_dispatch_agent_0")
            .is_none(),
        "F5: dispatch button must not be available while launch is in flight"
    );

    // F8: after RefreshPreview finishes, Queue panel shows explicit re-confirm button.
    let mut reconfirm_state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut reconfirm_state)
        .worktree_finish_runs
        .push(sample_run(
            repo_id,
            run_id,
            RunPhase::AwaitingConfirm { fingerprint: 9999 },
            ItemPhase::Queued,
        ));
    cx.update(|window, app| {
        view.update(app, |this, cx| push_test_state(this, reconfirm_state, cx));
        let _ = window.draw(app);
    });
    redraw(cx);
    assert!(
        cx.debug_bounds("worktree_finish_reconfirm_go").is_some(),
        "F8: Queue panel must render explicit second-confirmation button after RefreshPreview"
    );
}

#[gpui::test]
fn f10_active_finish_run_disables_conflicting_branch_and_commit_menu_entries(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let view_id = RepoId(2);
    let indep_id = RepoId(3);
    let run_id = WorktreeFinishRunId(99);
    let mut state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let mut view_repo = opening_repo_state(view_id, Path::new("/tmp/ws-finish/wt-view"));
    view_repo.common_dir = Some(Arc::from(Path::new(MAIN_WT).join(".git")));
    view_repo.head_branch = Loadable::Ready("view".to_string());
    view_repo.branches = Loadable::Ready(Arc::new(vec![
        branch("main"),
        branch("feat/a"),
        branch("view"),
        branch("unrelated"),
    ]));
    let mut indep_repo = opening_repo_state(indep_id, Path::new("/tmp/ws-independent/main"));
    indep_repo.common_dir = Some(Arc::from(Path::new("/tmp/ws-independent/main/.git")));
    indep_repo.head_branch = Loadable::Ready("dev".to_string());
    indep_repo.branches = Loadable::Ready(Arc::new(vec![branch("main"), branch("dev")]));
    {
        let s = Arc::make_mut(&mut state);
        s.repos.push(view_repo);
        s.repos.push(indep_repo);
        s.worktree_finish_runs.push(sample_run(
            repo_id,
            run_id,
            RunPhase::Paused { current: 0 },
            ItemPhase::PausedConflict {
                site: PathBuf::from(MAIN_WT),
                stops: 1,
                before_head: CommitId("1111111111111111111111111111111111111111".into()),
                snapshot: FinishSnapshot::default(),
            },
        ));
    }
    let (view, cx) = open_view(cx, state);

    cx.update(|_window, app| {
        let host_entity = view.read(app).popover_host.clone();
        host_entity.update(app, |host, cx| {
            let branch_menu = host
                .context_menu_model(
                    &PopoverKind::BranchMenu {
                        repo_id,
                        target: BranchMenuTarget::local("feat/a"),
                    },
                    cx,
                )
                .expect("branch context menu model");
            // Opening the other worktree is navigation, so it remains
            // available while Git mutations are blocked on this checkout.
            assert!(matches!(
                &branch_menu.items[branch_menu.first_selectable().unwrap()],
                ContextMenuItem::Entry { label, action, .. }
                    if label == "Open worktree" && matches!(
                        action.as_ref(),
                        ContextMenuAction::OpenRepo { path } if path == Path::new(FEAT_A_WT)
                    )
            ));
            assert!(!branch_menu.items.iter().any(|item| matches!(
                item,
                ContextMenuItem::Entry { action, .. } if matches!(
                    action.as_ref(), ContextMenuAction::CheckoutBranch { .. }
                )
            )));
            for required_disabled in [
                "Merge feat/a into main",
                "Squash feat/a into main",
                "Rename branch",
                "Delete branch",
            ] {
                assert!(
                    branch_menu.items.iter().any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { label, disabled: true, .. }
                            if label.starts_with(required_disabled)
                    )),
                    "F10: branch menu entry '{required_disabled}' must be disabled during active finish run"
                );
            }

            // Third linked worktree sharing common_dir: protected `main` disables Rename/Delete/Checkout,
            // while unrelated branch remains enabled.
            let third_protected_menu = host
                .context_menu_model(
                    &PopoverKind::BranchMenu {
                        repo_id: view_id,
                        target: BranchMenuTarget::local("main"),
                    },
                    cx,
                )
                .expect("third tab protected branch menu");
            for required_disabled in ["Checkout", "Rename branch", "Delete branch"] {
                assert!(
                    third_protected_menu.items.iter().any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { label, disabled: true, .. }
                            if label.starts_with(required_disabled)
                    )),
                    "F10: third tab must disable '{required_disabled}' on protected branch 'main'"
                );
            }
            let third_unrelated_menu = host
                .context_menu_model(
                    &PopoverKind::BranchMenu {
                        repo_id: view_id,
                        target: BranchMenuTarget::local("unrelated"),
                    },
                    cx,
                )
                .expect("third tab unrelated branch menu");
            for required_enabled in ["Checkout", "Rename branch", "Delete branch"] {
                assert!(
                    third_unrelated_menu.items.iter().any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { label, disabled: false, .. }
                            if label.starts_with(required_enabled)
                    )),
                    "F10: third tab must keep '{required_enabled}' enabled on unrelated branch"
                );
            }

            // Independent repo with different common_dir must keep its own `main` enabled!
            let indep_menu = host
                .context_menu_model(
                    &PopoverKind::BranchMenu {
                        repo_id: indep_id,
                        target: BranchMenuTarget::local("main"),
                    },
                    cx,
                )
                .expect("independent repo branch menu");
            for required_enabled in ["Checkout", "Rename branch", "Delete branch"] {
                assert!(
                    indep_menu.items.iter().any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { label, disabled: false, .. }
                            if label.starts_with(required_enabled)
                    )),
                    "F10: independent repo must keep '{required_enabled}' enabled on its own 'main'"
                );
            }

            let pull_menu = host
                .context_menu_model(&PopoverKind::PullPicker, cx)
                .expect("pull picker menu model");
            for required_disabled in [
                "Pull (default)",
                "Pull (rebase)",
                "Prune merged branches",
            ] {
                assert!(
                    pull_menu.items.iter().any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { label, disabled: true, .. }
                            if label.as_ref() == required_disabled
                    )),
                    "F10: pull menu entry '{required_disabled}' must be disabled during active finish run"
                );
            }
        });
    });
}

#[test]
fn worktree_finish_merge_execution_location_waits_for_a_resolved_preview() {
    use crate::view::panes::worktree_finish::setup::execution_location_summary;

    let language = Language::TraditionalChinese;
    let mut run = sample_run(
        RepoId(1),
        WorktreeFinishRunId(301),
        RunPhase::Previewing,
        ItemPhase::Queued,
    );
    run.target.host = TargetHost::NotNeeded;
    assert_eq!(
        execution_location_summary(language, FinishMode::MergeInto, true, Some(&run)),
        "正在確認執行地點…"
    );
    assert_eq!(
        execution_location_summary(language, FinishMode::MergeInto, true, None),
        "正在確認執行地點…"
    );
    assert!(
        execution_location_summary(language, FinishMode::MergeInto, false, None)
            .contains("請選取來源工作樹")
    );
    assert!(
        execution_location_summary(language, FinishMode::RebaseOnto, true, Some(&run))
            .contains("目標分支不會移動")
    );

    run.phase = RunPhase::AwaitingConfirm { fingerprint: 31 };
    run.preview_blockers.push("Preview failed".to_string());
    assert_eq!(
        execution_location_summary(language, FinishMode::MergeInto, true, Some(&run)),
        "無法確認執行地點，請查看預覽錯誤。"
    );
    run.target.host = TargetHost::OpenTab {
        repo_id: RepoId(1),
        path: PathBuf::from(MAIN_WT),
    };
    assert_eq!(
        execution_location_summary(language, FinishMode::MergeInto, true, Some(&run)),
        format!("執行地點：{MAIN_WT}（已開分頁）")
    );
    assert!(
        !run.can_confirm(),
        "preview errors must retain their confirmation blocker"
    );
}

#[gpui::test]
fn worktree_finish_conflict_paths_expand_and_clear_when_the_draft_changes(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![PathBuf::from(FEAT_A_WT)],
                target: Some("main".to_string()),
                mode: Some(FinishMode::MergeInto),
            },
        ),
    );
    let mut state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let mut run = sample_run(
        repo_id,
        WorktreeFinishRunId(302),
        RunPhase::AwaitingConfirm { fingerprint: 32 },
        ItemPhase::Queued,
    );
    let Loadable::Ready(preview) = &mut run.sources[0].preview else {
        unreachable!();
    };
    preview.conflict_paths = vec![PathBuf::from("src/main.rs"), PathBuf::from("README.md")];
    preview.ahead = 4;
    preview.commit_subjects = (1..=4).map(|n| format!("Commit {n}")).collect();
    preview.touched_paths = preview.conflict_paths.clone();
    Arc::make_mut(&mut state).worktree_finish_runs.push(run);
    cx.update(|window, app| {
        view.update(app, |this, cx| push_test_state(this, state, cx));
        let _ = window.draw(app);
    });
    redraw(cx);
    assert!(
        cx.debug_bounds("worktree_finish_conflicts_toggle_1")
            .is_some()
    );
    assert!(
        cx.debug_bounds("worktree_finish_conflict_path_1_0")
            .is_none()
    );

    assert!(cx.debug_bounds("worktree_finish_commit_2").is_some());
    assert!(cx.debug_bounds("worktree_finish_commit_3").is_none());
    click_control(cx, "worktree_finish_changes_1");
    assert!(cx.debug_bounds("worktree_finish_commit_3").is_some());
    click_control(cx, "worktree_finish_changes_1");
    assert!(cx.debug_bounds("worktree_finish_commit_3").is_none());

    let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let center = cx
            .debug_bounds(selector)
            .expect("visible conflict control")
            .center();
        cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
        cx.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.run_until_parked();
        redraw(cx);
    };
    click(cx, "worktree_finish_conflicts_toggle_1");
    assert!(
        cx.debug_bounds("worktree_finish_conflict_path_1_0")
            .is_some()
    );
    assert!(
        cx.debug_bounds("worktree_finish_conflict_path_1_1")
            .is_some()
    );
    click(cx, "worktree_finish_conflicts_toggle_1");
    assert!(
        cx.debug_bounds("worktree_finish_conflict_path_1_0")
            .is_none()
    );
    click(cx, "worktree_finish_conflicts_toggle_1");
    click(cx, "worktree_finish_mode_rebase");
    assert!(
        cx.debug_bounds("worktree_finish_conflict_path_1_0")
            .is_none()
    );
    cx.update(|_window, app| {
        let draft = view
            .read(app)
            .main_pane
            .read(app)
            .worktree_finish
            .read(app)
            .worktree_finish_setup
            .as_ref()
            .unwrap();
        assert!(draft.expanded_conflict_paths.is_empty());
        assert_eq!(draft.mode, FinishMode::RebaseOnto);
    });
}

#[gpui::test]
fn worktree_finish_blocked_preview_can_be_refreshed_without_confirming(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![PathBuf::from(FEAT_A_WT)],
                target: Some("main".to_owned()),
                mode: Some(FinishMode::MergeInto),
            },
        ),
    );
    let mut run = sample_run(
        repo_id,
        WorktreeFinishRunId(401),
        RunPhase::AwaitingConfirm { fingerprint: 85 },
        ItemPhase::Queued,
    );
    run.preview_blockers
        .push("Commit local changes in the target worktree first.".to_owned());
    let mut state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    Arc::make_mut(&mut state)
        .worktree_finish_runs
        .push(run.clone());
    cx.update(|window, app| {
        view.update(app, |this, cx| push_test_state(this, state, cx));
        let _ = window.draw(app);
    });
    redraw(cx);
    assert!(cx.debug_bounds("worktree_finish_confirm_hint").is_some());
    click_control(cx, "worktree_finish_preview_again");
    cx.update(|_, app| {
        let host = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = host
            .worktree_finish_setup
            .as_ref()
            .expect("refresh stays in setup");
        assert!(
            !draft.matches_run(&run),
            "the blocked preview is superseded"
        );
        assert_eq!(draft.target_branch, "main");
        let requests = draft.selected_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, Path::new(FEAT_A_WT));
        assert!(!requests[0].squash && !requests[0].remove_after);
    });
    assert!(cx.debug_bounds("worktree_finish_preview_again").is_none());
}

#[gpui::test]
fn finish_sources_follow_selection_and_append_in_click_order(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(
        cx,
        app_state_with_repo(repo_with_worktrees(repo_id), repo_id),
    );
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![],
                target: Some("main".into()),
                mode: None,
            },
        ),
    );
    let selection = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
            let draft = editor.worktree_finish_setup.as_ref().unwrap();
            draft
                .selected_requests()
                .into_iter()
                .map(|s| s.branch)
                .collect::<Vec<_>>()
        })
    };
    assert!(cx.debug_bounds("worktree_finish_src_remove_1").is_none());
    // Choosing Finish in a row's menu adds it to the end of the plan.
    click_control(cx, "worktree_finish_src_verb_2");
    click_control(cx, "worktree_finish_verb_finish");
    assert!(cx.debug_bounds("worktree_finish_src_squash_2").is_some());
    click_control(cx, "worktree_finish_src_remove_2");
    click_control(cx, "worktree_finish_src_verb_1");
    click_control(cx, "worktree_finish_verb_finish");
    assert_eq!(selection(cx), ["feat/b", "feat/a"]);
    cx.update(|window, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert!(draft.rows[1].remove_after && !draft.rows[2].remove_after);
        window.focus(&editor.focus.clone(), app);
    });
    cx.simulate_keystrokes("space");
    redraw(cx);
    assert_eq!(selection(cx), ["feat/b"]);
    cx.simulate_keystrokes("space");
    redraw(cx);
    assert_eq!(selection(cx), ["feat/b", "feat/a"]);
    cx.simulate_keystrokes("end space");
    redraw(cx);
    assert_eq!(
        selection(cx),
        ["feat/b", "feat/a"],
        "target cannot become a source"
    );
    click_control(cx, "worktree_finish_src_inspect_2");
    click_control(cx, "worktree_finish_target_picker");
    click_control(cx, "worktree_finish_target_1");
    assert_eq!(selection(cx), ["feat/b"]);
    assert!(cx.debug_bounds("worktree_finish_src_squash_1").is_some());
}

#[gpui::test]
fn finish_layout_keeps_preview_and_confirmation_visible(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(
        cx,
        app_state_with_repo(repo_with_worktrees(repo_id), repo_id),
    );
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into()],
                target: Some("main".into()),
                mode: None,
            },
        ),
    );
    for (width, locale) in [
        (820., Language::TraditionalChinese),
        (820., Language::English),
        (1280., Language::English),
    ] {
        cx.update(|window, app| {
            app.set_global(locale);
            window.refresh();
        });
        cx.simulate_resize(gpui::size(px(width), px(620.)));
        redraw(cx);
        let mut bounds = |id: &'static str| cx.debug_bounds(id).expect(id);
        let workspace = bounds("worktree_finish_workspace");
        let detail = bounds("worktree_finish_source_detail");
        let confirm = bounds("worktree_finish_confirm_go");
        let direction = bounds("worktree_finish_direction");
        let cancel = bounds("worktree_finish_setup_cancel");
        let target = bounds("worktree_finish_target_picker");
        let list = bounds("worktree_finish_sources_list");
        // The target is the plan list's anchor row.
        assert!(target.left() >= list.left() && target.right() <= list.right());
        assert!(cancel.right() <= confirm.left() && cancel.left() >= workspace.left());
        assert!(direction.left() >= workspace.left() && direction.right() <= workspace.right());
        assert!(detail.size.height >= px(150.), "{detail:?}");
        assert!(detail.bottom() <= confirm.top() && confirm.bottom() <= workspace.bottom());
        assert!(confirm.right() <= workspace.right());
    }
    click_control(cx, "worktree_finish_src_inspect_2");
    click_control(cx, "worktree_finish_add_source_2");
    cx.simulate_resize(gpui::size(px(820.), px(620.)));
    redraw(cx);
    let list = cx.debug_bounds("worktree_finish_sources_list").unwrap();
    let detail = cx.debug_bounds("worktree_finish_source_detail").unwrap();
    assert!(list.right() <= detail.left() && list.size.height >= px(150.));
    // Order and the folder option sit on the plan row; the detail column
    // keeps the focused source's own options.
    for id in [
        "worktree_finish_src_up_2",
        "worktree_finish_src_down_2",
        "worktree_finish_src_folder_2",
    ] {
        let button = cx.debug_bounds(id).expect(id);
        assert!(
            button.left() >= list.left() && button.right() <= list.right(),
            "{id} outside {list:?}: {button:?}"
        );
    }
    let remove = cx
        .debug_bounds("worktree_finish_src_remove_2")
        .expect("remove option");
    assert!(
        remove.left() >= detail.left()
            && remove.right() <= detail.right()
            && remove.bottom() <= detail.bottom(),
        "remove option outside {detail:?}: {remove:?}"
    );
    assert!(
        cx.debug_bounds("worktree_finish_src_inspect_2")
            .unwrap()
            .right()
            <= list.right()
    );
}

#[gpui::test]
fn finish_uses_primary_target_and_keeps_options_when_adding_sources(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let mut repo = repo_with_worktrees(repo_id);
    repo.head_branch = Loadable::Ready("feat/b".into());
    let (view, cx) = open_view(cx, app_state_with_repo(repo, repo_id));
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into()],
                target: None,
                mode: None,
            },
        ),
    );
    assert!(cx.debug_bounds("worktree_finish_sources_list").is_some());
    click_control(cx, "worktree_finish_src_squash_1");
    click_control(cx, "worktree_finish_src_remove_1");
    click_control(cx, "worktree_finish_src_inspect_2");
    click_control(cx, "worktree_finish_add_source_2");
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "main");
        assert_eq!(draft.selected_requests().len(), 2);
        assert!(draft.rows[1].squash && draft.rows[1].remove_after);
    });
}

#[gpui::test]
fn worktree_finish_requires_explicit_target_when_primary_is_detached(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(1);
    let mut repo = repo_with_worktrees(repo_id);
    repo.head_branch = Loadable::Ready("feat/b".into());
    let mut primary = wt(MAIN_WT, None);
    primary.detached = true;
    repo.worktrees = Loadable::Ready(Arc::new(vec![
        primary,
        wt(FEAT_A_WT, Some("feat/a")),
        wt(FEAT_B_WT, Some("feat/b")),
    ]));
    let (view, cx) = open_view(cx, app_state_with_repo(repo, repo_id));
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_A_WT.into(), FEAT_B_WT.into()],
                target: None,
                mode: None,
            },
        ),
    );
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = editor.worktree_finish_setup.as_ref().unwrap();
        assert!(draft.target_branch.is_empty());
        assert_eq!(draft.selected_requests().len(), 2);
    });
    assert!(cx.debug_bounds("worktree_finish_confirm_hint").is_some());
}

#[gpui::test]
fn batch_finish_preserves_preselected_execution_order(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let (view, cx) = open_view(
        cx,
        app_state_with_repo(repo_with_worktrees(repo_id), repo_id),
    );
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![FEAT_B_WT.into(), FEAT_A_WT.into()],
                target: Some("main".into()),
                mode: None,
            },
        ),
    );
    cx.update(|_, app| {
        let editor = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let requests = editor
            .worktree_finish_setup
            .as_ref()
            .unwrap()
            .selected_requests();
        assert_eq!(
            requests
                .iter()
                .map(|r| r.path.as_path())
                .collect::<Vec<_>>(),
            vec![Path::new(FEAT_B_WT), Path::new(FEAT_A_WT)]
        );
    });
}

#[gpui::test]
fn worktree_finish_shared_paths_compare_only_matching_merge_sources(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(1);
    let state = app_state_with_repo(repo_with_worktrees(repo_id), repo_id);
    let (view, cx) = open_view(cx, state.clone());
    let setup = |preselected| {
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected,
                target: None,
                mode: None,
            },
        )
    };
    open_popover(&view, cx, setup(vec![FEAT_A_WT.into(), FEAT_B_WT.into()]));
    let mut run = sample_run(
        repo_id,
        WorktreeFinishRunId(922),
        RunPhase::AwaitingConfirm { fingerprint: 42 },
        ItemPhase::Queued,
    );
    let mut second = run.sources[0].clone();
    second.path = FEAT_B_WT.into();
    second.branch = "feat/b".into();
    second.locked_head = Some(CommitId("3".repeat(40).into()));
    run.sources.push(second);
    let show = |run: &WorktreeFinishRun, cx: &mut gpui::VisualTestContext| {
        let mut state = state.clone();
        Arc::make_mut(&mut state)
            .worktree_finish_runs
            .push(run.clone());
        cx.update(|window, app| {
            view.update(app, |this, cx| push_test_state(this, state, cx));
            let _ = window.draw(app);
        });
        redraw(cx);
    };
    let Loadable::Ready(a) = &mut run.sources[0].preview else {
        unreachable!()
    };
    a.touched_paths = vec!["a".into(), "a".into(), "src/main.rs".into()];
    show(&run, cx);
    assert!(cx.debug_bounds("finish_shared_toggle").is_none());
    let Loadable::Ready(b) = &mut run.sources[1].preview else {
        unreachable!()
    };
    b.touched_paths = vec!["b".into(), "src/main.rs".into()];
    run.mode = FinishMode::RebaseOnto;
    show(&run, cx);
    assert!(cx.debug_bounds("finish_shared_toggle").is_none());
    run.mode = FinishMode::MergeInto;
    run.sources.swap(0, 1);
    show(&run, cx);
    assert!(cx.debug_bounds("finish_shared_toggle").is_none());
    run.sources.swap(0, 1);
    show(&run, cx);
    assert!(cx.debug_bounds("finish_shared_path_0").is_none());
    click_control(cx, "finish_shared_toggle");
    assert!(cx.debug_bounds("finish_shared_path_1").is_none());
    click_control(cx, "finish_shared_path_0");
    assert!(cx.debug_bounds("finish_shared_source_0").is_some());
    assert!(cx.debug_bounds("finish_shared_source_1").is_some());
    click_control(cx, "finish_shared_side_0_1");
    assert!(cx.debug_bounds("finish_compare_1_0").is_some());
    assert!(cx.debug_bounds("finish_compare_0_1").is_none());
    // The synthetic view has no registered repository to verify. Full
    // navigation and return are exercised against real worktrees in batch.rs.
    click_control(cx, "finish_compare_1_0");
    cx.run_until_parked();
    redraw(cx);
    assert!(cx.debug_bounds("finish_shared_stale").is_some());
    click_control(cx, "finish_shared_back");
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(finish.route.is_some());
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.selected_requests().len(), 2);
        assert!(draft.matches_run(&run));
    });
}
