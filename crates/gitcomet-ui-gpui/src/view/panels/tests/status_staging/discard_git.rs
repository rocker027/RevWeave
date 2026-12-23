//! Exercise the click through the real Git backend. A change to the index by
//! another tool need not have reached either UI snapshot by the time we click.
use super::*;

#[derive(Debug, Clone, Copy)]
enum IndexChange {
    None,
    StageNew,
    StopTracking,
}

fn reviewed_discard(cx: &mut gpui::TestAppContext, other: IndexChange) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    restore_repository(root, clean_repository_template());
    std::fs::write(root.join("a.txt"), "staged\n").unwrap();
    git(root, &["add", "--", "a.txt"]);
    std::fs::write(root.join("a.txt"), "partial\n").unwrap();
    std::fs::write(root.join("b.txt"), "edited\n").unwrap();
    std::fs::write(root.join("new.txt"), "keep until confirmed\n").unwrap();
    let mut scenario = ScenarioApp {
        app: cx.new_app(),
        store: None,
        finished: false,
    };
    let backend = gitcomet_git_gix::GixBackend.open(root).unwrap();
    let cancel = gitcomet_core::services::CancellationToken::new();
    let status = backend.status(&cancel).unwrap();
    assert_eq!(status.unstaged.len(), 3);
    let mut repo = opening_repo_state(REPO, root);
    repo.open = Loadable::Ready(());
    repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
    repo.submodules = Loadable::Ready(Arc::new(backend.list_submodules(&cancel).unwrap()));
    repo.worktree_status = Loadable::Ready(Arc::clone(&status.unstaged));
    repo.staged_status = Loadable::Ready(Arc::clone(&status.staged));
    repo.status = Loadable::Ready(Arc::new(status));
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    scenario.store = Some(store.clone());
    store.disable_repo_monitors_for_test();
    let for_view = store.clone();
    let (view, cx) = scenario
        .app
        .add_window_view(|window, cx| GitCometView::new(for_view, events, None, window, cx));
    crate::view::test_support::drain_store_worker(&view, cx);
    super::super::shortcuts::apply_state(cx, &view, app_state_with_repo(repo, REPO));
    store.insert_repo_for_test(REPO, backend.clone());
    cx.update(|window, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.status_multi_selection.insert(
                REPO,
                StatusMultiSelection {
                    unstaged: vec!["a.txt".into(), "b.txt".into(), "new.txt".into()],
                    ..Default::default()
                },
            );
            cx.notify();
        });
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.context_menu_activate_action(
                ContextMenuAction::DiscardWorktreeChangesSelectionOrPath {
                    repo_id: REPO,
                    area: DiffArea::Unstaged,
                    path: "a.txt".into(),
                },
                window,
                cx,
            );
        });
    });
    draw_and_drain_test_window(cx);
    assert!(cx.debug_bounds("discard_changes_go").is_some());
    match other {
        IndexChange::None => {}
        IndexChange::StageNew => git(root, &["add", "--", "new.txt"]),
        IndexChange::StopTracking => git(root, &["rm", "--cached", "--quiet", "--", "b.txt"]),
    }
    let live = backend.status(&cancel).unwrap();
    match other {
        IndexChange::StageNew => assert!(
            live.staged
                .iter()
                .any(|f| f.path == Path::new("new.txt") && f.kind == FileStatusKind::Added)
        ),
        IndexChange::StopTracking => assert!(
            live.unstaged
                .iter()
                .any(|f| f.path == Path::new("b.txt") && f.kind == FileStatusKind::Untracked)
        ),
        IndexChange::None => {}
    }
    let index = git_output(root, &["ls-files", "--stage"]);
    let before = store.snapshot().repos[0].ops_rev;
    click(cx, "discard_changes_go");
    let snapshot = wait_for(cx, &view, &store, "confirmed worktree operation", |r| {
        r.ops_rev >= before + 2
            && r.local_actions_in_flight == 0
            && !r
                .loads_in_flight
                .is_in_flight(gitcomet_state::model::LoadKind::WorktreeStatus)
            && r.worktree_status_entries().is_some()
    });
    let error = &snapshot.repos[0].feedback.last_error;
    let content = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    match other {
        IndexChange::None => {
            assert!(error.is_none(), "{error:?}");
            assert_eq!(content("a.txt").as_deref(), Some("staged\n"));
            assert_eq!(content("b.txt").as_deref(), Some("base\n"));
            assert!(!root.join("new.txt").exists());
        }
        _ => {
            assert_eq!(
                content("b.txt").as_deref(),
                Some("edited\n"),
                "a reviewed restore must not become a removal ({other:?})"
            );
            assert_eq!(
                content("new.txt").as_deref(),
                Some("keep until confirmed\n"),
                "the new file must survive ({other:?})"
            );
            assert_eq!(
                content("a.txt").as_deref(),
                Some("partial\n"),
                "do not start the other restores ({other:?})"
            );
            assert!(error.is_some(), "report the stale selection to the user");
        }
    }
    assert_eq!(git_output(root, &["ls-files", "--stage"]), index);
    let remaining = cx.update(|_, app| {
        view.read(app)
            .details_pane
            .read(app)
            .status_selected_paths_for_area(REPO, DiffArea::Unstaged)
            .to_vec()
    });
    match other {
        IndexChange::None => assert!(remaining.is_empty(), "successful discard clears its rows"),
        _ => assert!(
            remaining.contains(&PathBuf::from("a.txt")),
            "a refused operation must keep unchanged selections for review: {remaining:?}"
        ),
    }
    store.dispatch(Msg::CloseRepo { repo_id: REPO });
    crate::view::test_support::drain_store_worker(&view, cx);
    drop(view);
    scenario.finish().unwrap();
}

#[gpui::test]
fn reviewed_discard_protects_a_file_that_became_untracked(cx: &mut gpui::TestAppContext) {
    reviewed_discard(cx, IndexChange::StopTracking);
}

#[gpui::test]
fn reviewed_discard_rejects_the_batch_if_a_new_file_was_staged(cx: &mut gpui::TestAppContext) {
    reviewed_discard(cx, IndexChange::StageNew);
}

#[gpui::test]
fn reviewed_discard_restores_the_index_and_deletes_only_the_confirmed_untracked_file(
    cx: &mut gpui::TestAppContext,
) {
    reviewed_discard(cx, IndexChange::None);
}
