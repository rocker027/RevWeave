use super::*;

#[gpui::test]
fn commit_profile_menu_creates_switches_and_restores_the_git_default(
    cx: &mut gpui::TestAppContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    store.set_commit_identity_resolver(Some(Arc::new(|_| {
        Some(gitcomet_core::commit_identity::CommitIdentity {
            name: "Default Author".to_owned(),
            email: "default@author.example".to_owned(),
        })
    })));
    store.replace_snapshot_for_test(Arc::new(view_state_with_active_ready_repo(RepoId(1))));
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store, events, None, window, cx)
    });
    cx.update(|_, app| {
        crate::app::bind_text_input_keys_for_test(app);
        crate::app::bind_app_keys_for_test(app);
    });
    test_support::redraw(cx);
    let click = |cx: &mut gpui::VisualTestContext, selector| {
        click_debug_selector(cx, selector);
        test_support::redraw(cx);
    };
    let selected = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            let root = view.read(app);
            root.commit_profiles(app)
                .active_for(&root.commit_profile_path().unwrap())
                .cloned()
        })
    };

    click(cx, "commit_profile_button");
    let headings = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| view.read(app).popover_host.read(app).hosted_menu_headers())
    };
    pump_until(cx, "default signature headers", |cx| {
        headings(cx)
            == [
                "Commit signature",
                "Default Author",
                "default@author.example",
            ]
    });
    let first_menu_id = cx.update(
        |_, app| match test_support::popover_kind(view.read(app), app) {
            Some(PopoverKind::Hosted { id, menu: true }) => id,
            menu => panic!("expected hosted menu, got {menu:?}"),
        },
    );
    click(cx, "context_menu_manage_commit_profiles");
    click(cx, "commit_profile_save");
    assert!(cx.debug_bounds("commit_profile_error").is_some());
    for (selector, value) in [
        ("commit_profile_label", "Work"),
        ("commit_profile_name", "Grace"),
        ("commit_profile_email", "grace@work.example"),
    ] {
        click(cx, selector);
        cx.simulate_input(value);
    }
    click(cx, "commit_profile_save");
    let work = selected(cx).expect("a new profile applies to this worktree");
    assert_eq!(work.name, "Grace");
    assert_eq!(work.email, "grace@work.example");
    assert!(cx.debug_bounds("commit_profile_new").is_some());

    // A second window can update this shared profile during editing.
    click(cx, "commit_profile_edit_0");
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            let path = root.commit_profile_path().unwrap();
            root.apply_commit_profile_edit(
                &path,
                crate::view::commit_profiles::CommitProfileEdit::Save {
                    id: Some(work.id.clone()),
                    label: "Work".into(),
                    name: "Grace Hopper".into(),
                    email: work.email.clone(),
                },
                cx,
            )
            .unwrap();
        })
    });
    click(cx, "commit_profile_save");
    assert!(cx.debug_bounds("commit_profile_error").is_some());
    assert_eq!(selected(cx).unwrap().name, "Grace Hopper");
    cx.simulate_keystrokes("escape");
    test_support::redraw(cx);
    assert!(
        cx.debug_bounds("extension_dialog_content").is_none(),
        "Escape closes the profile manager"
    );
    click(cx, "commit_profile_button");
    assert_eq!(
        headings(cx),
        ["Commit signature", "Grace Hopper", "grace@work.example"]
    );
    cx.update(|_, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.update_commit_signature_headers(
                first_menu_id,
                "Stale".to_owned(),
                "stale@email.example".to_owned(),
                cx,
            );
        })
    });
    assert_eq!(
        headings(cx),
        ["Commit signature", "Grace Hopper", "grace@work.example"]
    );
    // A profile changed in another window invalidates this menu's names and checkmark.
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            let path = root.commit_profile_path().unwrap();
            root.apply_commit_profile_edit(
                &path,
                crate::view::commit_profiles::CommitProfileEdit::Save {
                    id: Some(work.id.clone()),
                    label: "Office".into(),
                    name: "Grace Hopper".into(),
                    email: work.email.clone(),
                },
                cx,
            )
            .unwrap()
        })
    });
    test_support::redraw(cx);
    assert!(cx.debug_bounds("context_menu_git_default").is_none());
    click(cx, "commit_profile_button");
    assert!(cx.debug_bounds("context_menu_office").is_some());
    click(cx, "context_menu_git_default");
    assert!(selected(cx).is_none());
    click(cx, "commit_profile_button");
    click(cx, "context_menu_office");
    assert_eq!(selected(cx).unwrap().id, work.id);
}
