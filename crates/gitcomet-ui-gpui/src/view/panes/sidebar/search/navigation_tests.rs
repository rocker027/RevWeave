use super::timing::search_window as file_window;
use super::*;
use crate::view::panes::sidebar::long_list_tests::file_fixture;
use crate::view::test_support;
use std::path::Path;

fn file_tree() -> Arc<AppState> {
    let mut state = file_fixture(0);
    let snapshot = Arc::make_mut(&mut state);
    snapshot.sidebar_mode = SidebarMode::Files;
    let browser = &mut snapshot.repos[0].file_browser;
    browser.show_hidden = false;
    browser.entries = Loadable::Ready(Arc::new(
        [
            "a/",
            "a/one.txt",
            "a/.dot.txt",
            "b/",
            "b/two.txt",
            "b/.dot.txt",
            ".git/config.txt",
        ]
        .into_iter()
        .map(|item| {
            let path = PathBuf::from(item.trim_end_matches('/'));
            FileEntry {
                name: path.file_name().unwrap().to_string_lossy().into_owned(),
                depth: path.components().count() - 1,
                path: Arc::new(path),
                kind: if item.ends_with('/') {
                    FileEntryKind::Directory
                } else {
                    FileEntryKind::File
                },
                ignored: false,
            }
        })
        .collect(),
    ));
    browser.expanded_dirs.insert(Arc::new(PathBuf::from("a")));
    browser.bump_rev();
    state
}

#[gpui::test]
fn file_rows_survive_selection_but_not_a_same_size_tree_or_reveal_change(
    cx: &mut gpui::TestAppContext,
) {
    let mut state = file_tree();
    let (view, pane, cx) = file_window(state.clone(), cx);
    let project = |state: &Arc<AppState>, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            view.update(app, |v, cx| {
                test_support::push_test_state(v, state.clone(), cx)
            })
        });
        cx.update(|_, app| pane.read(app).file_navigation(app))
    };
    let first = project(&state, cx);
    assert_eq!(first.rows.len(), 3);
    assert!(first.matches.is_empty());
    let store = cx.update(|_, app| view.read(app).store.clone());
    store.dispatch(Msg::FocusExplorerPath {
        repo_id: state.repos[0].id,
        path: "a/one.txt".into(),
    });
    test_support::drain_store_worker(&view, cx);
    state = store.snapshot();
    assert_eq!(
        state.repos[0].file_browser.selection.focused.as_deref(),
        Some(Path::new("a/one.txt"))
    );
    assert!(Rc::ptr_eq(&first, &project(&state, cx)));

    let browser = &mut Arc::make_mut(&mut state).repos[0].file_browser;
    browser.expanded_dirs = [Arc::new("b".into())].into_iter().collect();
    browser.bump_rev();
    let second = project(&state, cx);
    assert!(!Rc::ptr_eq(&first, &second));
    assert_eq!(second.rows[2].entry_index(), Some(4));

    let browser = &mut Arc::make_mut(&mut state).repos[0].file_browser;
    browser.search_query = ".txt".into();
    browser.revealed_paths.insert("b/.dot.txt".into());
    browser.bump_rev();
    let searched = project(&state, cx);
    assert_eq!(&*searched.matches, &[1, 3, 4]);
    let browser = &mut Arc::make_mut(&mut state).repos[0].file_browser;
    browser.revealed_paths = ["a/.dot.txt".into()].into_iter().collect();
    browser.bump_rev();
    let revealed = project(&state, cx);
    assert_eq!(&*revealed.matches, &[1, 2, 4]);
    assert_eq!(revealed.rows[2].entry_index(), Some(2));

    let browser = &mut Arc::make_mut(&mut state).repos[0].file_browser;
    let Loadable::Ready(entries) = &mut browser.entries else {
        panic!()
    };
    Arc::make_mut(entries)[1].path = Arc::new("a/renamed.rs".into());
    browser.bump_rev();
    let renamed = project(&state, cx);
    assert_eq!(&*renamed.matches, &[1, 3]);
    assert!(!Rc::ptr_eq(&renamed, &revealed));
    cx.update(|_, app| {
        pane.update(app, |pane, cx| {
            pane.file_search_options.whole_word = true;
            assert!(!Rc::ptr_eq(&renamed, &pane.file_navigation(cx)));
        })
    });
}

#[gpui::test]
fn search_tracks_pinned_and_tree_copies_while_arrows_skip_pins(cx: &mut gpui::TestAppContext) {
    let mut state = file_tree();
    Arc::make_mut(&mut state).repos[0].file_browser.search_query = ".txt".into();
    let (_view, pane, cx) = file_window(state, cx);
    cx.update(|_, app| {
        let pane = pane.read(app);
        let repo = pane.active_repo().unwrap();
        let rows = pane
            .compute_file_browser_visible_rows(repo, vec!["a/one.txt".into(), "b/no.rs".into()]);
        let nav = FileNavigation::new(rows.into(), true);
        let entries = pane.file_entries();
        assert_eq!(&*nav.matches, &[1, 3, 5]);
        let path = Path::new("a/one.txt");
        assert_eq!(nav.focused_row(entries, path, false), Some(1));
        assert_eq!(nav.focused_row(entries, path, true), Some(3));
        assert_eq!(nav.focused_row(entries, path, false), Some(3));
        assert_eq!(nav.tree_destination("home", None), Some(2));
        assert_eq!(nav.tree_destination("up", Some(2)), Some(2));
        assert_eq!(nav.tree_destination("down", Some(3)), Some(4));
        assert_eq!(nav.tree_destination("end", None), Some(5));
        assert_eq!(nav.tree_destination("down", Some(5)), Some(5));
    });
}

#[gpui::test]
fn rapid_range_selection_uses_the_store_anchor_and_the_visible_order(
    cx: &mut gpui::TestAppContext,
) {
    let (view, pane, cx) = file_window(file_tree(), cx);
    cx.update(|window, app| {
        pane.update(app, |pane, cx| {
            pane.explorer_select("a".into(), gpui::Modifiers::default(), false, window, cx);
            pane.explorer_select(
                "b".into(),
                gpui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
                false,
                window,
                cx,
            );
        })
    });
    test_support::drain_store_worker(&view, cx);
    cx.update(|_, app| {
        let state = view.read(app).store.snapshot();
        let selection = &state.repos[0].file_browser.selection;
        assert_eq!(selection.focused.as_deref(), Some(Path::new("b")));
        assert_eq!(selection.anchor.as_deref(), Some(Path::new("a")));
        assert_eq!(
            selection.paths,
            ["a", "a/one.txt", "b"]
                .into_iter()
                .map(PathBuf::from)
                .collect()
        );
    });
}
