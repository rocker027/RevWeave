use super::*;

fn batch_fixture() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    let (dir, root, primary) = primary_repo();
    commit_sync_file(&primary, b"original\n");
    let mut sources = Vec::new();
    for (branch, text) in [
        ("feature-z", "same\n"),
        ("feature-a", "second\n"),
        ("feature-c", "same\n"),
    ] {
        git(
            &primary,
            &["worktree", "add", "-qb", branch, &format!("../{branch}")],
        );
        let source = root.join(branch);
        commit_sync_file(&source, text.as_bytes());
        sources.push(source);
    }
    (dir, primary, sources)
}

fn open_batch<'a>(
    cx: &'a mut gpui::TestAppContext,
    primary: &Path,
    sources: &[PathBuf],
) -> (
    AppStore,
    gpui::Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, view, cx) = open_repository_window(cx, primary);
    cx.simulate_resize(gpui::size(px(1520.), px(1040.)));
    let repo_id = store.snapshot().active_repo.unwrap();
    store.dispatch(Msg::LoadWorktrees { repo_id });
    store.dispatch(Msg::RefreshBranches { repo_id });
    pump_until(cx, "sources and branches loaded", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let repo = view.read(app).active_repo().unwrap();
            repo.worktrees
                .ready()
                .is_some_and(|w| w.len() == sources.len() + 1)
                && repo.branches.ready().is_some()
        })
    });
    cx.update(|window, app| {
        view.update(app, |root, cx| {
            root.open_popover_centered(
                PopoverKind::worktree(
                    repo_id,
                    WorktreePopoverKind::FinishSetup {
                        preselected: sources.to_vec(),
                        target: Some("main".into()),
                        mode: None,
                    },
                ),
                window,
                cx,
            );
        });
    });
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    (store, view, cx)
}

#[gpui::test]
fn worktree_finish_shared_paths_select_tips_inspect_return_and_reject_moved_sources(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, primary, sources) = batch_fixture();
    let refs = git(&primary, &["show-ref"]);
    let (store, view, cx) = open_batch(cx, &primary, &sources);
    let inspect = |cx: &mut gpui::VisualTestContext| {
        click(cx, "finish_shared_toggle");
        click(cx, "finish_shared_path_0");
        assert!(shows(cx, "finish_shared_source_2"));
        assert!(shows(cx, "finish_compare_0_1"));
        assert!(!shows(cx, "finish_compare_1_2"));
    };
    inspect(cx);
    click(cx, "finish_shared_side_1_2");
    assert!(shows(cx, "finish_compare_0_2"));
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_same", cx, &view);
    click(cx, "finish_shared_back");
    click(cx, "finish_shared_side_1_1");
    click(cx, "finish_shared_side_0_1");
    assert!(shows(cx, "finish_compare_1_0"));
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_diff", cx, &view);
    assert!(
        store.snapshot().repos[0]
            .history_state
            .range_selection
            .is_none()
    );
    click(cx, "finish_shared_full");
    wait_for_sync_control("finish_comparison_return", cx, &view);
    pump_until(cx, "full pinned comparison", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos[0]
            .history_state
            .range_selection
            .as_ref()
            .is_some_and(|r| {
                r.from_label == "feature-a" && r.to_label == "feature-z" && r.base.is_some()
            })
    });
    click(cx, "finish_comparison_return");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = finish.worktree_finish_setup.as_ref().unwrap();
        assert_eq!(
            draft
                .selected_requests()
                .into_iter()
                .map(|s| s.path)
                .collect::<Vec<_>>(),
            sources
        );
    });
    assert_eq!(refs, git(&primary, &["show-ref"]));
    inspect(cx);
    git(&sources[0], &["commit", "--allow-empty", "-qm", "move tip"]);
    click(cx, "finish_compare_0_1");
    wait_for_sync_control("finish_shared_stale", cx, &view);
    assert!(!shows(cx, "finish_shared_full"));
    click(cx, "finish_shared_reload");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    inspect(cx);
    click(cx, "finish_shared_file");
    wait_for_sync_control("finish_shared_diff", cx, &view);
    cx.update(|window, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        assert!(
            finish.focus.contains_focused(window, app),
            "preview lost focus"
        );
    });
    cx.simulate_keystrokes("escape");
    wait_for_sync_control("finish_shared_toggle", cx, &view);
    assert!(!shows(cx, "finish_shared_diff"));
    assert!(git(&primary, &["status", "--porcelain"]).is_empty());
}
