//! A real index distinguishes a skipped key from an operation that was merely
//! delayed. The test window only receives snapshots at the marked sync points.
use super::worktree_workspace::{open_repository_window, primary_repo};
use super::*;
use crate::test_support::git;
use gitcomet_core::domain::{DiffArea, DiffTarget};

#[gpui::test]
fn file_burst_stages_only_the_reviewed_file_in_a_real_index(cx: &mut gpui::TestAppContext) {
    check_index(cx, &["space", "ctrl-s"]);
}

#[gpui::test]
fn file_burst_cannot_stage_an_outlined_change_in_the_old_diff(cx: &mut gpui::TestAppContext) {
    check_index(cx, &["s"]);
}

#[gpui::test]
fn file_burst_cannot_open_line_discard_for_the_old_diff(cx: &mut gpui::TestAppContext) {
    check_index(cx, &["u"]);
}

#[gpui::test]
fn file_burst_button_round_trip_for_a_new_file_never_waits_for_a_patch(
    cx: &mut gpui::TestAppContext,
) {
    check_preview_transfer(cx, false);
}

#[gpui::test]
fn file_burst_button_round_trip_for_a_deleted_file_never_waits_for_a_patch(
    cx: &mut gpui::TestAppContext,
) {
    check_preview_transfer(cx, true);
}

fn check_preview_transfer(cx: &mut gpui::TestAppContext, deleted: bool) {
    let (_dir, _, primary) = primary_repo();
    let path = "preview.txt";
    std::fs::write(primary.join(path), b"the only side\n").unwrap();
    if deleted {
        git(&primary, &["add", path]);
        git(&primary, &["commit", "-qm", "tracked"]);
        std::fs::remove_file(primary.join(path)).unwrap();
    }
    let (store, view, cx) = open_repository_window(cx, &primary);
    install_app_shortcuts_for_test(cx, Arc::new(gitcomet_git_gix::GixBackend));
    cx.simulate_resize(gpui::size(gpui::px(1600.0), gpui::px(1000.0)));
    let target = |area| DiffTarget::working_tree(path.into(), area);
    let repo_id = store.snapshot().active_repo.unwrap();
    pump_until(cx, "the initial file list", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos[0]
            .status
            .ready()
            .is_some_and(|s| s.unstaged.len() == 1)
    });
    store.dispatch(Msg::SelectDiff {
        repo_id,
        target: target(DiffArea::Unstaged),
    });
    let ready = |cx: &mut gpui::VisualTestContext, area: DiffArea| {
        pump_until(cx, "a one-sided preview without a patch", |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| {
                let pane = view.read(app).diff_renderer.read(app);
                let repo = pane.active_repo().unwrap();
                let diff = &repo.diff_state;
                repo.local_actions_in_flight == 0
                    && diff.diff_target == Some(target(area))
                    && diff.one_sided_side.is_some()
                    && matches!(diff.diff, Loadable::NotLoaded)
                    && diff.diff_preview_text_file.ready().is_some()
            })
        });
        cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            assert!(
                pane.stage_file_transfer.is_none(),
                "a ready {area:?} preview must allow the next action"
            );
        });
    };
    ready(cx, DiffArea::Unstaged);
    for area in [DiffArea::Staged, DiffArea::Unstaged] {
        let button = cx.debug_bounds("diff_bar_stage").expect("file button");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        ready(cx, area);
        let indexed = git(&primary, &["diff", "--cached", "--name-only"]);
        if area == DiffArea::Staged {
            assert_eq!(indexed, b"preview.txt\n");
        } else {
            assert!(indexed.is_empty());
        }
        assert_eq!(primary.join(path).exists(), !deleted);
    }
}

#[gpui::test]
fn file_burst_stage_then_next_moves_past_the_automatic_target(cx: &mut gpui::TestAppContext) {
    check_advance(cx, &["f4"], Some("c.txt"));
}

#[gpui::test]
fn file_burst_stage_then_discard_does_not_offer_the_previous_file(cx: &mut gpui::TestAppContext) {
    check_advance(cx, &["ctrl-u"], Some("b.txt"));
}

#[gpui::test]
fn file_burst_stage_then_line_discard_skips_the_old_outline(cx: &mut gpui::TestAppContext) {
    check_advance(cx, &["u"], Some("b.txt"));
}

#[gpui::test]
fn file_burst_stage_then_line_stage_submits_exactly_one_action(cx: &mut gpui::TestAppContext) {
    check_advance(cx, &["s"], Some("b.txt"));
}

