use super::*;
use gitcomet_core::domain::RepoStatus;

fn changes(count: usize) -> RepoStatus {
    RepoStatus {
        unstaged: Arc::new(
            (0..count)
                .map(|index| FileStatus {
                    path: format!("src/feature-{}/nested/file-{index:05}.rs", index / 100).into(),
                    kind: FileStatusKind::Modified,
                    conflict: None,
                })
                .collect(),
        ),
        ..RepoStatus::default()
    }
}

#[gpui::test]
fn status_sections_only_claim_empty_after_a_successful_read(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    cx.update(|window, _| window.activate());
    cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    let mut state = view_state_with_active_ready_repo(RepoId(1));
    let render = |cx: &mut gpui::VisualTestContext, state: &AppState| {
        store.replace_snapshot_for_test(Arc::new(state.clone()));
        // A forced extra draw of a cached subtree skips its debug selectors.
        // Inspect the frame painted by the snapshot notification itself.
        cx.update(|_, app| {
            view.update(app, |root, cx| test_support::sync_store_snapshot(root, cx));
        });
    };
    state.repos[0].open = Loadable::Loading;
    state.repos[0].set_backend_parked_for_test(true);
    render(cx, &state);
    let details = cx.update(|_, app| view.read(app).details_pane.clone());
    cx.update(|window, app| {
        view.update(app, |root, cx| root.set_details_hide_when_clean(false, cx));
        details.update(app, |pane, cx| {
            pane.set_change_tracking_view(ChangeTrackingView::Combined, cx);
            pane.set_commit_message_from_history("Keep this draft".into(), window, cx);
        });
        let _ = window.draw(app);
    });
    let _guard = enable_stable_cached_views_for_test();
    assert!(cx.debug_bounds("status_unstaged_loading").is_some());
    assert!(cx.debug_bounds("status_staged_loading").is_some());
    assert!(cx.debug_bounds("status_unstaged_empty").is_none());

    let repo = &mut state.repos[0];
    repo.open = Loadable::Ready(());
    repo.open_rev += 1;
    repo.set_backend_parked_for_test(false);
    let initial = changes(2);
    // A successful aggregate load publishes and versions both lanes too.
    repo.worktree_status = Loadable::Ready(initial.unstaged.clone());
    repo.worktree_status_rev += 1;
    repo.staged_status = Loadable::Ready(initial.staged.clone());
    repo.staged_status_rev += 1;
    repo.status = Loadable::Ready(initial.into());
    repo.status_rev += 1;
    render(cx, &state);
    assert!(cx.debug_bounds("stage_all_button").is_some());
    assert!(cx.debug_bounds("status_staged_empty").is_some());

    let repo = &mut state.repos[0];
    repo.worktree_status = Loadable::Error("worktree unavailable".into());
    repo.worktree_status_rev += 1;
    repo.staged_status = Loadable::Ready(changes(1).unstaged);
    repo.staged_status_rev += 1;
    render(cx, &state);
    assert!(cx.debug_bounds("stage_all_button").is_none());
    assert!(cx.debug_bounds("status_unstaged_error").is_some());
    assert!(cx.debug_bounds("unstage_all_button").is_some());
    cx.update(|_, app| {
        details.update(app, |pane, cx| {
            pane.set_change_tracking_view(ChangeTrackingView::SplitUntracked, cx);
        });
    });
    assert!(cx.debug_bounds("status_untracked_error").is_some());
    assert!(cx.debug_bounds("status_split_unstaged_error").is_some());

    let repo = &mut state.repos[0];
    repo.worktree_status = Loadable::Ready(Arc::new(Vec::new()));
    repo.worktree_status_rev += 1;
    repo.staged_status = Loadable::Error("index unavailable".into());
    repo.staged_status_rev += 1;
    render(cx, &state);
    assert!(cx.debug_bounds("status_untracked_empty").is_some());
    assert!(cx.debug_bounds("status_split_unstaged_empty").is_some());
    assert!(cx.debug_bounds("status_staged_error").is_some());
    assert!(cx.debug_bounds("unstage_all_button").is_none());

    let repo = &mut state.repos[0];
    repo.staged_status = Loadable::Ready(Arc::new(Vec::new()));
    repo.staged_status_rev += 1;
    render(cx, &state);
    assert!(cx.debug_bounds("status_staged_empty").is_some());
    cx.update(|window, app| {
        let input = details.read(app).commit_message_input.read(app);
        assert_eq!(input.text(), "Keep this draft");
        assert!(input.focus_handle().is_focused(window));
    });
}

