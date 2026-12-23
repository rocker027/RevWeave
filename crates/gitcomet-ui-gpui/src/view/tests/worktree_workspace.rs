mod batch;
mod interaction;
mod layout;

use super::extension_view_panels::{click, shows};
use super::*;
use crate::test_support::git;
use crate::view::repository_views::MainSlot;
use gitcomet_state::model::SidebarMode;

fn commit_sync_file(workdir: &Path, text: &[u8]) {
    std::fs::write(workdir.join("shared.txt"), text).unwrap();
    git(workdir, &["add", "shared.txt"]);
    git(workdir, &["commit", "-qm", "Edit shared file"]);
}

pub(super) fn divergent_sync_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (temp, root, primary) = primary_repo();
    commit_sync_file(&primary, b"base\n");
    git(&primary, &["worktree", "add", "-qb", "topic", "../topic"]);
    let linked = root.join("topic");
    commit_sync_file(&linked, b"topic\n");
    commit_sync_file(&primary, b"primary\n");
    (temp, primary, linked)
}

fn wait_for_sync_control(
    selector: &'static str,
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<GitCometView>,
) {
    pump_until(cx, selector, |cx| {
        sync_view_snapshot(cx, view);
        shows(cx, selector)
            && (selector != "worktree_sync_open"
                || cx.update(|_, app| {
                    let root = view.read(app);
                    root.active_repo().is_some_and(|repo| {
                        root.sidebar_pane
                            .read(app)
                            .worktree_workspace_counts_for_test(&repo.spec.workdir)
                            .is_some()
                    })
                }))
    });
}

#[gpui::test]
fn worktree_sync_picker_changes_base_and_fast_forwards_only_the_linked_checkout(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, root, primary) = primary_repo();
    let linked = root.join("topic");
    git(&primary, &["worktree", "add", "-qb", "topic", "../topic"]);
    git(&primary, &["remote", "add", "origin", "../remote.git"]);
    git(
        &primary,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git(
        &primary,
        &["branch", "--set-upstream-to=origin/main", "main"],
    );
    commit_sync_file(&primary, b"incoming\n");
    std::fs::write(primary.join("shared.txt"), b"my draft\n").unwrap();
    let primary_head = git(&primary, &["rev-parse", "HEAD"]);

    let (store, view, cx) = open_workspace(cx, &linked);
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_direction", cx, &view);
    assert!(shows(cx, "worktree_sync_commit_0"));
    assert!(shows(cx, "worktree_sync_recommendation"));
    click(cx, "worktree_sync_source_upstream");
    wait_for_sync_control("worktree_sync_noop", cx, &view);
    assert!(!shows(cx, "worktree_sync_commit_0"));
    assert!(!shows(cx, "worktree_sync_recommendation"));
    click(cx, "worktree_sync_source_primary");
    wait_for_sync_control("worktree_sync_strategy_ff", cx, &view);
    let before = store.snapshot().repos[0].ops_rev;
    click(cx, "worktree_sync_confirm");
    pump_until(cx, "Fast-forward applied to topic", |cx| {
        sync_view_snapshot(cx, &view);
        // Git can update the worktree before it moves the branch ref.
        let repo = &store.snapshot().repos[0];
        repo.ops_rev != before && repo.local_actions_in_flight == 0
    });
    assert_eq!(
        std::fs::read(linked.join("shared.txt")).unwrap(),
        b"incoming\n"
    );
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), primary_head);
    assert_eq!(git(&primary, &["rev-parse", "HEAD"]), primary_head);
    assert_eq!(
        std::fs::read(primary.join("shared.txt")).unwrap(),
        b"my draft\n"
    );
}

#[gpui::test]
fn worktree_sync_conflict_opens_the_linked_checkout_three_way_resolver(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();

    let (store, view, cx) = open_repository_window(cx, &linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_strategy_merge", cx, &view);
    click(cx, "worktree_sync_strategy_merge");
    click(cx, "worktree_sync_confirm");
    pump_until(cx, "three-way view for shared.txt in topic", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        cx.update(|_, app| view.read(app).main_slot() == MainSlot::History)
            && active_merge_view_target(&state).is_some_and(|(id, target)| {
                target.file_path() == Some(Path::new("shared.txt"))
                    && state.repos.iter().any(|repo| {
                        repo.id == id
                            && repo.spec.workdir == linked
                            && repo
                                .conflict_state
                                .conflict_file
                                .ready()
                                .is_some_and(Option::is_some)
                    })
            })
    });
    assert_eq!(git(&linked, &["show", ":1:shared.txt"]), b"base\n");
    assert_eq!(git(&linked, &["show", ":2:shared.txt"]), b"topic\n");
    assert_eq!(git(&linked, &["show", ":3:shared.txt"]), b"primary\n");
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
}

