use super::*;

fn search_window(
    cx: &mut gpui::TestAppContext,
) -> (Entity<SettingsWindowView>, &mut gpui::VisualTestContext) {
    cx.update(|app| {
        crate::app::bind_app_keys_for_test(app);
        crate::app::bind_text_input_keys_for_test(app);
    });
    let (view, cx) = cx.add_window_view(SettingsWindowView::new);
    cx.update(|window, _| window.activate());
    cx.run_until_parked();
    cx.update(|window, app| {
        window.focus(&view.read(app).search_input.read(app).focus_handle(), app);
        let _ = window.draw(app);
    });
    (view, cx)
}

#[test]
fn settings_search_combines_terms_in_either_language() {
    for (category, query) in [
        (SettingsCategory::Appearance, "  ZOOM   font "),
        (SettingsCategory::Appearance, "字型 大小"),
        (SettingsCategory::Appearance, "佈景 solarized"),
        (SettingsCategory::FileEditing, "自動儲存"),
        (SettingsCategory::Diff, "空白 差異"),
        (SettingsCategory::ChangeTracking, "暫存 下一個"),
        (SettingsCategory::GitLog, "歷史 SHA"),
    ] {
        assert!(category.matches_query(query), "{query}");
    }
    assert!(!SettingsCategory::FileEditing.matches_query("editor timezone"));
}

#[gpui::test]
fn an_empty_settings_search_result_hides_the_previous_card_and_recovers(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = search_window(cx);
    cx.simulate_input("nonesuch-setting");
    crate::test_support::refresh_and_draw(cx);
    cx.update(|_, app| {
        let state = view.read(app);
        assert_eq!(state.search_input.read(app).text(), "nonesuch-setting");
        assert!(state.search_results.is_empty());
    });
    assert!(cx.debug_bounds("settings_window_general").is_none());
    let clear = cx.debug_bounds("settings_clear_search").unwrap().center();
    cx.simulate_click(clear, Modifiers::default());
    crate::test_support::refresh_and_draw(cx);
    // Clearing keeps the last matching category, which can change while typing.
    assert!(cx.debug_bounds("settings_window_nav_general").is_some());
    assert!(cx.debug_bounds("settings_clear_search").is_none());
    cx.update(|window, app| {
        assert!(view.read(app).selected_search_index().is_some());
        let input = view.read(app).search_input.read(app);
        assert!(input.text().is_empty());
        assert!(input.focus_handle().is_focused(window));
    });
}

#[gpui::test]
fn search_resets_page_scroll_and_supports_navigation_without_losing_input_focus(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = search_window(cx);
    cx.update(|_, app| {
        view.update(app, |settings, cx| {
            settings.set_expanded_section(Some(SettingsSection::UiScale), cx);
            settings.selected_category = SettingsCategory::Appearance;
            settings
                .settings_window_scroll
                .set_offset(gpui::point(px(0.0), px(-140.0)));
            settings
                .search_input
                .update(cx, |input, cx| input.set_text("editor", cx));
        });
    });
    crate::test_support::refresh_and_draw(cx);
    cx.simulate_keystrokes("down");
    crate::test_support::refresh_and_draw(cx);
    cx.update(|window, app| {
        let state = view.read(app);
        assert_eq!(state.selected_category, SettingsCategory::FileEditing);
        assert!(state.expanded_section.is_none());
        assert_eq!(state.settings_window_scroll.offset().y, px(0.0));
        assert!(
            state
                .search_input
                .read(app)
                .focus_handle()
                .is_focused(window)
        );
    });
    cx.simulate_keystrokes("up");
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("settings_window_appearance").is_some());
    for (key, expected) in [
        ("f3", SettingsCategory::FileEditing),
        ("f2", SettingsCategory::Appearance),
    ] {
        cx.simulate_keystrokes(key);
        crate::test_support::refresh_and_draw(cx);
        cx.update(|window, app| {
            let settings = view.read(app);
            assert_eq!(settings.selected_category, expected, "{key}");
            assert!(
                settings
                    .search_input
                    .read(app)
                    .focus_handle()
                    .is_focused(window)
            );
        });
    }
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("difftastic");
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("settings_window_diff_card").is_some());
    cx.simulate_keystrokes("escape");
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("settings_window_nav_general").is_some());
    assert!(cx.debug_bounds("settings_window_diff_card").is_some());
}

#[gpui::test]
fn matching_an_extension_only_builds_it_on_explicit_selection(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        let registry = gitcomet_extension_api::Registry::build(vec![Box::new(
            gitcomet_extension_example::review::ReviewExtension,
        )])
        .unwrap();
        crate::view::extension_host::install(registry, app);
    });
    let (settings, cx) = search_window(cx);
    cx.simulate_input("reset review");
    crate::test_support::refresh_and_draw(cx);
    cx.update(|_, app| {
        let state = settings.read(app);
        assert_eq!(state.search_input.read(app).text(), "reset review");
        assert_eq!(state.search_results.len(), 1);
    });
    assert!(
        cx.debug_bounds("settings_window_nav_extension_com.example.review/review-settings")
            .is_some()
    );
    assert!(cx.debug_bounds("example_review_settings").is_none());
    assert!(cx.debug_bounds("settings_window_general").is_none());
    cx.simulate_keystrokes("enter");
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("example_review_settings").is_some());
    cx.simulate_keystrokes("secondary-f");
    cx.simulate_input("timezone");
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("settings_window_general").is_some());
    assert!(cx.debug_bounds("example_review_settings").is_none());
}

#[gpui::test]
fn settings_find_shortcut_can_start_without_a_focused_control(cx: &mut gpui::TestAppContext) {
    let (settings, cx) = search_window(cx);
    cx.update(|window, app| window.blur(app));
    crate::test_support::refresh_and_draw(cx);
    cx.simulate_keystrokes("secondary-f");
    crate::test_support::refresh_and_draw(cx);
    cx.update(|window, app| {
        let input = settings.read(app).search_input.read(app);
        assert!(input.focus_handle().is_focused(window));
    });
}

#[gpui::test]
fn a_settings_filter_needs_no_theme_lookups_on_repaint(cx: &mut gpui::TestAppContext) {
    let (settings, cx) = search_window(cx);
    cx.update(|_, app| {
        settings
            .read(app)
            .search_input
            .clone()
            .update(app, |input, cx| {
                input.set_text("not-a-theme", cx);
            });
    });
    crate::test_support::refresh_and_draw(cx);
    cx.update(|window, app| {
        assert!(settings.read(app).search_results.is_empty());
        let before = crate::theme::runtime_theme_lookups_for_test();
        for _ in 0..3 {
            window.refresh();
            let _ = window.draw(app);
        }
        assert_eq!(crate::theme::runtime_theme_lookups_for_test(), before);
    });
}
