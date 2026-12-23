use super::*;

#[test]
fn integrations_category_matches_english_and_chinese_search_queries() {
    for query in [
        "integrations",
        "github",
        "gitlab",
        "oauth",
        "ssh key",
        "整合",
        "金鑰",
    ] {
        assert!(
            SettingsCategory::Integrations.matches_query(query),
            "expected Integrations category to match search query `{query}`"
        );
    }
}

#[gpui::test]
fn integrations_settings_renders_provider_list_login_tabs_and_gitlab_form(
    cx: &mut gpui::TestAppContext,
) {
    let (store, events) = AppStore::new_test(std::sync::Arc::new(TestBackend));
    let (_main_view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));

    cx.update(|window, app| {
        let _ = window.draw(app);
        open_settings_window(app);
    });
    cx.run_until_parked();

    let settings_window = cx.update(|_window, app| {
        app.windows()
            .into_iter()
            .find_map(|window| window.downcast::<SettingsWindowView>())
            .expect("settings window should be open")
    });

    let mut settings_cx = gpui::VisualTestContext::from_window(*settings_window.deref(), cx);
    settings_cx.run_until_parked();
    let _ = settings_window.update(&mut settings_cx, |settings, _window, cx| {
        settings.select_category(SettingsCategory::Integrations, cx);
    });
    settings_cx.simulate_resize(size(px(SETTINGS_WINDOW_DEFAULT_WIDTH_PX), px(900.0)));
    settings_cx.run_until_parked();
    settings_cx.update(|window, app| {
        let _ = window.draw(app);
    });

    for selector in [
        "settings_window_integrations_card",
        "settings_integrations_provider_github:default",
        "settings_integrations_add_gitlab",
        "settings_integrations_gh_tab_pkce",
        "settings_integrations_gh_tab_pat",
        "settings_integrations_gh_start_pkce",
        "settings_integrations_ssh_generate",
        "settings_integrations_ssh_browse_private",
        "settings_integrations_ssh_browse_public",
    ] {
        assert!(
            settings_cx.debug_bounds(selector).is_some(),
            "expected `{selector}` on Integrations settings page"
        );
    }

    // Switch to PAT tab and verify PAT button appears.
    let pat_tab = settings_cx
        .debug_bounds("settings_integrations_gh_tab_pat")
        .unwrap();
    settings_cx.simulate_click(pat_tab.center(), Modifiers::default());
    settings_cx.run_until_parked();
    settings_cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert!(
        settings_cx
            .debug_bounds("settings_integrations_gh_connect_pat")
            .is_some(),
        "expected PAT connect button when PAT tab is selected"
    );

    // Open Add GitLab Self-Managed form.
    let add_gl = settings_cx
        .debug_bounds("settings_integrations_add_gitlab")
        .unwrap();
    settings_cx.simulate_click(add_gl.center(), Modifiers::default());
    settings_cx.run_until_parked();
    settings_cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert!(
        settings_cx
            .debug_bounds("settings_integrations_gitlab_save")
            .is_some(),
        "expected Add GitLab Self-Managed form submit button"
    );

    // A press dragged off the provider must not discard the current form.
    let provider = settings_cx
        .debug_bounds("settings_integrations_provider_github:default")
        .unwrap()
        .center();
    let outside = add_gl.center();
    settings_cx.simulate_mouse_move(provider, None, Modifiers::default());
    settings_cx.simulate_mouse_down(provider, gpui::MouseButton::Left, Modifiers::default());
    settings_cx.simulate_mouse_move(outside, Some(gpui::MouseButton::Left), Modifiers::default());
    settings_cx.simulate_mouse_up(outside, gpui::MouseButton::Left, Modifiers::default());
    settings_cx.run_until_parked();
    settings_cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert!(
        settings_cx
            .debug_bounds("settings_integrations_gitlab_save")
            .is_some()
    );

    settings_cx.simulate_click(provider, Modifiers::default());
    settings_cx.run_until_parked();
    settings_cx.update(|window, app| {
        let _ = window.draw(app);
    });
    assert!(
        settings_cx
            .debug_bounds("settings_integrations_gh_tab_pat")
            .is_some()
    );
    assert!(
        settings_cx
            .debug_bounds("settings_integrations_gitlab_save")
            .is_none()
    );
}