#[gpui::test]
fn worktree_sync_conflict_leaves_a_newly_opened_document_in_front(cx: &mut gpui::TestAppContext) {
    use gitcomet_core::worktree_sync::{WorktreeSyncBase, WorktreeSyncStrategy};
    let (temp, _primary, linked) = divergent_sync_fixture();
    let document = temp.path().join("notes.md");
    std::fs::write(&document, b"Design notes\n").unwrap();
    let (store, view, cx) = open_workspace(cx, &linked);
    wait_for_sync_control("worktree_sync_open", cx, &view);
    let state = store.snapshot();
    let repo = state
        .repos
        .iter()
        .find(|r| r.spec.workdir == linked)
        .unwrap();
    let preview = store
        .repository(repo.id, repo.lifetime())
        .unwrap()
        .preview_worktree_sync(WorktreeSyncBase::Primary)
        .unwrap();
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            root.start_worktree_sync(repo.id, Arc::new(preview), WorktreeSyncStrategy::Merge, cx);
            root.open_document_paths(vec![document], cx);
        });
    });
    pump_until(
        cx,
        "sync stopped in the background and the document stayed open",
        |cx| {
            sync_view_snapshot(cx, &view);
            let state = store.snapshot();
            state
                .repos
                .iter()
                .any(|r| r.id == repo.id && r.worktree_sync_conflict.is_some())
                && active_merge_view_target(&state).is_none()
                && cx.update(|_, app| view.read(app).documents_active)
        },
    );
}

pub(super) fn primary_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = canonicalize_or_original(dir.path().to_owned());
    let primary = root.join("primary");
    git(&root, &["init", "-q", "-b", "main", "primary"]);
    git(&primary, &["config", "user.name", "Test"]);
    git(&primary, &["config", "user.email", "test@example.com"]);
    git(&primary, &["commit", "--allow-empty", "-qm", "primary"]);
    (dir, root, primary)
}

pub(super) fn open_repository_window<'a>(
    cx: &'a mut gpui::TestAppContext,
    primary: &Path,
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    // Independent of any Orca installation on the machine running the tests.
    open_window_with_orca(cx, primary, primary.join("no-test-agent"))
}

fn open_window_with_orca<'a>(
    cx: &'a mut gpui::TestAppContext,
    primary: &Path,
    executable: PathBuf,
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, events) = AppStore::new_test_with_agent_dispatcher(
        Arc::new(gitcomet_git_gix::GixBackend),
        Arc::new(
            gitcomet_state::store::orca_dispatcher::OrcaCliDispatcher::with_executable(executable),
        ),
    );
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::SetGitRuntimeState(available_git_runtime_state()));
    store.dispatch(Msg::OpenRepo(primary.to_owned()));
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        crate::app::bind_text_input_keys_for_test(cx);
        GitCometView::new(store.clone(), events, None, window, cx)
    });
    pump_until(cx, "worktree tab for the primary checkout", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "repository_view_worktrees") && shows(cx, "sidebar_tab_worktrees")
    });
    (store, view, cx)
}

fn open_workspace<'a>(
    cx: &'a mut gpui::TestAppContext,
    path: &Path,
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, view, cx) = open_repository_window(cx, path);
    click_debug_selector(cx, "sidebar_tab_worktrees");
    (store, view, cx)
}

#[gpui::test]
fn worktree_workspace_filters_searches_and_opens_changes_in_the_linked_checkout(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    git(
        &primary,
        &["worktree", "add", "-qb", "feature/login", "../linked"],
    );
    let linked = root.join("linked");
    std::fs::write(linked.join("draft"), "draft").unwrap();
    let (_store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1300.0), px(900.0)));
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_changes_1", cx, &view);
    let bounds = cx.debug_bounds("worktree_workspace_list").unwrap();
    let detail = cx.debug_bounds("worktree_workspace_detail").unwrap();
    assert!(detail.origin.x >= bounds.origin.x + bounds.size.width);
    click(cx, "worktree_workspace_filter_changes");
    assert!(!shows(cx, "worktree_workspace_row_0"));
    assert!(shows(cx, "worktree_workspace_row_1"));
    click(cx, "worktree_workspace_filter_all");
    click(cx, "worktree_workspace_search");
    cx.simulate_input("LOGIN linked");
    pump_until(cx, "match branch and path together", |cx| {
        !shows(cx, "worktree_workspace_row_0") && shows(cx, "worktree_workspace_row_1")
    });
    cx.simulate_keystrokes("escape");
    pump_until(cx, "clear search", |cx| {
        shows(cx, "worktree_workspace_row_0")
    });
    click(cx, "worktree_workspace_changes_1");
    pump_until(cx, "working changes belong to linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let root = view.read(app);
            root.main_slot() == MainSlot::History
                && root.active_repo().is_some_and(|repo| {
                    repo.spec.workdir == linked
                        && repo.worktree_status_entries().is_some_and(|entries| {
                            entries.iter().any(|entry| entry.path == Path::new("draft"))
                        })
                })
        })
    });
    assert_eq!(std::fs::read(linked.join("draft")).unwrap(), b"draft");
}

