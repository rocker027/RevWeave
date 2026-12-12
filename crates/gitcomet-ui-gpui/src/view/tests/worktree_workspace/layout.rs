use super::*;
use crate::localization::Language;

const ACTIVE: &str = "feature/27-foldable-portrait-adaptation";

fn many_checkouts() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (temp, root, primary) = primary_repo();
    git(&primary, &["branch", "-m", "release_mobile_test_2026"]);
    git(&primary, &["worktree", "add", "-qb", ACTIVE, "../task-01"]);
    let linked = root.join("task-01");
    commit_sync_file(&linked, b"one\n");
    commit_sync_file(&linked, b"two\n");
    for n in 2..=14 {
        git(
            &linked,
            &[
                "worktree",
                "add",
                "-qb",
                &format!("feature/{n:02}-navigation-and-bounds"),
                &format!("../task-{n:02}"),
                "HEAD",
            ],
        );
    }
    commit_sync_file(&primary, b"base\n");
    std::fs::write(root.join("task-14/draft"), b"draft").unwrap();
    (temp, primary, linked)
}

fn mount_page<'a>(
    cx: &'a mut gpui::TestAppContext,
    linked: &Path,
) -> (Entity<GitCometView>, &'a mut gpui::VisualTestContext) {
    let (_store, view, cx) = open_repository_window(cx, linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_recent_commit_2", cx, &view);
    wait_for_sync_control("worktree_workspace_changes_14", cx, &view);
    assert_eq!(
        cx.update(|_, app| {
            view.read(app)
                .sidebar_pane
                .read(app)
                .worktree_workspace_counts_for_test(linked)
        }),
        Some((0, 1, 2))
    );
    (view, cx)
}

fn bounds(cx: &mut gpui::VisualTestContext, name: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn resize(cx: &mut gpui::VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(gpui::size(px(width), px(height)));
    test_support::redraw(cx);
}

fn language(cx: &mut gpui::VisualTestContext, view: &Entity<GitCometView>, locale: Language) {
    cx.update(|window, app| {
        app.set_global(locale);
        view.read(app)
            .sidebar_pane
            .clone()
            .update(app, |_, cx| cx.notify());
        window.refresh();
    });
    test_support::redraw(cx);
}

type Rect = gpui::Bounds<gpui::Pixels>;

fn assert_visible(cx: &mut gpui::VisualTestContext, name: &'static str, area: Rect) {
    let item = bounds(cx, name);
    assert!(
        item.size.height > px(0.)
            && item.size.width > px(0.)
            && item.left() >= area.left()
            && item.right() <= area.right()
            && item.top() >= area.top()
            && item.bottom() <= area.bottom(),
        "{name} {item:?} outside {area:?}"
    );
}

fn scroll_down(cx: &mut gpui::VisualTestContext, area: Rect) {
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: area.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-400.))),
        ..Default::default()
    });
    test_support::redraw(cx);
}

#[gpui::test]
fn worktree_workspace_two_columns_keep_list_actions_and_checkout_details_visible(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, _primary, linked) = many_checkouts();
    let (view, cx) = mount_page(cx, &linked);
    for locale in [Language::TraditionalChinese, Language::English] {
        language(cx, &view, locale);
        for (width, height) in [(900., 800.), (960., 1048.), (960., 780.), (1300., 900.)] {
            resize(cx, width, height);
            let list = bounds(cx, "worktree_workspace_list");
            let detail = bounds(cx, "worktree_workspace_detail");
            let search = bounds(cx, "worktree_workspace_search");
            let sync = bounds(cx, "worktree_sync_open");
            assert!(list.right() <= detail.left() && list.top() < detail.bottom());
            assert!(search.right() <= list.right() && search.bottom() <= list.top());
            assert!(sync.left() >= detail.left() && sync.top() >= detail.bottom());
            assert!(sync.bottom() <= px(height));
            for name in [
                "worktree_workspace_branch_1",
                "worktree_workspace_select_1",
                "worktree_workspace_finish_1",
                "worktree_workspace_finish_3",
            ] {
                assert_visible(cx, name, list);
            }
            for name in [
                "worktree_workspace_detail_branch",
                "worktree_workspace_detail_path",
                "worktree_workspace_detail_compare",
                "worktree_workspace_detail_changes",
                "worktree_recent_commit_2",
            ] {
                assert_visible(cx, name, detail);
            }
            if height == 1048. {
                // The old stacked page showed three complete rows at this size.
                assert_visible(cx, "worktree_workspace_finish_6", list);
            }
        }
    }
    let list = bounds(cx, "worktree_workspace_list");
    let row = bounds(cx, "worktree_workspace_row_1");
    let branch = bounds(cx, "worktree_workspace_detail_branch");
    scroll_down(cx, list);
    assert!(bounds(cx, "worktree_workspace_row_1").top() < row.top());
    assert_eq!(bounds(cx, "worktree_workspace_detail_branch"), branch);

    resize(cx, 820., 900.);
    let detail = bounds(cx, "worktree_workspace_detail");
    assert!(bounds(cx, "worktree_workspace_list").bottom() <= detail.top());
    assert_visible(cx, "worktree_workspace_detail_branch", detail);
    assert_visible(cx, "worktree_workspace_detail_path", detail);
    let row = bounds(cx, "worktree_workspace_row_1");
    let sync = bounds(cx, "worktree_sync_open");
    scroll_down(cx, detail);
    assert_visible(cx, "worktree_recent_commit_2", detail);
    assert_eq!(bounds(cx, "worktree_workspace_row_1"), row);
    assert_eq!(bounds(cx, "worktree_sync_open"), sync);
}

