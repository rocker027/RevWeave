use super::*;

#[gpui::test]
fn branch_delete_unmerged_opt_in_resets_after_cancel_and_reopen(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let kind = PopoverKind::BranchDeleteConfirm {
        repo_id: RepoId(1),
        local: Some("feature".into()),
        remote: Some(("origin".into(), "published".into())),
        expected_local: Some(CommitId("a".repeat(40).into())),
        expected_remote: Some(CommitId("b".repeat(40).into())),
    };
    let open = |kind: PopoverKind, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, app| {
            view.update(app, |this, cx| {
                this.popover_host.update(cx, |host, cx| {
                    host.open_popover_at(kind, point(px(120.0), px(72.0)), window, cx);
                });
            });
            let _ = window.draw(app);
        });
    };
    let selected = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_window, app| {
            view.read(app)
                .popover_host
                .read(app)
                .branch_delete_include_unmerged
        })
    };
    let click = |selector: &'static str, cx: &mut gpui::VisualTestContext| {
        let center = cx.debug_bounds(selector).expect("visible control").center();
        cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
        cx.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(center, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.run_until_parked();
    };
    open(kind.clone(), cx);
    assert!(!selected(cx));
    click("branch_delete_include_unmerged", cx);
    assert!(selected(cx));
    click("branch_delete_cancel", cx);
    open(kind, cx);
    assert!(!selected(cx));
    click("branch_delete_include_unmerged", cx);
    assert!(selected(cx));
    click("branch_delete_cancel", cx);
    open(
        PopoverKind::BranchDeleteConfirm {
            repo_id: RepoId(1),
            local: Some("other".into()),
            remote: None,
            expected_local: None,
            expected_remote: None,
        },
        cx,
    );
    assert!(!selected(cx));
    assert!(cx.debug_bounds("branch_delete_include_unmerged").is_none());
}