#[gpui::test]
fn worktree_workspace_behind_opens_preview_then_compares_the_checked_out_heads(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (_store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_behind_1", cx, &view);
    click(cx, "worktree_workspace_filter_sync");
    assert!(!shows(cx, "worktree_workspace_row_0"));
    click(cx, "worktree_workspace_behind_1");
    wait_for_sync_control("worktree_sync_strategy_merge", cx, &view);
    cx.simulate_keystrokes("escape");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_workspace_detail_compare");
    pump_until(cx, "direct comparison of main to topic", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let root = view.read(app);
            root.main_slot() == MainSlot::History
                && root.active_repo().is_some_and(|repo| {
                    repo.spec.workdir == linked
                        && repo
                            .history_state
                            .range_selection
                            .as_ref()
                            .is_some_and(|range| {
                                range.from_label == "main"
                                    && range.to_label == "topic"
                                    && range.options
                                        == gitcomet_core::services::ComparisonOptions::direct()
                            })
                        && repo
                            .history_state
                            .range_files
                            .ready()
                            .is_some_and(|files| files.len() == 1)
                })
        })
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn worktree_workspace_conflict_badge_opens_correct_three_way_view(cx: &mut gpui::TestAppContext) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let output = std::process::Command::new("git")
        .current_dir(&linked)
        .args(["merge", "--no-edit", "main"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let before = git(&linked, &["ls-files", "-u"]);
    assert!(!before.is_empty());
    let (store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_conflicts_1", cx, &view);
    click(cx, "worktree_workspace_filter_conflicts");
    assert!(!shows(cx, "worktree_workspace_row_0"));
    click(cx, "worktree_workspace_conflicts_1");
    pump_until(cx, "open the existing conflict in topic", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        active_merge_view_target(&state).is_some_and(|(id, diff)| {
            diff.file_path() == Some(Path::new("shared.txt"))
                && state.repos.iter().any(|repo| {
                    repo.id == id
                        && repo.spec.workdir == linked
                        && repo
                            .conflict_state
                            .conflict_file
                            .ready()
                            .is_some_and(Option::is_some)
                })
        })
    });
    assert_eq!(git(&linked, &["ls-files", "-u"]), before);
}

#[gpui::test]
fn worktree_workspace_top_tabs_open_with_sidebar_collapsed_and_return_to_history(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    let linked = root.join("topic");
    git(&primary, &["worktree", "add", "-qb", "topic", "../topic"]);
    let (store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "sidebar_tab_files");
    pump_until(cx, "Files sidebar", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().sidebar_mode == SidebarMode::Files
    });
    cx.update(|_, app| view.update(app, |root, cx| root.set_sidebar_collapsed(true, cx)));
    finish_pane_transitions(cx, &view);
    assert!(cx.update(|_, app| extension_host::registry(app).is_none()));
    click(cx, "repository_view_worktrees");
    pump_until(cx, "linked checkout in the Worktrees main view", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| view.read(app).main_slot() == MainSlot::Worktrees)
            && shows(cx, "worktree_workspace_row_1")
    });
    assert!(shows(cx, "repository_view_worktrees_underline"));
    cx.simulate_resize(gpui::size(px(820.0), px(900.0)));
    test_support::redraw(cx);
    let list = cx.debug_bounds("worktree_workspace_list").unwrap();
    let detail = cx.debug_bounds("worktree_workspace_detail").unwrap();
    assert!(list.bottom() <= detail.top());
    assert!(list.size.height > px(100.0) && detail.size.height > px(100.0));
    click(cx, "worktree_workspace_row_1");
    pump_until(cx, "sync action on the selected linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let root = view.read(app);
            root.main_slot() == MainSlot::Worktrees
                && root
                    .active_repo()
                    .is_some_and(|repo| repo.spec.workdir == linked)
        }) && shows(cx, "worktree_sync_open")
    });

    let primary_id = store
        .snapshot()
        .repos
        .iter()
        .find(|repo| repo.spec.workdir == primary)
        .expect("primary checkout is still open in its own tab")
        .id;
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            root.request_close_repos(vec![primary_id], None, cx)
        })
    });
    pump_until(cx, "background primary tab closed", |cx| {
        sync_view_snapshot(cx, &view);
        matches!(store.snapshot().repos.as_slice(), [repo] if repo.spec.workdir == linked)
    });
    assert_eq!(
        cx.update(|_, app| view.read(app).main_slot()),
        MainSlot::Worktrees
    );
    assert!(shows(cx, "repository_view_worktrees_underline"));
    assert!(shows(cx, "worktree_sync_open"));

    click(cx, "repository_view_history");
    assert!(cx.update(|_, app| {
        let root = view.read(app);
        root.main_slot() == MainSlot::History && root.sidebar_collapsed
    }));
    assert_eq!(store.snapshot().sidebar_mode, SidebarMode::Files);
    assert!(shows(cx, "repository_view_history_underline"));
    assert!(!shows(cx, "worktree_workspace_list"));
}

