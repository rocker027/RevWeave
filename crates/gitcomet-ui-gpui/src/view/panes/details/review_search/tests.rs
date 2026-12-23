use super::*;
use crate::view::test_support::{self, TestBackend};
use gitcomet_core::domain::{RepoSpec, RepositoryMode};
use std::time::Instant;

#[gpui::test]
fn review_search_location_follows_rows_lanes_and_folded_files(cx: &mut gpui::TestAppContext) {
    use crate::view::rows::{CommitFileSort, RowIx};
    use components::QuickSearchStatus::{NoMatches, Position};
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let details = cx.update(|_, app| view.read(app).details_pane.clone());
    let repo_id = RepoId(9);
    let section = StatusSection::CombinedUnstaged;
    let list = FileListId::Status(section);
    let mut repo = RepoState::new_opening(
        repo_id,
        RepoSpec {
            workdir: "/tmp/search-order".into(),
        },
    );
    repo.open = Loadable::Ready(());
    let entries = |names: [&str; 3]| {
        Loadable::Ready(Arc::new(
            names
                .map(|path| FileStatus {
                    path: path.into(),
                    kind: FileStatusKind::Modified,
                    conflict: None,
                })
                .to_vec(),
        ))
    };
    repo.worktree_status = entries(["src/a.rs", "src/b.rs", "src/c.rs"]);
    repo.worktree_status_rev = 1;
    let target = DiffTarget::working_tree("src/c.rs".into(), DiffArea::Unstaged);
    repo.diff_state.diff_target = Some(target.clone());
    let position = |current| Position {
        current,
        total: 3,
        complete: true,
    };
    cx.update(|_, app| {
        details.update(app, |pane, cx| {
            pane.state = Arc::new(AppState {
                repos: vec![repo],
                active_repo: Some(repo_id),
                ..AppState::test_default()
            });
            let controller = pane.file_controller(repo_id, list);
            controller.borrow_mut().query = ".rs".into();
            pane.set_file_list_layout(FileListLayout::Flat, cx);
            assert_eq!(pane.review_search_status(list), position(Some(2)));
            // Same plan, same spelling, different source.
            let select = |pane: &mut DetailsPaneView, target| {
                Arc::make_mut(&mut pane.state).repos[0]
                    .diff_state
                    .diff_target = Some(target);
            };
            select(pane, target.clone().in_worktree("/tmp/elsewhere".into()));
            assert_eq!(pane.review_search_status(list), position(None));
            select(
                pane,
                DiffTarget::working_tree("src/c.rs".into(), DiffArea::Staged),
            );
            assert_eq!(pane.review_search_status(list), position(None));
            select(pane, target);
            pane.status_file_sort
                .insert(section, CommitFileSort::PathDescending);
            assert_eq!(pane.review_search_status(list), position(Some(0)));
            let repo = &mut Arc::make_mut(&mut pane.state).repos[0];
            repo.worktree_status = entries(["src/d.rs", "src/c.rs", "src/a.rs"]);
            repo.worktree_status_rev += 1;
            assert_eq!(pane.review_search_status(list), position(Some(1)));
            pane.set_file_list_layout(FileListLayout::Tree, cx);
            assert_eq!(pane.review_search_status(list), position(Some(1)));
            let data = pane.review_list(list).unwrap();
            let Some(FileListRow::Directory { key, chain, .. }) = data.plan.row_at(RowIx(0)) else {
                panic!("expected the src directory");
            };
            controller.borrow_mut().collapsed.collapse(key, &chain);
            assert_eq!(pane.review_search_status(list), NoMatches);
            controller.borrow_mut().collapsed.expand(&chain);
            assert_eq!(pane.review_search_status(list), position(Some(1)));
            pane.set_file_list_layout(FileListLayout::Groups, cx);
            assert_eq!(pane.review_search_status(list), position(Some(1)));
            let data = pane.review_list(list).unwrap();
            let Some(FileListRow::Group { group, .. }) = data.plan.row_at(RowIx(0)) else {
                panic!("expected a change kind header");
            };
            pane.toggle_file_list_group(repo_id, list, group, cx);
            assert_eq!(pane.review_search_status(list), NoMatches);
            pane.toggle_file_list_group(repo_id, list, group, cx);
            assert_eq!(pane.review_search_status(list), position(Some(1)));
            DetailsPaneView::take_status_footer_work();
            controller.borrow_mut().query = "d.rs".into();
            assert_eq!(
                pane.review_search_status(list),
                Position {
                    current: None,
                    total: 1,
                    complete: true
                }
            );
            controller.borrow_mut().query = "c.rs".into();
            assert_eq!(
                pane.review_search_status(list),
                Position {
                    current: Some(0),
                    total: 1,
                    complete: true
                }
            );
            controller.borrow_mut().query = "C.RS".into();
            assert_eq!(
                pane.review_search_status(list),
                Position {
                    current: Some(0),
                    total: 1,
                    complete: true,
                }
            );
            controller.borrow_mut().search_options.match_case = true;
            assert_eq!(pane.review_search_status(list), NoMatches);
            controller.borrow_mut().query = "[".into();
            controller.borrow_mut().search_options.regex = true;
            assert_eq!(
                pane.review_search_status(list),
                components::QuickSearchStatus::InvalidRegex
            );
            let order = pane
                .status_section_order(&pane.state.repos[0], section)
                .unwrap();
            assert!(order.is_empty());
            assert_eq!(
                DetailsPaneView::take_status_footer_work().projection_builds,
                0
            );
            pane.status_file_sort
                .insert(section, CommitFileSort::PathAscending);
            controller.borrow_mut().query = "".into();
            let order = pane
                .status_section_order(&pane.state.repos[0], section)
                .unwrap();
            assert_eq!(order.as_ref(), &[2, 1, 0]);
            assert_eq!(
                DetailsPaneView::take_status_footer_work().projection_builds,
                1
            );
        });
    });
}

