//! Keep completions out of the current turn so the execution order is deterministic.
use super::*;
use crate::view::panes::diff::input::DiffPaneInput;
use gitcomet_core::diff_engine::DiffEngine;
use gitcomet_core::domain::{DiffArea, FileDiffText, FileStatusKind};
use gitcomet_state::model::{Loadable, RepoId, RepoState};

fn with_text(opened: &RepoState, text: &str, frame: u64) -> Arc<AppState> {
    at_revision(opened, text, frame, 1)
}

fn at_revision(opened: &RepoState, text: &str, frame: u64, revision: u64) -> Arc<AppState> {
    let mut repo = opened.clone();
    let path = std::path::PathBuf::from("inflight.txt");
    set_test_file_status(
        &mut repo,
        &path,
        FileStatusKind::Modified,
        DiffArea::Unstaged,
    );
    repo.diff_state.diff_file_rev = revision;
    repo.diff_state.diff_state_rev = frame;
    repo.diff_state.diff_file = Loadable::Ready(Some(Arc::new(FileDiffText::new(
        path,
        Some("before\n".into()),
        Some(text.into()),
    ))));
    app_state_with_repo(repo, opened.id)
}

fn fixture(
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::Entity<GitCometView>,
    &mut gpui::VisualTestContext,
    RepoState,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let repo = opening_repo_state(RepoId(841), Path::new("pending-file-diff"));
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            push_test_state(this, with_text(&repo, "initial\n", 1), cx)
        })
    });
    wait_for_main_pane_condition(
        cx,
        &view,
        "initial rows",
        |pane| {
            pane.file_diff_cache_inflight.is_none()
                && pane.file_diff_new_text.as_ref() == "initial\n"
        },
        |pane| {
            format!(
                "file={:?}, pending={:?}",
                pane.file_diff_cache_path, pane.file_diff_cache_inflight
            )
        },
    );
    (view, cx, repo)
}

#[gpui::test]
fn file_diff_inflight_does_not_restart_for_identical_frames(cx: &mut gpui::TestAppContext) {
    let (view, cx, _) = fixture(cx);
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.clear_file_diff_cache();
                let before = pane.file_diff_cache_seq;
                for _ in 0..20 {
                    pane.ensure_file_diff_cache(cx);
                }
                assert_eq!(
                    pane.file_diff_cache_seq - before,
                    1,
                    "started builds for twenty identical requests"
                );
                assert!(pane.file_diff_cache_inflight.is_some());
                assert!(
                    pane.file_diff_cache_path.is_none(),
                    "do not publish the requested path as if its results were ready"
                );
            })
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert_eq!(pane.file_diff_new_text.as_ref(), "initial\n");
        assert!(pane.file_diff_cache_inflight.is_none());
    });
}

#[gpui::test]
fn file_diff_inflight_cannot_replace_rows_after_content_returns_to_the_original(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx, repo) = fixture(cx);
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.apply_input(
                    DiffPaneInput::selected(with_text(&repo, "temporary\n", 2)),
                    cx,
                );
                let pending = pane
                    .file_diff_cache_inflight
                    .as_ref()
                    .map(|job| job.seq)
                    .expect("new contents start a build");
                pane.apply_input(
                    DiffPaneInput::selected(with_text(&repo, "initial\n", 3)),
                    cx,
                );
                assert_ne!(
                    pane.file_diff_cache_inflight.as_ref().map(|job| job.seq),
                    Some(pending),
                    "the unwanted result may no longer land"
                );
            })
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert_eq!(pane.file_diff_new_text.as_ref(), "initial\n");
        assert!(pane.file_diff_cache_inflight.is_none());
    });
}

#[gpui::test]
fn file_diff_inflight_replaces_a_request_for_different_content_even_at_the_same_revision(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx, repo) = fixture(cx);
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.apply_input(
                    DiffPaneInput::selected(with_text(&repo, "temporary\n", 2)),
                    cx,
                );
                let first = pane
                    .file_diff_cache_inflight
                    .as_ref()
                    .map(|job| job.seq)
                    .expect("new contents start a build");
                pane.apply_input(DiffPaneInput::selected(with_text(&repo, "newest\n", 3)), cx);
                assert!(
                    pane.file_diff_cache_inflight
                        .as_ref()
                        .is_some_and(|last| last.seq != first)
                );
            })
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert_eq!(pane.file_diff_new_text.as_ref(), "newest\n");
        assert!(pane.file_diff_cache_inflight.is_none());
    });
}

#[gpui::test]
fn file_diff_inflight_retires_cancelled_and_superseded_jobs(cx: &mut gpui::TestAppContext) {
    let (view, cx, repo) = fixture(cx);
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                let first = pane.file_diff_cache_seq;
                for revision in [2, 3] {
                    pane.apply_input(
                        DiffPaneInput::selected(at_revision(
                            &repo,
                            "changed\n",
                            revision,
                            revision,
                        )),
                        cx,
                    );
                    pane.ensure_file_diff_cache(cx);
                    assert_eq!(pane.file_diff_cache_seq, first + revision - 1);
                }
                // A cancelled job with identical inputs cannot satisfy another request.
                pane.file_diff_cancellation.cancel();
                pane.ensure_file_diff_cache(cx);
                assert_eq!(pane.file_diff_cache_seq, first + 3);
                let old_token = pane.file_diff_cancellation.clone();
                pane.set_diff_whitespace_mode(pane.diff_whitespace_mode.toggled(), cx);
                pane.ensure_file_diff_cache(cx);
                assert!(old_token.is_cancelled());
                assert_eq!(pane.file_diff_cache_seq, first + 4);
                let old_token = pane.file_diff_cancellation.clone();
                pane.set_diff_engine_override(Some(DiffEngine::Difftastic), cx);
                pane.ensure_file_diff_cache(cx);
                assert!(old_token.is_cancelled());
                assert_eq!(pane.file_diff_cache_seq, first + 5);
                pane.set_diff_engine_override(Some(DiffEngine::LineByLine), cx);
                pane.ensure_file_diff_cache(cx);
                assert_eq!(pane.file_diff_cache_seq, first + 6);
            });
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert!(pane.file_diff_cache_inflight.is_none());
        assert_eq!(pane.file_diff_cache_rev, 3);
        assert_eq!(pane.file_diff_cache_engine, DiffEngine::LineByLine);
        assert_eq!(
            pane.file_diff_cache_whitespace_mode,
            pane.diff_whitespace_mode
        );
        assert_eq!(pane.file_diff_new_text.as_ref(), "changed\n");
    });
}

#[gpui::test]
fn file_diff_inflight_releases_a_completed_job_even_if_its_result_is_stale(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx, _) = fixture(cx);
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.clear_file_diff_cache();
                pane.ensure_file_diff_cache(cx);
                assert!(pane.file_diff_cache_inflight.is_some());
                // Simulate the engine setting reaching this pane just before
                // completion, without a replacement job having been issued yet.
                pane.diff_engine_default = DiffEngine::Difftastic;
            });
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                assert!(pane.file_diff_cache_inflight.is_none());
                assert!(pane.file_diff_cache_path.is_none());
                pane.diff_engine_default = DiffEngine::LineByLine;
                let before = pane.file_diff_cache_seq;
                pane.ensure_file_diff_cache(cx);
                assert_eq!(pane.file_diff_cache_seq, before + 1);
            });
    });
    cx.run_until_parked();
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert!(pane.file_diff_cache_inflight.is_none());
        assert_eq!(pane.file_diff_new_text.as_ref(), "initial\n");
    });
}