#[gpui::test]
fn worktree_workspace_finish_previews_the_clicked_source_into_the_primary_branch(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    git(&primary, &["switch", "-qc", "release/next"]);
    git(
        &primary,
        &["worktree", "add", "-qb", "feature", "../feature"],
    );
    git(&primary, &["worktree", "add", "-qb", "other", "../other"]);
    let feature = root.join("feature");
    let other = root.join("other");
    commit_sync_file(&feature, b"feature work");
    let refs = git(&primary, &["show-ref", "--heads"]);

    let (store, view, cx) = open_repository_window(cx, &other);
    click(cx, "repository_view_worktrees");
    pump_until(cx, "feature checkout is available", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .sidebar_pane
                .read(app)
                .worktree_workspace_counts_for_test(&feature)
                .is_some()
        })
    });
    assert!(!shows(cx, "worktree_workspace_finish_0"));
    click(cx, "worktree_workspace_finish_1");
    pump_until(cx, "ready to confirm the selected worktree", |cx| {
        sync_view_snapshot(cx, &view);
        store
            .snapshot()
            .worktree_finish_runs
            .iter()
            .any(|run| run.can_confirm())
    });
    cx.update(|_, app| {
        let root = view.read(app);
        assert_eq!(root.active_repo().unwrap().spec.workdir, other);
        let finish = root.main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(draft.target_branch, "release/next");
        let sources = draft.selected_requests();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].path, feature);
        assert!(!sources[0].remove_after && !sources[0].squash);
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
    assert!(feature.is_dir());
    cx.simulate_keystrokes("escape");
    pump_until(cx, "returned to the worktrees page", |cx| {
        shows(cx, "worktree_workspace_page")
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn worktree_workspace_reopens_the_active_finish_queue_from_another_checkout(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, primary, linked) = divergent_sync_fixture();
    let (store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "repository_view_worktrees");
    pump_until(cx, "finish source is available", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .sidebar_pane
                .read(app)
                .worktree_workspace_counts_for_test(&linked)
                .is_some()
        })
    });
    click(cx, "worktree_workspace_finish_1");
    pump_until(cx, "matching preview", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_finish_confirm_go")
            && !shows(cx, "worktree_finish_confirm_hint")
            && store
                .snapshot()
                .worktree_finish_runs
                .iter()
                .any(|run| run.can_confirm())
    });
    click(cx, "worktree_finish_confirm_go");
    pump_until(cx, "paused finish queue", |cx| {
        sync_view_snapshot(cx, &view);
        store
            .snapshot()
            .worktree_finish_runs
            .iter()
            .any(|run| matches!(run.phase, gitcomet_state::model::RunPhase::Paused { .. }))
            && shows(cx, "worktree_finish_queue_close")
    });
    let run_id = store.snapshot().worktree_finish_runs[0].id;
    click(cx, "worktree_finish_queue_close");
    pump_until(cx, "queue shortcut in source window", |cx| {
        shows(cx, "worktree_workspace_finish_queue")
    });
    click(cx, "worktree_workspace_row_1");
    pump_until(cx, "queue shortcut for linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .active_repo()
                .is_some_and(|r| r.spec.workdir == linked)
        }) && shows(cx, "worktree_workspace_finish_queue")
    });
    assert!(!shows(cx, "worktree_workspace_finish_1"));
    click(cx, "worktree_workspace_finish_queue");
    cx.update(|_, app| {
        let root = view.read(app);
        let finish = root.main_pane.read(app).worktree_finish.read(app);
        let linked_id = root.active_repo_id().unwrap();
        assert_eq!(
            finish.route,
            Some((linked_id, WorktreePopoverKind::FinishQueue { run_id }))
        );
        assert!(finish.worktree_finish_setup.is_none());
    });
    assert_eq!(store.snapshot().worktree_finish_runs.len(), 1);
}

#[gpui::test]
fn worktree_workspace_single_checkout_opens_the_add_worktree_prompt(cx: &mut gpui::TestAppContext) {
    let (_dir, _root, primary) = primary_repo();
    let (_store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "repository_view_worktrees");
    pump_until(cx, "first linked worktree action", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_workspace_add")
    });
    assert!(!shows(cx, "worktree_workspace_finish_0"));
    assert!(!shows(cx, "worktree_workspace_finish_queue"));
    click(cx, "worktree_workspace_add");
    assert!(shows(cx, "worktree_add_create_branch"));
    assert!(shows(cx, "worktree_add_new_branch"));
}

#[gpui::test]
fn worktree_workspace_top_tabs_track_the_standalone_document_canvas(cx: &mut gpui::TestAppContext) {
    let (_dir, root, primary) = primary_repo();
    let note = root.join("standalone.md");
    std::fs::write(&note, "Notes outside the repository").unwrap();
    let (_store, view, cx) = open_repository_window(cx, &primary);

    click(cx, "repository_view_worktrees");
    assert!(shows(cx, "repository_view_worktrees_underline"));
    cx.update(|_, app| view.update(app, |root, cx| root.open_document_paths(vec![note], cx)));
    pump_until(cx, "standalone document canvas", |cx| {
        cx.update(|_, app| view.read(app).main_slot() == MainSlot::Document)
    });
    test_support::redraw(cx);
    assert!(!shows(cx, "repository_view_worktrees_underline"));
    assert!(!shows(cx, "repository_view_history_underline"));

    click(cx, "repository_view_worktrees");
    assert_eq!(
        cx.update(|_, app| view.read(app).main_slot()),
        MainSlot::Worktrees
    );
    assert!(shows(cx, "repository_view_worktrees_underline"));
    assert!(!shows(cx, "repository_view_history_underline"));
    click(cx, "repository_view_history");
    assert_eq!(
        cx.update(|_, app| view.read(app).main_slot()),
        MainSlot::History
    );
    assert!(!shows(cx, "repository_view_worktrees_underline"));
    assert!(shows(cx, "repository_view_history_underline"));
}

