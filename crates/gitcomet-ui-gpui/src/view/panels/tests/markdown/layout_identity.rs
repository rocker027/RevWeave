use super::*;
use gitcomet_state::model::{Loadable, RepoId};

fn show_readme(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::super::GitCometView>,
    repo_id: RepoId,
    directory: &Path,
    title: &str,
) {
    std::fs::write(directory.join("README.md"), format!("# {title}\n")).unwrap();
    let mut repo = opening_repo_state(repo_id, directory);
    let lifetime = repo.lifetime_id();
    set_test_file_status(
        &mut repo,
        "README.md",
        gitcomet_core::domain::FileStatusKind::Untracked,
        gitcomet_core::domain::DiffArea::Unstaged,
    );
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            this.diff_renderer.update(cx, |pane, cx| {
                pane.rendered_preview_modes
                    .set(RenderedPreviewKind::Markdown, RenderedPreviewMode::Rendered);
                cx.notify();
            });
            push_test_state(this, app_state_with_repo(repo, repo_id), cx);
        });
    });
    wait_for_main_pane_condition(
        cx,
        view,
        "rendered README in the current checkout",
        |pane| {
            pane.active_repo()
                .is_some_and(|r| r.lifetime_id() == lifetime)
                && matches!(pane.worktree_markdown.document, Loadable::Ready(_))
        },
        |pane| {
            (
                pane.active_repo_id(),
                pane.worktree_markdown.path.clone(),
                pane.worktree_preview.clone(),
            )
        },
    );
    draw_frames(cx, 2);
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert_eq!(
            pane.worktree_markdown.path,
            Some(directory.join("README.md"))
        );
        let Loadable::Ready(doc) = &pane.worktree_markdown.document else {
            panic!("missing document")
        };
        assert_eq!(doc.rows[0].text.as_ref(), title);
        assert!(pane.diff_text_anchor.is_none() && pane.diff_text_head.is_none());
    });
}

fn switch_readme(cx: &mut gpui::TestAppContext, reopen: bool) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    show_readme(cx, &view, RepoId(19814), first.path(), "Alpha");
    cx.update(|window, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.select_all_diff_text(window, cx);
                assert_ne!(pane.diff_text_anchor, pane.diff_text_head);
            });
    });
    if reopen {
        show_readme(cx, &view, RepoId(19814), first.path(), "Bravo");
    } else {
        show_readme(cx, &view, RepoId(19815), second.path(), "Bravo");
    }
}

#[gpui::test]
fn switching_repositories_forgets_the_previous_readme_selection(cx: &mut gpui::TestAppContext) {
    switch_readme(cx, false);
}

#[gpui::test]
fn a_reopened_repository_reads_the_same_path_again(cx: &mut gpui::TestAppContext) {
    switch_readme(cx, true);
}

#[gpui::test]
fn an_older_read_must_not_overwrite_newer_content_for_the_same_path(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let tmp = tempfile::tempdir().unwrap();
    show_readme(cx, &view, RepoId(19814), tmp.path(), "Alpha");
    let path = tmp.path().join("README.md");
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.worktree_preview = Loadable::NotLoaded;
                pane.ensure_worktree_preview_loaded(path.clone(), path.clone(), cx);
                assert!(matches!(pane.worktree_preview, Loadable::Loading));
                // Install a later revision before allowing the queued disk read to run.
                pane.set_worktree_preview_ready_rows(path.clone(), &["# Bravo".into()], 8, cx);
                assert!(pane.worktree_preview_decode_key.is_some());
                cx.notify();
            });
    });
    draw_frames(cx, 5);
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        let Loadable::Ready(doc) = &pane.worktree_markdown.document else {
            panic!("missing document")
        };
        assert_eq!(doc.rows[0].text.as_ref(), "Bravo");
    });
}

#[gpui::test]
fn a_second_disk_reload_supersedes_an_unfinished_read_of_the_same_file(
    cx: &mut gpui::TestAppContext,
) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("README.md");
    show_readme(cx, &view, RepoId(19814), tmp.path(), "Alpha");
    cx.update(|_, app| {
        view.read(app)
            .diff_renderer
            .clone()
            .update(app, |pane, cx| {
                pane.reload_worktree_preview_keeping_scroll(cx);
                pane.ensure_worktree_preview_loaded(path.clone(), path.clone(), cx);
                let first = pane.worktree_preview_content_rev;
                // An ordinary rerender must leave the existing read alone.
                pane.ensure_worktree_preview_loaded(path.clone(), path.clone(), cx);
                assert_eq!(pane.worktree_preview_content_rev, first);
                // A disk notice requesting a fresh read must retire its callback
                // even before the next read has had a chance to start.
                pane.reload_worktree_preview_keeping_scroll(cx);
                assert_ne!(pane.worktree_preview_content_rev, first);
                pane.ensure_worktree_preview_loaded(path.clone(), path.clone(), cx);
                assert!(matches!(pane.worktree_preview, Loadable::Loading));
            });
    });
    draw_frames(cx, 5);
    cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        assert!(matches!(pane.worktree_preview, Loadable::Ready(_)));
        assert_eq!(pane.worktree_preview_text.as_ref(), "# Alpha\n");
    });
}

#[gpui::test]
fn closing_the_last_preview_releases_the_document(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let tmp = tempfile::tempdir().unwrap();
    show_readme(cx, &view, RepoId(19814), tmp.path(), "Alpha");
    let document = cx.update(|_, app| {
        let pane = view.read(app).diff_renderer.read(app);
        let Loadable::Ready(doc) = &pane.worktree_markdown.document else {
            panic!("missing document")
        };
        Arc::downgrade(doc)
    });
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            push_test_state(this, Arc::new(AppState::test_default()), cx);
        });
    });
    draw_frames(cx, 3);
    assert_eq!(document.strong_count(), 0);
}

#[gpui::test]
fn a_new_opening_does_not_reuse_the_last_markdown_diff(cx: &mut gpui::TestAppContext) {
    gitcomet_ui_kit::test_support::use_real_text_backend(cx);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::super::GitCometView::new(store, events, None, window, cx)
    });
    let tmp = tempfile::tempdir().unwrap();
    let mut last = None;
    for title in ["Alpha", "Bravo"] {
        seed_file_diff_state(
            cx,
            &view,
            RepoId(19814),
            tmp.path(),
            Path::new("README.md"),
            "# Base\n",
            &format!("# {title}\n"),
        );
        wait_for_main_pane_condition(
            cx,
            &view,
            "rendered markdown diff in the current checkout",
            |pane| {
                pane.active_repo()
                    .is_some_and(|repo| Some(repo.lifetime_id()) != last)
                    && matches!(pane.diff_markdown.preview, Loadable::Ready(_))
            },
            |pane| (pane.active_repo_id(), pane.diff_markdown.cache_rev),
        );
        last = cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            let Loadable::Ready(diff) = &pane.diff_markdown.preview else {
                panic!("missing markdown diff")
            };
            row_ix_with_text(&diff.new, title);
            pane.active_repo().map(|repo| repo.lifetime_id())
        });
    }
}