#[gpui::test]
fn file_burst_staging_the_only_file_closes_it_before_discard(cx: &mut gpui::TestAppContext) {
    check_advance(cx, &["ctrl-u"], None);
}

fn check_advance(cx: &mut gpui::TestAppContext, keys: &[&str], expected: Option<&str>) {
    let paths: &[&str] = if expected.is_some() {
        &FILES
    } else {
        &FILES[..1]
    };
    run_burst(cx, paths, Start::File, keys, expected);
}

fn check_index(cx: &mut gpui::TestAppContext, actions: &[&str]) {
    run_burst(cx, &FILES, Start::Browse, actions, Some("c.txt"));
}

#[gpui::test]
fn file_burst_stage_one_change_then_space_never_expands_to_the_whole_file(
    cx: &mut gpui::TestAppContext,
) {
    check_part(cx, "space");
}

#[gpui::test]
fn file_burst_stage_one_change_then_discard_never_asks_about_the_old_change(
    cx: &mut gpui::TestAppContext,
) {
    check_part(cx, "u");
}

#[gpui::test]
fn file_burst_stage_one_change_twice_does_not_apply_the_same_patch_again(
    cx: &mut gpui::TestAppContext,
) {
    check_part(cx, "s");
}

fn check_part(cx: &mut gpui::TestAppContext, key: &str) {
    run_burst(cx, &FILES, Start::Part, &[key], Some("a.txt"));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Browse,
    File,
    Part,
}

const TWO_HUNKS_BASE: &str = "original\n2\n3\n4\n5\n6\n7\n8\n9\nlast\n";
const TWO_HUNKS_EDITED: &str = "review a.txt\n2\n3\n4\n5\n6\n7\n8\n9\nother change\n";
const FIRST_HUNK_ONLY: &str = "review a.txt\n2\n3\n4\n5\n6\n7\n8\n9\nlast\n";

const FILES: [&str; 4] = ["a.txt", "b.txt", "c.txt", "d.txt"];

#[gpui::test]
fn file_burst_rejected_hunk_can_be_retried_when_git_returns(cx: &mut gpui::TestAppContext) {
    retry_after_refusal(cx, "s");
}

#[gpui::test]
fn file_burst_rejected_file_can_be_retried_when_git_returns(cx: &mut gpui::TestAppContext) {
    retry_after_refusal(cx, "space");
}