#[gpui::test]
fn worktree_workspace_row_opens_and_reuses_the_checkout_in_the_main_pane(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    let linked = root.join("linked");
    git(&primary, &["worktree", "add", "-qb", "topic", "../linked"]);
    git(
        &primary,
        &["worktree", "add", "-qb", "old-topic", "../stale"],
    );
    // The registration still lists `stale`, but that directory now contains
    // another repository. It should remain visible without accepting clicks.
    std::fs::rename(root.join("stale"), root.join("moved")).unwrap();
    git(&root, &["init", "-q", "-b", "unrelated", "stale"]);

    let (store, view, cx) = open_workspace(cx, &primary);
    let wait_for_checkout = |cx: &mut gpui::VisualTestContext, path: &Path, branch: &str| {
        pump_until(cx, branch, |cx| {
            sync_view_snapshot(cx, &view);
            cx.debug_bounds("worktree_workspace_row_1").is_some()
                && cx.update(|_, app| {
                    let main = view.read(app).main_pane.read(app);
                    main.active_repo().is_some_and(|repo| {
                        repo.spec.workdir == path
                            && repo.head_branch.ready().map(String::as_str) == Some(branch)
                            && main.history_view.read(app).active_repo_id() == Some(repo.id)
                    })
                })
        });
    };

    wait_for_checkout(cx, &primary, "main");
    pump_until(cx, "unavailable worktree label", |cx| {
        cx.debug_bounds("worktree_workspace_unavailable_2")
            .is_some()
    });
    click_debug_selector(cx, "worktree_workspace_row_2");
    cx.run_until_parked();
    test_support::drain_store_worker(&view, cx);
    assert_eq!(store.snapshot().repos.len(), 1);
    click_debug_selector(cx, "worktree_workspace_row_1");
    wait_for_checkout(cx, &linked, "topic");
    let tabs: Vec<_> = store.snapshot().repos.iter().map(|repo| repo.id).collect();
    assert_eq!(tabs.len(), 2);

    click_debug_selector(cx, "worktree_workspace_row_0");
    wait_for_checkout(cx, &primary, "main");
    click_debug_selector(cx, "worktree_workspace_row_1");
    wait_for_checkout(cx, &linked, "topic");
    let state = store.snapshot();
    assert_eq!(
        state.repos.iter().map(|repo| repo.id).collect::<Vec<_>>(),
        tabs
    );
    assert_eq!(state.active_repo, Some(tabs[1]));

    click_debug_selector(cx, "worktree_return_primary");
    wait_for_checkout(cx, &primary, "main");
    assert_eq!(store.snapshot().active_repo, Some(tabs[0]));
    assert!(cx.debug_bounds("worktree_return_primary").is_none());
}

#[gpui::test]
fn worktree_workspace_pending_switch_yields_to_a_new_document(cx: &mut gpui::TestAppContext) {
    let (_dir, root, primary) = primary_repo();
    let linked = root.join("linked");
    let document = root.join("notes.md");
    std::fs::write(&document, b"notes").unwrap();
    git(&primary, &["worktree", "add", "-qb", "topic", "../linked"]);
    let (store, view, cx) = open_workspace(cx, &primary);
    pump_until(cx, "linked worktree", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_workspace_row_1")
    });
    // Both requests run in one foreground turn, before the identity check
    // can publish its result. The document must keep the main slot.
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            root.open_registered_worktree(root.active_repo_id().unwrap(), linked, cx);
            assert!(root.worktree_switch_task.is_some());
            root.open_document_paths(vec![document], cx);
            assert!(root.worktree_switch_task.is_none());
        });
    });
    pump_until(cx, "requested document", |cx| {
        cx.update(|_, app| view.read(app).documents_active)
    });
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(store.snapshot().repos[0].spec.workdir, primary);
}

#[gpui::test]
fn worktree_workspace_refresh_picks_up_external_members_commits_and_edits(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    let linked = root.join("linked");
    let (store, view, cx) = open_workspace(cx, &primary);
    let wait_counts = |cx: &mut gpui::VisualTestContext, path: &Path, counts| {
        pump_until(cx, "worktree counts", |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| {
                view.read(app)
                    .sidebar_pane
                    .read(app)
                    .worktree_workspace_counts_for_test(path)
                    == Some(counts)
            })
        });
    };
    wait_counts(cx, &primary, (0, 0, 0));
    git(&primary, &["worktree", "add", "-qb", "topic", "../linked"]);
    git(&linked, &["commit", "--allow-empty", "-qm", "topic"]);
    click(cx, "worktree_workspace_refresh");
    wait_counts(cx, &linked, (0, 0, 1));
    assert!(shows(cx, "worktree_workspace_add"));
    assert!(!shows(cx, "worktree_workspace_onboarding"));

    // The list and every HEAD stay the same when only untracked files change.
    std::fs::write(linked.join("untracked"), b"changed").unwrap();
    click(cx, "worktree_workspace_refresh");
    wait_counts(cx, &linked, (1, 0, 1));
    std::fs::remove_file(linked.join("untracked")).unwrap();
    git(
        &linked,
        &["commit", "--allow-empty", "-qm", "second topic commit"],
    );
    click(cx, "worktree_workspace_refresh");
    wait_counts(cx, &linked, (0, 0, 2));
    // Replace the listed directory after it was measured but before its row is clicked.
    let saved_checkout = root.join("saved");
    std::fs::rename(&linked, &saved_checkout).unwrap();
    git(&root, &["init", "-q", "-b", "unrelated", "linked"]);
    click(cx, "worktree_workspace_row_1");
    pump_until(cx, "replaced checkout is rejected", |cx| {
        cx.update(|_, app| {
            let root = view.read(app);
            root.toast_host
                .read(app)
                .toasts_for_tests(app)
                .iter()
                .any(|(_, message)| {
                    message.contains("no longer a worktree") || message.contains("已不屬於")
                })
        })
    });
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(store.snapshot().repos[0].spec.workdir, primary);
    std::fs::rename(&linked, root.join("unrelated")).unwrap();
    std::fs::rename(saved_checkout, &linked).unwrap();
    git(&primary, &["worktree", "remove", "../linked"]);
    click(cx, "worktree_workspace_refresh");
    pump_until(cx, "removed checkout", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_workspace_row_0") && !shows(cx, "worktree_workspace_row_1")
    });
}