#[gpui::test]
fn worktree_workspace_resizing_keeps_filter_focus_selection_and_current_checkout(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = many_checkouts();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (view, cx) = mount_page(cx, &linked);
    resize(cx, 960., 1048.);
    click(cx, "worktree_workspace_select_1");
    let list = bounds(cx, "worktree_workspace_list");
    let batch = bounds(cx, "worktree_workspace_batch_finish");
    assert!(batch.top() >= list.bottom() && batch.right() <= list.right());
    click(cx, "worktree_workspace_filter_sync");
    pump_until(cx, "only worktrees behind the primary remain", |cx| {
        !shows(cx, "worktree_workspace_row_0")
    });
    click(cx, "worktree_workspace_search");
    cx.simulate_input("task-0");
    pump_until(cx, "search within behind worktrees", |cx| {
        !shows(cx, "worktree_workspace_row_0")
            && !shows(cx, "worktree_workspace_row_14")
            && shows(cx, "worktree_workspace_row_2")
    });
    cx.simulate_keystrokes("down down");
    let second = primary.with_file_name("task-02");
    for (width, percent, split) in [
        (820., 100, false),
        (960., 100, true),
        (960., 125, false),
        (1300., 125, true),
    ] {
        cx.update(|window, app| {
            crate::ui_scale::set_default(app, percent);
            crate::ui_scale::apply_to_window(window, percent);
            window.refresh();
        });
        resize(cx, width, 1048.);
        let list = bounds(cx, "worktree_workspace_list");
        let detail = bounds(cx, "worktree_workspace_detail");
        assert_eq!(
            detail.left() >= list.right(),
            split,
            "{width} at {percent}%"
        );
        assert_visible(cx, "worktree_workspace_detail_branch", detail);
        assert!(shows(cx, "worktree_workspace_batch_finish"));
        assert!(!shows(cx, "worktree_workspace_row_14"));
        assert!(!shows(cx, "worktree_workspace_row_0"));
        cx.update(|window, app| {
            let root = view.read(app);
            assert_eq!(root.active_repo().unwrap().spec.workdir, linked);
            assert_eq!(
                root.sidebar_pane.read(app).focused_workspace_path(window),
                Some(second.as_path())
            );
        });
    }
    cx.simulate_keystrokes("up up secondary-a backspace");
    pump_until(cx, "the filter still hides the primary worktree", |cx| {
        shows(cx, "worktree_workspace_row_14") && !shows(cx, "worktree_workspace_row_0")
    });
    click(cx, "worktree_workspace_clear_selection");
    assert!(!shows(cx, "worktree_workspace_batch_finish"));
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_direction", cx, &view);
    click(cx, "worktree_sync_cancel");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

/// The row is initially drawn before its Git scan has delivered the counters.
#[gpui::test]
fn worktree_workspace_finish_button_stays_put_while_status_arrives(cx: &mut gpui::TestAppContext) {
    use crate::view::panes::WorktreeWorkspaceMount;

    let (_temp, _primary, linked) = divergent_sync_fixture();
    std::fs::write(linked.join("draft"), b"draft").unwrap();
    let (_store, view, cx) = open_repository_window(cx, &linked);
    resize(cx, 960., 1048.);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_changes_1", cx, &view);
    let actions = |cx: &mut gpui::VisualTestContext| {
        [
            "worktree_workspace_menu_1",
            "worktree_workspace_select_1",
            "worktree_workspace_finish_1",
        ]
        .map(|name| bounds(cx, name))
    };
    let ready = actions(cx);
    let list = bounds(cx, "worktree_workspace_list");
    assert_visible(cx, "worktree_workspace_finish_1", list);

    // Remount and draw the loading frame before pumping background work.
    cx.update(|window, app| {
        view.read(app).sidebar_pane.clone().update(app, |pane, cx| {
            pane.set_worktree_workspace_mount(WorktreeWorkspaceMount::Hidden, cx);
            pane.set_worktree_workspace_mount(WorktreeWorkspaceMount::Main, cx);
        });
        let _ = window.draw(app);
    });
    assert!(!shows(cx, "worktree_workspace_changes_1"));
    let loading = actions(cx);
    wait_for_sync_control("worktree_workspace_changes_1", cx, &view);
    assert_eq!(actions(cx), ready);
    assert_eq!(loading, ready);
}