/// Alternate between a broad filter and a narrower one. Include text input,
/// rebuilding the list and the test draw. Check results outside the timer.
#[gpui::test]
#[ignore = "filtering the status list, input through test draw"]
fn timing_status_filter(cx: &mut gpui::TestAppContext) {
    use crate::view::rows::FileListId;
    use gitcomet_core::domain::{DiffArea, DiffTarget};
    cx.update(crate::app::bind_text_input_keys_for_test);
    let list = FileListId::Status(StatusSection::CombinedUnstaged);
    for count in [1_000, 50_000] {
        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            window.activate();
            GitCometView::new(store.clone(), events, None, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1280.), px(900.)));
        let mut state = view_state_with_active_ready_repo(RepoId(1));
        let repo = &mut state.repos[0];
        let files = changes(count);
        repo.diff_state.diff_target = Some(DiffTarget::working_tree(
            files.unstaged.last().unwrap().path.clone(),
            DiffArea::Unstaged,
        ));
        repo.worktree_status = Loadable::Ready(files.unstaged.clone());
        repo.worktree_status_rev = 1;
        repo.staged_status = Loadable::Ready(files.staged.clone());
        repo.staged_status_rev = 1;
        repo.status = Loadable::Ready(files.into());
        repo.status_rev = 1;
        store.replace_snapshot_for_test(Arc::new(state));
        sync_view_snapshot(cx, &view);
        let _guard = enable_stable_cached_views_for_test();
        let details = cx.update(|window, app| {
            let details = view.read(app).details_pane.clone();
            details.update(app, |pane, cx| {
                pane.set_file_list_layout(FileListLayout::Flat, cx);
                pane.set_change_tracking_view(ChangeTrackingView::Combined, cx);
                window.focus(pane.review_file_focus(list), cx);
                assert!(pane.open_review_search(window, cx));
                pane.review_search_input
                    .update(cx, |input, cx| input.set_text("file-", cx));
            });
            details
        });
        crate::test_support::refresh_and_draw(cx);
        for sample in 0..16 {
            let narrow = sample % 2 == 0;
            let start = Instant::now();
            cx.simulate_keystrokes(if narrow { "0" } else { "backspace" });
            let elapsed = start.elapsed().as_micros();
            cx.update(|window, app| {
                let pane = details.read(app);
                let input = pane.review_search_input.read(app);
                assert!(input.focus_handle().is_focused(window));
                assert_eq!(input.text(), if narrow { "file-0" } else { "file-" });
                let repo = pane.active_repo().unwrap();
                let entries = pane
                    .status_section_entries(repo, StatusSection::CombinedUnstaged)
                    .unwrap();
                let expected = if narrow { count.min(10_000) } else { count };
                assert_eq!(entries.len(), expected);
                assert!(entries.iter().all(|entry| {
                    entry
                        .path
                        .file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with(input.text())
                }));
            });
            eprintln!("filter count={count} sample={sample} frame_us={elapsed}");
        }
    }
}

/// Exercise a warm status list, including the commit controls and scope
/// summary. The actual commit is never invoked.
#[gpui::test]
#[ignore = "typing with large unstaged lists, input through test draw"]
fn timing_status_draft(cx: &mut gpui::TestAppContext) {
    cx.update(crate::app::bind_text_input_keys_for_test);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    cx.update(|window, _| window.activate());
    cx.simulate_resize(gpui::size(px(1280.), px(900.)));
    for count in [100, 5_000, 50_000] {
        let mut state = view_state_with_active_ready_repo(RepoId(1));
        let repo = &mut state.repos[0];
        repo.status = Loadable::Ready(changes(count).into());
        repo.status_rev = count as u64;
        repo.head_branch = Loadable::Ready("main".into());
        store.replace_snapshot_for_test(Arc::new(state));
        sync_view_snapshot(cx, &view);
        let details = cx.update(|_, app| view.read(app).details_pane.clone());
        let _guard = enable_stable_cached_views_for_test();
        cx.update(|window, app| {
            details.update(app, |pane, cx| {
                pane.set_change_tracking_view(ChangeTrackingView::Combined, cx);
                pane.set_commit_message_from_history("Draft ".into(), window, cx);
            });
            let _ = window.draw(app);
            assert!(
                details
                    .read(app)
                    .commit_message_input
                    .read(app)
                    .focus_handle()
                    .is_focused(window)
            );
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("stage_all_button").is_some());
        assert!(cx.debug_bounds("commit_scope_summary").is_some());
        for sample in 0..24 {
            let start = Instant::now();
            cx.simulate_keystrokes("a");
            let elapsed = start.elapsed().as_micros();
            cx.update(|_, app| {
                let pane = details.read(app);
                assert_eq!(
                    pane.commit_message_input.read(app).text(),
                    format!("Draft {}", "a".repeat(sample + 1))
                );
                assert_eq!(
                    pane.active_repo()
                        .unwrap()
                        .worktree_status_entries()
                        .unwrap()
                        .len(),
                    count
                );
            });
            eprintln!("draft count={count} sample={sample} frame_us={elapsed}");
        }
    }
}
