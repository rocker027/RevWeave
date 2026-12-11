use super::extension_view_panels::{click, shows};
use super::*;
use crate::test_support::git;

fn commit_sync_file(workdir: &Path, text: &[u8]) {
    std::fs::write(workdir.join("shared.txt"), text).unwrap();
    git(workdir, &["add", "shared.txt"]);
    git(workdir, &["commit", "-qm", "Edit shared file"]);
}

fn divergent_sync_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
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

    let (_store, view, cx) = open_workspace(cx, &linked);
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_direction", cx, &view);
    click(cx, "worktree_sync_source_upstream");
    wait_for_sync_control("worktree_sync_noop", cx, &view);
    click(cx, "worktree_sync_source_primary");
    wait_for_sync_control("worktree_sync_strategy_ff", cx, &view);
    click(cx, "worktree_sync_confirm");
    pump_until(cx, "Fast-forward applied to topic", |cx| {
        sync_view_snapshot(cx, &view);
        std::fs::read(linked.join("shared.txt")).ok().as_deref() == Some(b"incoming\n")
    });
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

    let (store, view, cx) = open_workspace(cx, &linked);
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_strategy_merge", cx, &view);
    click(cx, "worktree_sync_strategy_merge");
    click(cx, "worktree_sync_confirm");
    pump_until(cx, "three-way view for shared.txt in topic", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        active_merge_view_target(&state).is_some_and(|(id, target)| {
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

fn primary_repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = canonicalize_or_original(dir.path().to_owned());
    let primary = root.join("primary");
    git(&root, &["init", "-q", "-b", "main", "primary"]);
    git(&primary, &["config", "user.name", "Test"]);
    git(&primary, &["config", "user.email", "test@example.com"]);
    git(&primary, &["commit", "--allow-empty", "-qm", "primary"]);
    (dir, root, primary)
}

fn open_workspace<'a>(
    cx: &'a mut gpui::TestAppContext,
    primary: &Path,
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::SetGitRuntimeState(available_git_runtime_state()));
    store.dispatch(Msg::OpenRepo(primary.to_owned()));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    pump_until(cx, "worktree tab for the primary checkout", |cx| {
        sync_view_snapshot(cx, &view);
        cx.debug_bounds("sidebar_tab_worktrees").is_some()
    });
    click_debug_selector(cx, "sidebar_tab_worktrees");
    (store, view, cx)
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