/// A file opened from the diff or history has no keyboard cursor in the
/// list. Look up its zero-based search position after warming each layout.
#[gpui::test]
#[ignore = "locating an externally selected file in a filtered status list"]
fn timing_review_search_position(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    let list = FileListId::Status(StatusSection::CombinedUnstaged);
    let repo_id = RepoId(1);
    for count in [1_000, 50_000] {
        let mut repo = RepoState::new_opening(
            repo_id,
            RepoSpec {
                workdir: "/tmp/review-search".into(),
            },
        );
        repo.open = Loadable::Ready(());
        repo.repository_mode = Some(RepositoryMode::WorkingTree);
        let entries: Vec<_> = (0..count)
            .map(|index| FileStatus {
                path: format!("src/file-{index:05}.rs").into(),
                kind: FileStatusKind::Modified,
                conflict: None,
            })
            .collect();
        repo.diff_state.diff_target = Some(DiffTarget::working_tree(
            entries.last().unwrap().path.clone(),
            DiffArea::Unstaged,
        ));
        repo.worktree_status = Loadable::Ready(Arc::new(entries));
        repo.worktree_status_rev = count as u64;
        repo.staged_status = Loadable::Ready(Arc::new(Vec::new()));
        store.replace_snapshot_for_test(Arc::new(AppState {
            repos: vec![repo],
            active_repo: Some(repo_id),
            ..AppState::test_default()
        }));
        cx.update(|_, app| {
            view.update(app, |root, cx| test_support::sync_store_snapshot(root, cx));
        });
        // Let the active-repository observer reset the old tab's filter.
        cx.update(|_, app| {
            let details = view.read(app).details_pane.clone();
            details.update(app, |pane, cx| {
                assert_eq!(pane.active_repo_id(), Some(repo_id));
                pane.set_change_tracking_view(ChangeTrackingView::Combined, cx);
                pane.file_controller(repo_id, list).borrow_mut().query = ".rs".into();
            });
        });
        for layout in [
            FileListLayout::Flat,
            FileListLayout::Tree,
            FileListLayout::Groups,
        ] {
            cx.update(|_, app| {
                let details = view.read(app).details_pane.clone();
                details.update(app, |pane, cx| {
                    pane.set_file_list_layout(layout, cx);
                    let expected = components::QuickSearchStatus::Position {
                        current: Some(count - 1),
                        total: count,
                        complete: true,
                    };
                    assert_eq!(pane.review_search_status(list), expected);
                    assert!(pane.review_cursor.is_none());
                    for sample in 0..12 {
                        let start = Instant::now();
                        let actual = pane.review_search_status(list);
                        let elapsed = start.elapsed().as_nanos();
                        assert_eq!(actual, expected);
                        eprintln!("locate count={count} layout={layout:?} sample={sample} handler_ns={elapsed}");
                    }
                });
            });
        }
    }
}
