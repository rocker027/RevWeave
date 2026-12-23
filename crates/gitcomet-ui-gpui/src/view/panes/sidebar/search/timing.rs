use super::*;
use crate::view::panes::sidebar::long_list_tests::{branch_fixture, file_fixture};
use crate::view::test_support::{self, TestBackend};
use std::time::{Duration, Instant};

pub(super) fn search_window(
    state: Arc<AppState>,
    cx: &mut gpui::TestAppContext,
) -> (
    Entity<GitCometView>,
    Entity<SidebarPaneView>,
    &mut gpui::VisualTestContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store, events, None, window, cx)
    });
    let pane = cx.update(|_, app| {
        view.update(app, |view, cx| {
            view.store.replace_snapshot_for_test(state.clone());
            test_support::push_test_state(view, state, cx);
            view.set_sidebar_collapsed(false, cx);
            view.sidebar_pane.clone()
        })
    });
    test_support::redraw(cx);
    (view, pane, cx)
}

#[gpui::test]
#[ignore = "expanded file tree timing probe"]
fn timing_expanded_directory_navigation(cx: &mut gpui::TestAppContext) {
    const DIRS: usize = 25_000;
    let mut state = file_fixture(0);
    let snapshot = Arc::make_mut(&mut state);
    snapshot.sidebar_mode = SidebarMode::Files;
    let browser = &mut snapshot.repos[0].file_browser;
    let mut entries = Vec::with_capacity(DIRS * 2);
    for ix in 0..DIRS {
        let name = format!("folder-{ix:05}");
        let path = Arc::new(PathBuf::from(&name));
        browser.expanded_dirs.insert(path.clone());
        entries.push(FileEntry {
            name,
            kind: FileEntryKind::Directory,
            path: path.clone(),
            depth: 0,
            ignored: false,
        });
        entries.push(FileEntry {
            name: "item.txt".into(),
            kind: FileEntryKind::File,
            path: Arc::new(path.join("item.txt")),
            depth: 1,
            ignored: false,
        });
    }
    browser.entries = Loadable::Ready(Arc::new(entries));
    browser.bump_rev();
    let (view, pane, cx) = search_window(state, cx);
    let (store, first) = cx.update(|window, app| {
        let focus = pane.read(app).explorer_focus.clone();
        window.focus(&focus, app);
        (
            view.read(app).store.clone(),
            pane.read(app).file_navigation(app),
        )
    });
    assert_eq!(first.rows.len(), DIRS * 2);
    test_support::redraw(cx);
    for sample in 0..12 {
        let directory = sample % 2 == 1;
        let key = if sample == 0 {
            "end"
        } else if directory {
            "up"
        } else {
            "down"
        };
        let start = Instant::now();
        cx.simulate_keystrokes(key);
        store
            .barrier_for_test()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let applied = start.elapsed();
        cx.update(|_, app| {
            view.update(app, |view, cx| test_support::sync_store_snapshot(view, cx));
        });
        test_support::redraw(cx);
        let frame = start.elapsed();
        let snapshot = store.snapshot();
        let browser = &snapshot.repos[0].file_browser;
        let expected = if directory {
            "folder-24999"
        } else {
            "folder-24999/item.txt"
        };
        assert_eq!(
            browser.selection.focused.as_deref(),
            Some(std::path::Path::new(expected))
        );
        assert_eq!(browser.selection.paths.len(), 1);
        assert_eq!(browser.expanded_dirs.len(), DIRS);
        cx.update(|_, app| {
            assert!(Rc::ptr_eq(&first, &pane.read(app).file_navigation(app)));
        });
        eprintln!(
            "expanded count={DIRS} sample={sample} applied_us={} frame_us={}",
            applied.as_micros(),
            frame.as_micros()
        );
    }
}

#[gpui::test]
#[ignore = "sidebar timing probe"]
fn timing_sidebar_file_search(cx: &mut gpui::TestAppContext) {
    for count in [1_000, 50_000] {
        let mut state = file_fixture(count);
        let snapshot = Arc::make_mut(&mut state);
        snapshot.sidebar_mode = SidebarMode::Files;
        let browser = &mut snapshot.repos[0].file_browser;
        browser.search_query = "file_".into();
        browser.selection.focused = Some(PathBuf::from(format!("file_{:06}.txt", count - 1)));
        browser.bump_rev();
        let (view, pane, cx) = search_window(state, cx);
        cx.update(|_, app| {
            pane.update(app, |pane, cx| {
                pane.file_search_open = true;
                assert_eq!(pane.sidebar_search_current(true, cx), Some(count - 1));
                cx.notify();
            })
        });
        test_support::redraw(cx);
        for sample in 0..12 {
            let forward = sample % 2 != 0;
            let expected = if forward { count - 1 } else { count - 2 };
            let started = Instant::now();
            cx.update(|window, app| {
                pane.update(app, |pane, cx| {
                    pane.sidebar_search_step(true, forward, window, cx);
                })
            });
            let dispatched = started.elapsed();
            let store = cx.update(|_, app| view.read(app).store.clone());
            store
                .barrier_for_test()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            cx.update(|_, app| {
                view.update(app, |view, cx| test_support::sync_store_snapshot(view, cx))
            });
            test_support::redraw(cx);
            let frame = started.elapsed();
            let focused = format!("file_{expected:06}.txt");
            let snapshot = store.snapshot();
            let selection = &snapshot.repos[0].file_browser.selection;
            assert_eq!(
                selection.focused.as_deref(),
                Some(std::path::Path::new(&focused))
            );
            assert_eq!(selection.paths.len(), 1);
            let lookup = cx.update(|_, app| {
                pane.update(app, |pane, cx| {
                    let start = Instant::now();
                    let position = pane.sidebar_search_current(true, cx);
                    let elapsed = start.elapsed();
                    assert_eq!(position, Some(expected));
                    elapsed
                })
            });
            eprintln!(
                "files count={count} sample={sample} dispatch_us={} frame_us={} lookup_ns={}",
                dispatched.as_micros(),
                frame.as_micros(),
                lookup.as_nanos()
            );
        }
    }
}

#[gpui::test]
#[ignore = "sidebar timing probe"]
fn timing_sidebar_branch_search(cx: &mut gpui::TestAppContext) {
    for count in [1_000, 40_000] {
        let (_view, pane, cx) = search_window(branch_fixture(count / 2), cx);
        cx.update(|_, app| {
            pane.update(app, |pane, cx| {
                pane.set_branch_filter_query_for_test("topic");
                let rows = pane.branch_sidebar_presentation_cached().unwrap().rows;
                pane.branch_search_cursor = rows
                    .iter()
                    .rposition(|r| matches!(r, BranchSidebarRow::Branch { .. }));
                for sample in 0..12 {
                    let start = Instant::now();
                    let current = pane.sidebar_search_current(false, cx);
                    let elapsed = start.elapsed();
                    assert_eq!(current, Some(count - 1));
                    eprintln!(
                        "branches count={count} sample={sample} lookup_ns={}",
                        elapsed.as_nanos()
                    );
                }
            })
        });
    }
}