fn retry_after_refusal(cx: &mut gpui::TestAppContext, key: &str) {
    let (_dir, _, primary) = primary_repo();
    let name = "a.txt";
    std::fs::write(primary.join(name), TWO_HUNKS_BASE).unwrap();
    git(&primary, &["add", name]);
    git(&primary, &["commit", "-qm", "baseline"]);
    std::fs::write(primary.join(name), TWO_HUNKS_EDITED).unwrap();
    let (store, view, cx) = open_repository_window(cx, &primary);
    install_app_shortcuts_for_test(cx, Arc::new(gitcomet_git_gix::GixBackend));
    let _cache = enable_stable_cached_views_for_test();
    let target = DiffTarget::working_tree(name.into(), DiffArea::Unstaged);
    let repo_id = store.snapshot().active_repo.unwrap();
    store.dispatch(Msg::SelectDiff {
        repo_id,
        target: target.clone(),
    });
    pump_until(cx, "ready to stage the first change", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            let repo = view
                .read(app)
                .diff_renderer
                .read(app)
                .active_repo()
                .unwrap();
            repo.status.ready().is_some_and(|s| s.unstaged.len() == 1)
                && repo.diff_state.diff_target.as_ref() == Some(&target)
                && repo.diff_state.diff.ready().is_some_and(|patch| {
                    patch
                        .lines
                        .iter()
                        .any(|line| line.text.contains("review a.txt"))
                })
                && repo.diff_state.diff_file.ready().is_some()
                && !repo.diff_state.diff_reload_in_flight
        })
    });
    focus_first_change(&view, cx);

    // No snapshot reaches the window while the worker loses and recovers Git.
    store.dispatch(Msg::SetGitRuntimeState(unavailable_git_runtime_state()));
    test_support::drain_store_worker(&view, cx);
    assert!(!store.snapshot().git_runtime.is_available());
    assert!(cx.update(|_, app| view.read(app).state.git_runtime.is_available()));
    let diagnostics = store.snapshot().repos[0].feedback.diagnostics_seq;
    cx.simulate_keystrokes(key);
    test_support::drain_store_worker(&view, cx);
    wait_until("refusal settled", || {
        store.snapshot().repos[0].local_actions_in_flight == 0
    });
    test_support::drain_store_worker(&view, cx);
    let refused = store.snapshot();
    let repo = &refused.repos[0];
    assert_eq!(
        repo.feedback.diagnostics_seq,
        diagnostics + 1,
        "one reason for {key}"
    );
    assert!(
        repo.status.ready().is_some(),
        "a refusal must keep the list"
    );
    assert!(
        repo.diff_state.diff.ready().is_some(),
        "a refusal must keep the patch"
    );
    assert!(!repo.diff_state.diff_reload_in_flight);
    assert!(
        git(&primary, &["diff", "--cached", "--name-only"]).is_empty(),
        "a stale window must not apply {key} while Git is unavailable"
    );
    store.dispatch(Msg::SetGitRuntimeState(available_git_runtime_state()));
    test_support::drain_store_worker(&view, cx);
    sync_view_snapshot(cx, &view);
    assert_eq!(
        store.snapshot().repos[0].diff_state.diff_target.as_ref(),
        Some(&target)
    );
    assert!(git(&primary, &["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(
        std::fs::read(primary.join(name)).unwrap(),
        TWO_HUNKS_EDITED.as_bytes()
    );
    // Retry in place without navigating away or clearing the selection.
    let before = test_support::repo_ops_rev(&view, cx, repo_id);
    cx.simulate_keystrokes(key);
    test_support::drain_store_worker(&view, cx);
    wait_until("retry settled", || {
        store.snapshot().repos[0].local_actions_in_flight == 0
    });
    let indexed = git(&primary, &["show", ":a.txt"]);
    let expected = if key == "s" {
        FIRST_HUNK_ONLY
    } else {
        TWO_HUNKS_EDITED
    };
    assert_eq!(
        String::from_utf8(indexed).unwrap(),
        expected,
        "retrying {key} on the same file"
    );
    assert_eq!(test_support::repo_ops_rev(&view, cx, repo_id), before + 2);
}

fn focus_first_change(view: &gpui::Entity<GitCometView>, cx: &mut gpui::VisualTestContext) {
    cx.update(|window, app| {
        let handle = view
            .read(app)
            .diff_renderer
            .read(app)
            .diff_panel_focus_handle
            .clone();
        window.focus(&handle, app);
    });
    test_support::redraw(cx);

    pump_until(cx, "A's first change", |cx| {
        cx.update(|_, app| {
            view.read(app)
                .diff_renderer
                .clone()
                .update(app, |renderer, cx| {
                    let Some(&first) = renderer.diff_nav_entries().first() else {
                        return false;
                    };
                    renderer.focus_review_change(first);
                    cx.notify();
                    renderer.live_focused_change_block().is_some()
                })
        })
    });
}

fn run_burst(
    cx: &mut gpui::TestAppContext,
    paths: &[&str],
    start: Start,
    actions: &[&str],
    expected: Option<&str>,
) {
    let (_dir, _, primary) = primary_repo();
    let (initial_keys, staged): (&[&str], &[u8]) = match start {
        Start::Browse => (&["f4", "f4"], b""),
        Start::File => (&["space"], b"a.txt\n"),
        Start::Part => (&["s"], b"a.txt\n"),
    };
    for path in paths {
        std::fs::write(primary.join(path), "original\n").unwrap();
    }
    if start == Start::Part {
        std::fs::write(primary.join("a.txt"), TWO_HUNKS_BASE).unwrap();
    }
    git(&primary, &["add", "."]);
    git(&primary, &["commit", "-qm", "baseline"]);
    for path in paths {
        std::fs::write(primary.join(path), format!("review {path}\n")).unwrap();
    }

    if start == Start::Part {
        std::fs::write(primary.join("a.txt"), TWO_HUNKS_EDITED).unwrap();
    }
    let (store, view, cx) = open_repository_window(cx, &primary);
    install_app_shortcuts_for_test(cx, Arc::new(gitcomet_git_gix::GixBackend));
    let _cache = enable_stable_cached_views_for_test();
    let target = |path: &str| DiffTarget::working_tree(path.into(), DiffArea::Unstaged);
    let repo_id = store.snapshot().active_repo.unwrap();
    let ready = |cx: &mut gpui::VisualTestContext, path: &str, staged: usize| {
        let partial = start == Start::Part && path == "a.txt" && staged == 1;
        let marker = if partial { "other change" } else { path };
        pump_until(cx, "the requested file and its status", |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| {
                let renderer = view.read(app).diff_renderer.read(app);
                let repo = renderer.active_repo().unwrap();
                let diff = &repo.diff_state;
                repo.status.ready().is_some_and(|s| {
                    s.staged.len() == staged
                        && s.unstaged.len() == paths.len() - staged + usize::from(partial)
                }) && repo.local_actions_in_flight == 0
                    && diff.diff_target == Some(target(path))
                    && diff.diff_file.ready().is_some()
                    && !diff.diff_reload_in_flight
                    && diff.diff.ready().is_some_and(|patch| {
                        patch.lines.iter().any(|line| line.text.contains(marker))
                    })
            })
        });
    };
    store.dispatch(Msg::SelectDiff {
        repo_id,
        target: target("a.txt"),
    });
    ready(cx, "a.txt", 0);
    focus_first_change(&view, cx);
    let initial_ops = test_support::repo_ops_rev(&view, cx, repo_id);
    for &key in initial_keys.iter().chain(actions) {
        cx.simulate_keystrokes(key);
        test_support::drain_store_worker(&view, cx);
        let popup = cx.update(|_, app| test_support::popover_kind(view.read(app), app));
        assert!(popup.is_none(), "unexpected dialog after {key}: {popup:?}");
    }
    wait_until("the index after the rapid keys", || {
        store.snapshot().repos[0].local_actions_in_flight == 0
    });
    let indexed = git(&primary, &["diff", "--cached", "--name-only"]);
    assert_eq!(indexed, staged, "index after rapid keys");
    if start == Start::Part {
        let content = git(&primary, &["show", ":a.txt"]);
        assert_eq!(String::from_utf8(content).unwrap(), FIRST_HUNK_ONLY);
    }
    assert_eq!(
        store.snapshot().repos[0].diff_state.diff_target,
        expected.map(target)
    );
    let operation_count = u64::from(!staged.is_empty());
    assert_eq!(
        test_support::repo_ops_rev(&view, cx, repo_id),
        initial_ops + 2 * operation_count
    );
    cx.update(|_, app| {
        let renderer = view.read(app).diff_renderer.read(app);
        assert_eq!(
            renderer.active_repo().unwrap().diff_state.diff_target,
            Some(target("a.txt"))
        );
    });
    // A completed switch never replays a key that was skipped.
    if !staged.is_empty() {
        match expected {
            Some(path) => ready(cx, path, 1),
            None => pump_until(cx, "the last file leaving the list", |cx| {
                sync_view_snapshot(cx, &view);
                cx.update(|_, app| {
                    let repo = view
                        .read(app)
                        .diff_renderer
                        .read(app)
                        .active_repo()
                        .unwrap();
                    repo.diff_state.diff_target.is_none()
                        && repo
                            .status
                            .ready()
                            .is_some_and(|s| s.staged.len() == 1 && s.unstaged.is_empty())
                })
            }),
        }
        test_support::drain_store_worker(&view, cx);
        assert_eq!(git(&primary, &["diff", "--cached", "--name-only"]), staged);
        assert_eq!(
            test_support::repo_ops_rev(&view, cx, repo_id),
            initial_ops + 2
        );
        if start == Start::Part {
            assert_eq!(
                git(&primary, &["show", ":a.txt"]),
                FIRST_HUNK_ONLY.as_bytes()
            );
            // Once the new patch is visible a fresh Space can stage the rest.
            cx.simulate_keystrokes("space");
            ready(cx, "b.txt", 1);
            assert_eq!(
                git(&primary, &["show", ":a.txt"]),
                TWO_HUNKS_EDITED.as_bytes()
            );
        }
        return;
    }
    ready(cx, "c.txt", 0);
    test_support::drain_store_worker(&view, cx);
    assert!(git(&primary, &["diff", "--cached", "--name-only"]).is_empty());
    cx.simulate_keystrokes("space");
    ready(cx, "d.txt", 1);
    assert_eq!(
        git(&primary, &["diff", "--cached", "--name-only"]),
        b"c.txt\n"
    );
    assert_eq!(
        git(&primary, &["diff", "--name-only"]),
        b"a.txt\nb.txt\nd.txt\n"
    );
}
