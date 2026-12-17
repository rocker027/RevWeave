use super::*;

fn click_debug_selector(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("expected {selector} in debug bounds"))
        .center();
    cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.run_until_parked();
}

fn github_sample_repo(connection_id: &str) -> gitcomet_integrations::RemoteRepository {
    gitcomet_integrations::RemoteRepository {
        id: "1".to_string(),
        name: "RevWeave".to_string(),
        full_name: "rocker027/RevWeave".to_string(),
        description: Some("Desktop Git client".to_string()),
        ssh_url: "git@github.com:rocker027/RevWeave.git".to_string(),
        https_url: "https://github.com/rocker027/RevWeave.git".to_string(),
        web_url: "https://github.com/rocker027/RevWeave".to_string(),
        private: false,
        default_branch: Some("master".to_string()),
        updated_at: None,
        provider: gitcomet_integrations::ProviderKind::GitHub,
        connection_id: connection_id.to_string(),
        host: "github.com".to_string(),
    }
}

fn open_add_remote_popover(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<GitCometView>,
    connected: Option<(
        gitcomet_state::session::IntegrationConnection,
        gitcomet_integrations::RemoteRepository,
    )>,
) {
    cx.update(|window, app| {
        crate::app::bind_text_input_keys_for_test(app);
        view.update(app, |this, cx| {
            this.popover_host.update(cx, |host, cx| {
                host.open_popover_at(
                    PopoverKind::remote(RepoId(1), RemotePopoverKind::AddPrompt),
                    gpui::point(gpui::px(120.0), gpui::px(72.0)),
                    window,
                    cx,
                );
                if let Some((gh, repo)) = connected {
                    host.clone_remote_search.connected = vec![gh];
                    host.clone_remote_search.results = vec![repo];
                    host.clone_remote_search.loading = false;
                    host.clone_remote_search.protocol =
                        crate::view::panels::popover::clone_repo::CloneUrlProtocol::Ssh;
                }
                cx.notify();
            });
        });
        let _ = window.draw(app);
    });
}

fn remote_url_text(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<GitCometView>) -> String {
    cx.update(|_window, app| {
        view.read(app)
            .popover_host
            .read(app)
            .remote_url_input
            .read(app)
            .text()
            .to_string()
    })
}

#[gpui::test]
fn opening_add_remote_clears_a_previous_clone_search_query(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));

    cx.update(|window, app| {
        crate::app::bind_text_input_keys_for_test(app);
        view.update(app, |this, cx| {
            this.popover_host.update(cx, |host, cx| {
                host.open_popover_at(
                    PopoverKind::CloneRepo,
                    gpui::point(gpui::px(120.0), gpui::px(72.0)),
                    window,
                    cx,
                );
                host.clone_remote_search
                    .search_input
                    .update(cx, |input, cx| {
                        input.set_text("old-query", cx);
                    });
                host.open_popover_at(
                    PopoverKind::remote(RepoId(1), RemotePopoverKind::AddPrompt),
                    gpui::point(gpui::px(120.0), gpui::px(72.0)),
                    window,
                    cx,
                );
            });
        });
        let _ = window.draw(app);
    });

    let query = cx.update(|_window, app| {
        view.read(app)
            .popover_host
            .read(app)
            .clone_remote_search
            .search_input
            .read(app)
            .text()
            .to_string()
    });
    assert_eq!(query, "");
}

#[gpui::test]
fn add_remote_hides_account_repo_list_when_github_is_disconnected(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));

    open_add_remote_popover(cx, &view, None);

    assert!(
        cx.debug_bounds("add_remote_results_list").is_none(),
        "disconnected accounts must not show a GitHub repo picker"
    );
    assert!(
        cx.debug_bounds("add_remote_repo_row_0").is_none(),
        "disconnected accounts must not list account repositories"
    );
}

#[gpui::test]
fn add_remote_account_repo_selection_fills_ssh_and_https_urls(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));

    let mut gh = gitcomet_state::session::IntegrationConnection::default_github();
    gh.connected = true;
    gh.username = Some("rocker027".to_string());
    let sample_repo = github_sample_repo(&gh.id);

    open_add_remote_popover(cx, &view, Some((gh, sample_repo)));

    cx.debug_bounds("add_remote_results_list")
        .expect("expected the signed-in GitHub repo list");
    click_debug_selector(cx, "add_remote_repo_row_0");
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert_eq!(
        remote_url_text(cx, &view),
        "git@github.com:rocker027/RevWeave.git"
    );

    click_debug_selector(cx, "add_remote_proto_https");
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
    click_debug_selector(cx, "add_remote_repo_row_0");
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert_eq!(
        remote_url_text(cx, &view),
        "https://github.com/rocker027/RevWeave.git"
    );
}

#[test]
fn remote_repo_picker_is_open_for_clone_and_add_remote_only() {
    assert!(
        crate::view::panels::popover::clone_repo::is_remote_repo_picker_open(Some(
            &PopoverKind::CloneRepo
        ))
    );
    assert!(
        crate::view::panels::popover::clone_repo::is_remote_repo_picker_open(Some(
            &PopoverKind::remote(RepoId(1), RemotePopoverKind::AddPrompt)
        ))
    );
    assert!(
        !crate::view::panels::popover::clone_repo::is_remote_repo_picker_open(Some(
            &PopoverKind::remote(
                RepoId(1),
                RemotePopoverKind::EditUrlPrompt {
                    name: "origin".into(),
                    kind: gitcomet_core::services::RemoteUrlKind::Fetch,
                }
            )
        ))
    );
    assert!(!crate::view::panels::popover::clone_repo::is_remote_repo_picker_open(None));
}
