use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Keep the directory and repository real. Only the initial errors are
/// injected, so the retry has to run the regular status and history loads.
#[derive(Default)]
struct RecoveringBackend(AtomicUsize);

impl GitBackend for RecoveringBackend {
    fn open(&self, workdir: &Path) -> Result<Arc<dyn GitRepository>> {
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => Err(std::io::Error::from(std::io::ErrorKind::NotFound).into()),
            1 => Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()),
            _ => gitcomet_git_gix::GixBackend.open(workdir),
        }
    }
}

#[gpui::test]
fn a_failed_repository_can_be_retried_in_the_same_tab(cx: &mut gpui::TestAppContext) {
    let (_dir, _, primary) = worktree_workspace::primary_repo();
    let backend = Arc::new(RecoveringBackend::default());
    let (store, events) = AppStore::new_test(backend.clone());
    store.disable_repo_monitors_for_test();
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store.clone(), events, None, window, cx)
    });
    install_app_shortcuts_for_test(cx, backend.clone());
    store.dispatch(Msg::OpenRepo(primary.clone()));
    let failed = |attempt| {
        let next = store.snapshot();
        next.repo_open_failure_revision == attempt
            && next.repos.len() == 1
            && matches!(next.repos[0].open, Loadable::Error(_))
    };
    wait_until("the missing repository", || failed(1));
    let first = store.snapshot();
    let id = first.active_repo.unwrap();
    assert!(first.repos[0].feedback.missing_on_disk);
    sync_view_snapshot(cx, &view);
    assert!(cx.debug_bounds("repository_missing").is_some());
    assert!(cx.debug_bounds("repository_open_error").is_none());
    assert!(cx.debug_bounds("unstaged_header").is_none());
    assert!(cx.debug_bounds("commit_scope_summary").is_none());
    assert!(cx.debug_bounds("status_repository_unavailable").is_some());
    assert_eq!(backend.0.load(Ordering::SeqCst), 1);
    cx.update(|window, app| {
        view.update(app, |root, cx| {
            assert!(root.diff_shortcut_target(window, cx).is_none());
            root.open_commit_search(window, cx);
            let pane = root.main_pane.read(cx);
            assert!(!pane.history_is_active_surface(cx));
            assert!(!pane.history_view.read(cx).history_find_is_open());
        });
    });
    click_debug_selector(cx, "retry_repo_open");

    wait_until("the permission failure", || failed(2));
    sync_view_snapshot(cx, &view);
    assert!(cx.debug_bounds("repository_missing").is_none());
    assert!(cx.debug_bounds("repository_open_error").is_some());
    assert_eq!(backend.0.load(Ordering::SeqCst), 2);
    cx.update(|window, app| {
        let focus = view
            .read(app)
            .mounted_main_focus(app)
            .expect("retry button");
        window.focus(&focus, app);
    });
    cx.simulate_keystrokes("enter");
    // A button activates on key release. simulate_keystrokes sends only
    // key-down, unlike a physical Enter press.
    cx.update(|window, app| {
        window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            }),
            app,
        );
    });
    wait_until("the reopened tab's reads", || {
        let next = store.snapshot();
        next.active_repo == Some(id)
            && next.repos.first().is_some_and(|repo| {
                repo.open.ready().is_some()
                    && repo.status.ready().is_some()
                    && repo.log.ready().is_some_and(|page| page.commits.len() == 1)
            })
    });
    sync_view_snapshot(cx, &view);
    assert!(cx.debug_bounds("repository_open_error").is_none());
    assert!(cx.debug_bounds("retry_repo_open").is_none());
    assert!(cx.debug_bounds("status_repository_unavailable").is_none());
    // An empty, newly opened repository auto-hides Details. Reveal it
    // explicitly to check that the form and the clean status are back.
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            assert!(root.details_auto_hidden(cx));
            root.toggle_details(cx);
        });
    });
    finish_pane_transitions(cx, &view);
    assert!(cx.debug_bounds("commit_scope_summary").is_some());
    assert!(cx.debug_bounds("status_staged_empty").is_some());
    let ready = store.snapshot();
    assert_eq!(ready.repos.len(), 1);
    let repo = &ready.repos[0];
    assert_eq!(repo.id, id);
    assert_eq!(repo.lifetime(), first.repos[0].lifetime());
    assert_eq!(repo.spec.workdir, primary);
    assert!(!repo.feedback.missing_on_disk);
    assert!(repo.feedback.last_error.is_none());
    assert_eq!(backend.0.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn runtime_recovery_does_not_open_dormant_background_tabs(cx: &mut gpui::TestAppContext) {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let (store, events) = AppStore::new_test(Arc::new(RecordingFailingBackend {
        opened: Arc::clone(&opened),
    }));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    let mut state = view_state_with_active_ready_repo(RepoId(1));
    state.repos[0].open = Loadable::Error("Git unavailable".into());
    let mut untouched = RepoState::new_opening(
        RepoId(2),
        RepoSpec {
            workdir: "/tmp/not-visited".into(),
        },
    );
    untouched.open = Loadable::NotLoaded;
    let mut parked = open_repo_state_with_workdir("/tmp/parked");
    parked.id = RepoId(3);
    parked.set_backend_parked_for_test(true);
    state.repos.extend([untouched, parked]);
    store.replace_snapshot_for_test(Arc::new(state));
    sync_view_snapshot(cx, &view);
    cx.update(|_, app| {
        view.update(app, |root, _| root.resume_after_git_runtime_recovery());
    });
    store
        .barrier_for_test()
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    let current = store.snapshot();
    assert!(matches!(current.repos[1].open, Loadable::NotLoaded));
    assert!(current.repos[2].is_backend_parked());
    assert!(current.repos[2].open.ready().is_some());
    wait_until("the active repo retry", || {
        !opened.lock().unwrap().is_empty()
    });
    assert_eq!(*opened.lock().unwrap(), [PathBuf::from("/tmp/repo")]);
}