#[cfg(unix)]
#[gpui::test]
fn worktree_overview_queries_local_sessions_and_expires_negative_results(
    cx: &mut gpui::TestAppContext,
) {
    use gitcomet_core::test_support::script::write_executable;
    let (_dir, root, primary) = primary_repo();
    git(
        &primary,
        &["worktree", "add", "-qb", "topic", "../linked space"],
    );
    let cli = root.join("test-orca");
    write_executable(
        &cli,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$0.calls"
[ "$#" = 7 ] && [ "$1 $2 $3 $5 $6 $7" = 'agent list --worktree --json --environment local' ] || exit 12
if [ -e "$0.partial" ]; then
    echo '{"ok":true,"result":{"agents":[],"partial":true}}'
elif [ "$4" = "path:$(dirname "$0")/linked space" ]; then
    echo '{"ok":true,"result":{"agents":[{"sessionId":"a","agent":"claude","state":"waiting"},{"sessionId":"b","agent":"codex","state":"blocked"}]}}'
else
    echo '{"ok":true,"result":{"agents":[{"sessionId":"old","agent":"codex","state":"done"}]}}'
fi
"#,
    );
    let (_store, view, cx) = open_window_with_orca(cx, &primary, cli.clone());
    cx.simulate_resize(gpui::size(px(1300.), px(900.)));
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_overview_open", cx, &view);
    assert!(!cli.with_extension("calls").exists());
    click(cx, "worktree_overview_open");
    wait_for_sync_control("worktree_activity_active_1", cx, &view);
    assert!(shows(cx, "worktree_activity_none_0"));
    click(cx, "worktree_overview_active");
    assert!(shows(cx, "worktree_activity_active_0"));
    assert!(!shows(cx, "worktree_overview_row_1"));
    click(cx, "worktree_overview_agent");
    assert!(!shows(cx, "worktree_overview_row_0"));
    click(cx, "worktree_overview_all");
    let calls = || {
        std::fs::read_to_string(cli.with_extension("calls"))
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(calls(), 2);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(61));
    wait_for_sync_control("worktree_activity_expired_0", cx, &view);
    assert!(!shows(cx, "worktree_activity_none_0"));
    click(cx, "worktree_overview_unknown");
    assert!(shows(cx, "worktree_activity_expired_1"));
    std::fs::write(cli.with_extension("partial"), b"1").unwrap();
    click(cx, "worktree_activity_refresh");
    wait_for_sync_control("worktree_activity_unknown_1", cx, &view);
    assert!(shows(cx, "worktree_activity_unknown_0"));
    assert_eq!(calls(), 4);
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
}

#[gpui::test]
fn worktree_overview_retries_one_repository_without_losing_search_or_other_results(
    cx: &mut gpui::TestAppContext,
) {
    let (_first, root, primary) = primary_repo();
    let (_second, other_root, other) = primary_repo();
    git(&other, &["branch", "-m", "unique-branch-417"]);
    std::fs::write(primary.join("pending"), b"keep").unwrap();
    std::fs::write(other.join("draft"), b"edit").unwrap();
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1350.), px(900.)));
    store.dispatch(Msg::OpenRepo(other.clone()));
    pump_until(cx, "two repositories", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        cx.update(|_, app| {
            view.read(app).active_repo().is_some_and(|r| {
                r.spec.workdir == other && r.open.ready().is_some() && r.worktrees.ready().is_some()
            })
        }) && state.repos.len() == 2
            && state
                .repos
                .iter()
                .all(|r| r.open.ready().is_some() && r.common_dir.is_some())
            && state
                .repos
                .iter()
                .any(|r| Some(r.id) == state.active_repo && r.spec.workdir == other)
    });
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_overview_open", cx, &view);
    // Simulate an unavailable inactive checkout. Only this fixture moves.
    std::fs::rename(primary.join(".git"), root.join("saved-git")).unwrap();
    click(cx, "worktree_overview_open");
    wait_for_sync_control("worktree_overview_row_0", cx, &view);
    wait_for_sync_control("overview_retry_0", cx, &view);
    assert!(shows(cx, "overview_loaded_1"));
    assert!(!shows(cx, "worktree_overview_row_1"));
    click(cx, "worktree_overview_changes");
    click(cx, "worktree_workspace_search");
    cx.simulate_input("unique-branch-417");
    std::fs::rename(root.join("saved-git"), primary.join(".git")).unwrap();
    std::fs::rename(other.join("draft"), other_root.join("saved-draft")).unwrap();
    click(cx, "overview_retry_0");
    wait_for_sync_control("overview_loaded_0", cx, &view);
    assert!(
        shows(cx, "worktree_overview_row_0"),
        "the other snapshot was refreshed too"
    );
    assert!(
        !shows(cx, "worktree_overview_row_1"),
        "search was lost on retry"
    );
    assert!(shows(cx, "overview_updated_0"));
    click(cx, "worktree_overview_refresh");
    click(cx, "worktree_overview_refresh");
    wait_for_sync_control("overview_loaded_0", cx, &view);
    wait_for_sync_control("overview_loaded_1", cx, &view);
    assert!(
        !shows(cx, "worktree_overview_row_0"),
        "changes filter or search was lost"
    );
    click(cx, "worktree_workspace_search");
    cx.simulate_keystrokes("escape");
    pump_until(cx, "clear only the query", |cx| {
        shows(cx, "worktree_overview_row_0")
    });
    assert!(!shows(cx, "worktree_overview_row_1"));
    click(cx, "worktree_overview_all");
    assert!(shows(cx, "worktree_overview_row_1"));
    assert_eq!(std::fs::read(primary.join("pending")).unwrap(), b"keep");
}

