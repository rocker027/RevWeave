//! The separate submodule operation is destructive even if the parent is clean.
//! These tests attach a synthetic UI snapshot to the test backend only.
use super::*;
use crate::localization::Language;
use crate::view::SubmodulePopoverKind;
use gitcomet_core::domain::{CommitId, Submodule, SubmoduleStatus};

fn module(path: &str, revision: &str) -> Submodule {
    Submodule {
        path: path.into(),
        recorded_head: CommitId(revision.repeat(40).into()),
        checked_out_head: None,
        status: SubmoduleStatus::HeadMismatch,
    }
}

fn show(cx: &mut gpui::VisualTestContext, view: &View, name: &str) {
    replace_status(cx, view, true, |repo| {
        repo.submodules = Loadable::Ready(Arc::new(vec![module(name, "a")]));
        repo.submodules_rev += 1;
    });
    open(
        cx,
        view,
        PopoverKind::submodule(
            REPO,
            SubmodulePopoverKind::RemoveConfirm { path: name.into() },
        ),
    );
}

#[gpui::test]
fn removal_review_keeps_the_warning_and_cancel_accessible(cx: &mut gpui::TestAppContext) {
    let long = format!("deps/{}nested", "deep/".repeat(90));
    let (view, cx) = status_tree_view(cx, REPO, &[&long]);
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    let before = repo_ops_rev(&view, cx, REPO);
    for lang in [Language::English, Language::TraditionalChinese] {
        cx.update(|_, app| app.set_global(lang));
        for (width, height, scale) in [(380., 340., 100), (720., 480., 200)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            set_ui_scale_percent_for_test(cx, &view, scale);
            show(cx, &view, &long);
            let cancel = cx.debug_bounds("submodule_remove_cancel").unwrap();
            let go = cx.debug_bounds("submodule_remove_go").unwrap();
            let warning = cx
                .debug_bounds("submodule_remove_warning")
                .expect("local deletion warning");
            let frame = cx.debug_bounds("app_popover").unwrap();
            assert!(frame.intersects(&warning));
            assert!(cancel.right() <= go.left() || cancel.bottom() <= go.top());
            for rect in [frame, cancel, go] {
                assert!(
                    rect.left() >= px(0.)
                        && rect.top() >= px(0.)
                        && rect.right() <= px(width)
                        && rect.bottom() <= px(height),
                    "{lang:?} {scale}%: {rect:?}"
                );
            }
            cx.simulate_keystrokes("end");
            draw_and_drain_test_window(cx);
            let warning = cx.debug_bounds("submodule_remove_warning").unwrap();
            assert!(
                warning.bottom() <= go.top(),
                "{lang:?} {scale}%: {warning:?} {go:?}"
            );
            cx.simulate_keystrokes("home enter");
            draw_and_drain_test_window(cx);
            assert!(popover_kind(cx, &view).is_some());
            click(cx, &view, "submodule_remove_cancel");
            assert!(popover_kind(cx, &view).is_none());
            assert_eq!(repo_ops_rev(&view, cx, REPO), before);
        }
    }
}

#[gpui::test]
fn removal_review_refuses_a_newly_published_submodule_head(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["deps/sm"]);
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    show(cx, &view, "deps/sm");
    replace_status(cx, &view, false, |repo| {
        repo.submodules = Loadable::Ready(Arc::new(vec![module("deps/sm", "b")]));
        repo.submodules_rev += 1;
    });
    assert_refused(cx, &view, "submodule_remove_go");
    assert!(cx.debug_bounds("submodule_remove_notice").is_some());
    cx.simulate_keystrokes("escape");
    draw_and_drain_test_window(cx);
    assert!(popover_kind(cx, &view).is_none());
}

#[gpui::test]
fn removal_review_refuses_a_reopened_repository_with_the_same_module(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = status_tree_view(cx, REPO, &["deps/sm"]);
    show(cx, &view, "deps/sm");
    replace_status(cx, &view, false, |repo| {
        let old = repo.submodules.clone();
        *repo = repo_with_unstaged(REPO, &["deps/sm"]);
        repo.submodules = old;
    });
    assert_refused(cx, &view, "submodule_remove_go");
    assert!(cx.debug_bounds("submodule_remove_notice").is_some());
}

#[gpui::test]
fn removal_review_rechecks_busy_state_and_accepts_current_module(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["deps/sm"]);
    show(cx, &view, "deps/sm");
    replace_status(cx, &view, true, |repo| repo.local_actions_in_flight = 1);
    assert_refused(cx, &view, "submodule_remove_go");
    replace_status(cx, &view, true, |repo| repo.local_actions_in_flight = 0);
    let before = repo_ops_rev(&view, cx, REPO);
    click(cx, &view, "submodule_remove_go");
    assert!(popover_kind(cx, &view).is_none());
    assert!(repo_ops_rev(&view, cx, REPO) > before);
}