#[gpui::test]
fn worktree_workspace_overview_deduplicates_and_opens_other_repository(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, root, primary) = primary_repo();
    git(&primary, &["worktree", "add", "-qb", "topic", "../linked"]);
    let linked = root.join("linked");
    std::fs::write(linked.join("draft"), "keep").unwrap();
    let (_other_dir, _root, other) = primary_repo();
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1300.), px(900.)));
    // Switching away from an opening tab cancels its load. The overview
    // needs the common directory of each checkout to group them together.
    pump_until(cx, "primary checkout opened before deactivation", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos.iter().any(|r| {
            r.spec.workdir == primary && r.common_dir.is_some() && r.open.ready().is_some()
        })
    });
    store.dispatch(Msg::OpenRepo(linked.clone()));
    pump_until(cx, "linked checkout opened before deactivation", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        state
            .repos
            .iter()
            .any(|r| r.spec.workdir == linked && r.common_dir.is_some() && r.open.ready().is_some())
    });
    store.dispatch(Msg::OpenRepo(other.clone()));
    pump_until(cx, "three open checkouts", |cx| {
        sync_view_snapshot(cx, &view);
        let snapshot = store.snapshot();
        snapshot.repos.len() == 3
            && snapshot
                .repos
                .iter()
                .all(|r| r.common_dir.is_some() && r.open.ready().is_some())
            && snapshot
                .repos
                .iter()
                .any(|r| Some(r.id) == snapshot.active_repo && r.spec.workdir == other)
            && cx.update(|_, app| {
                view.read(app).active_repo().is_some_and(|repo| {
                    repo.spec.workdir == other
                        && repo.log.ready().is_some()
                        && repo.status.ready().is_some()
                })
            })
    });
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_add", cx, &view);
    assert!(shows(cx, "worktree_overview_open"));
    click(cx, "worktree_overview_open");
    wait_for_sync_control("worktree_overview_row_2", cx, &view);
    assert!(!shows(cx, "worktree_overview_row_3"));
    click(cx, "worktree_overview_changes");
    assert!(shows(cx, "worktree_overview_row_0"));
    assert!(!shows(cx, "worktree_overview_row_1"));
    click(cx, "worktree_workspace_search");
    cx.simulate_input("linked");
    click(cx, "worktree_overview_row_0");
    pump_until(cx, "activate linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        let snapshot = store.snapshot();
        snapshot
            .repos
            .iter()
            .any(|r| Some(r.id) == snapshot.active_repo && r.spec.workdir == linked)
    });
    assert_eq!(store.snapshot().repos.len(), 3);
    assert_eq!(std::fs::read(linked.join("draft")).unwrap(), b"keep");
    sync_view_snapshot(cx, &view);
    if !shows(cx, "worktree_overview_open") {
        click(cx, "repository_view_worktrees");
    }
    wait_for_sync_control("worktree_overview_open", cx, &view);
    click(cx, "worktree_overview_open");
    wait_for_sync_control("overview_loaded_0", cx, &view);
    wait_for_sync_control("overview_loaded_1", cx, &view);
    assert!(shows(cx, "worktree_overview_row_0"));
    assert!(
        !shows(cx, "worktree_overview_row_1"),
        "return preserves the filter"
    );
    click(cx, "worktree_overview_all");
    assert!(
        !shows(cx, "worktree_overview_row_1"),
        "return preserves the query"
    );
    click(cx, "worktree_workspace_search");
    cx.simulate_keystrokes("escape");
    wait_for_sync_control("worktree_overview_row_2", cx, &view);
    assert_eq!(std::fs::read(linked.join("draft")).unwrap(), b"keep");
}

#[gpui::test]
fn sequencer_ai_preview_can_be_cancelled_without_changing_git(cx: &mut gpui::TestAppContext) {
    let (_temp, _primary, linked) = divergent_sync_fixture();
    let output = gitcomet_core::test_support::git_fixture::git_command()
        .current_dir(&linked)
        .args(["cherry-pick", "main"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let before = git(&linked, &["ls-files", "-u"]);
    assert!(!before.is_empty());
    let head = git(&linked, &["rev-parse", "HEAD"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    wait_for_sync_control("sequencer_ai", cx, &view);
    assert!(shows(cx, "continue_cherry_pick"));
    click(cx, "sequencer_ai");
    pump_until(cx, "show current conflict confirmation", |cx| {
        cx.has_pending_prompt()
    });
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(git(&linked, &["ls-files", "-u"]), before);
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), head);
    // A cancelled request must release its busy state.
    click(cx, "sequencer_ai");
    pump_until(cx, "show confirmation again", |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
}

#[gpui::test]
fn worktree_overview_temp_cleanup_cancels_then_removes_only_the_confirmed_checkout(
    cx: &mut gpui::TestAppContext,
) {
    use gitcomet_state::model::{FinishMode, FinishSourceRequest, RunPhase};
    use gitcomet_state::msg::WorktreeFinishMsg;
    use gitcomet_state::store::orca_dispatcher::OrcaCliDispatcher;
    let (_dir, root, primary) = primary_repo();
    git(&primary, &["branch", "release"]);
    git(&primary, &["worktree", "add", "-qb", "source", "../source"]);
    let source = root.join("source");
    commit_sync_file(&source, b"source\n");
    // Inject a missing executable; no real Orca session is contacted.
    let (store, events) = AppStore::new_test_with_agent_dispatcher(
        Arc::new(gitcomet_git_gix::GixBackend),
        Arc::new(OrcaCliDispatcher::with_executable(root.join("no-agent"))),
    );
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::SetGitRuntimeState(available_git_runtime_state()));
    store.dispatch(Msg::OpenRepo(primary.clone()));
    wait_until("Git available", || {
        store
            .snapshot()
            .repos
            .first()
            .is_some_and(|r| r.open.ready().is_some() && r.common_dir.is_some())
    });
    let repo_id = store.snapshot().repos[0].id;
    store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Preview {
        repo_id,
        target_branch: "release".into(),
        mode: FinishMode::MergeInto,
        sources: vec![FinishSourceRequest::new(source.clone(), "source".into())],
        running_terminal_paths: Vec::new(),
    }));
    wait_until("temporary target preview", || {
        store
            .snapshot()
            .worktree_finish_runs
            .first()
            .is_some_and(|r| r.can_confirm())
    });
    let run = store.snapshot().worktree_finish_runs[0].clone();
    let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
        unreachable!()
    };
    let path = run.target.host.path().unwrap().to_owned();
    store.set_running_terminal_paths(vec![path.clone()]);
    store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Confirm {
        run_id: run.id,
        fingerprint,
        running_terminal_paths: vec![],
    }));
    wait_until("temporary target retained for a terminal", || {
        !store.snapshot().worktree_finish_runs[0].is_active()
    });
    assert!(path.is_dir());
    store.set_running_terminal_paths(vec![]);
    let before = git(&primary, &["rev-parse", "release"]);
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store.clone(), events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1300.), px(900.)));
    wait_for_sync_control("repository_view_worktrees", cx, &view);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_overview_open", cx, &view);
    click(cx, "worktree_overview_open");
    wait_for_sync_control("worktree_overview_temporary", cx, &view);
    click(cx, "worktree_overview_temporary");
    wait_for_sync_control("worktree_temp_cleanup_0", cx, &view);
    assert!(!shows(cx, "worktree_overview_row_1"));
    click(cx, "worktree_temp_cleanup_0");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    test_support::redraw(cx);
    assert!(path.is_dir());
    #[cfg(unix)]
    {
        use crate::localization::Language;
        use gitcomet_core::test_support::script::write_executable;

        // The checkout must survive both a known user and a failed lookup.
        let cli = root.join("no-agent");
        cx.update(|_, app| app.set_global(Language::TraditionalChinese));
        for (response, expected) in [
            (
                r#"{"ok":true,"result":{"agents":[{"sessionId":"test","state":"working"}]}}"#,
                "Orca 工作階段仍在使用",
            ),
            (
                r#"{"ok":false,"error":{"code":"selector_not_found","message":"private details"}}"#,
                "無法確認 Orca",
            ),
        ] {
            write_executable(&cli, &format!("#!/bin/sh\necho '{response}'\n"));
            wait_for_sync_control("worktree_temp_cleanup_0", cx, &view);
            click(cx, "worktree_temp_cleanup_0");
            cx.simulate_prompt_answer("移除工作樹");
            pump_until(cx, "retention reason", |cx| cx.has_pending_prompt());
            let (title, detail) = cx.pending_prompt().unwrap();
            assert_eq!(title, "已保留暫存工作樹");
            assert!(detail.starts_with(expected), "{detail}");
            assert!(detail.contains("重新整理工作樹清單並重試"));
            assert!(!detail.contains("private details"));
            assert!(path.is_dir());
            cx.simulate_prompt_answer("確定");
            cx.run_until_parked();
        }
        std::fs::remove_file(cli).unwrap();
        cx.update(|_, app| app.set_global(Language::English));
        wait_for_sync_control("worktree_temp_cleanup_0", cx, &view);
    }
    click(cx, "worktree_temp_cleanup_0");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Remove worktree");
    pump_until(
        cx,
        "confirmed checkout removed and overview refreshed",
        |cx| {
            sync_view_snapshot(cx, &view);
            !path.exists() && !shows(cx, "worktree_temp_cleanup_0")
        },
    );
    assert!(source.join("shared.txt").is_file());
    assert_eq!(git(&primary, &["rev-parse", "release"]), before);
}
