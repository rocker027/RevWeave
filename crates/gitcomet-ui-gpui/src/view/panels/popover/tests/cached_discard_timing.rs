//! Include the stable pane caches used outside tests. Single-file reviews and
//! reviews of every path have different costs, even with the same status list.
use super::*;
use crate::view::panels::tests::{
    TestBackend, app_state_with_repo, draw_and_drain_test_window, opening_repo_state,
    push_test_state,
};
use crate::view::test_support::{drain_store_worker, repo_ops_rev};
use gitcomet_core::domain::{FileStatus, RepoStatus, RepositoryMode, Submodule, SubmoduleStatus};
use gitcomet_state::store::AppStore;
use std::time::Instant;

#[gpui::test]
#[ignore = "cached discard review timing probe"]
fn timing_cached_discard_review(cx: &mut gpui::TestAppContext) {
    let _guard = crate::view::enable_stable_cached_views_for_test();
    let repo_id = RepoId(719);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    store.disable_repo_monitors_for_test();
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    drain_store_worker(&view, cx);
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    let host = cx.update(|_, app| view.read(app).popover_host.clone());

    for (n, modules) in [(1, 0), (200, 0), (50_000, 64)] {
        let mut repo = opening_repo_state(repo_id, Path::new("cached-discard-review-fixture"));
        repo.open = Loadable::Ready(());
        repo.repository_mode = Some(RepositoryMode::WorkingTree);
        let files = Arc::new(
            (0..n)
                .map(|i| FileStatus {
                    path: format!("src/file-{i:05}").into(),
                    kind: if i >= modules && i % 4 == 1 {
                        FileStatusKind::Untracked
                    } else {
                        FileStatusKind::Modified
                    },
                    conflict: None,
                })
                .collect::<Vec<_>>(),
        );
        repo.worktree_status = Loadable::Ready(Arc::clone(&files));
        repo.staged_status = Loadable::Ready(Arc::new(Vec::new()));
        repo.status = Loadable::Ready(Arc::new(RepoStatus {
            staged: Arc::new(Vec::new()),
            unstaged: Arc::clone(&files),
        }));
        repo.submodules = Loadable::Ready(Arc::new(
            files[..modules]
                .iter()
                .map(|f| Submodule {
                    path: f.path.clone(),
                    recorded_head: CommitId("a".repeat(40).into()),
                    checked_out_head: None,
                    status: SubmoduleStatus::HeadMismatch,
                })
                .collect(),
        ));
        let (paths, skipped) =
            super::super::destructive_confirms::discard_all_paths(&repo).unwrap();
        assert_eq!(skipped, modules);
        assert!(paths.iter().eq(files[modules..].iter().map(|f| &f.path)));
        let path = paths.last().unwrap().clone();
        drop(paths);
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                push_test_state(this, app_state_with_repo(repo, repo_id), cx)
            });
        });
        draw_and_drain_test_window(cx);
        let before = repo_ops_rev(&view, cx, repo_id);
        for all in [false, true] {
            if all && n == 1 {
                continue;
            }
            let (kind, go, cancel, eligible) = if all {
                (
                    "all",
                    "discard_all_confirm_go",
                    "discard_all_confirm_cancel",
                    n - modules,
                )
            } else {
                ("file", "discard_changes_go", "discard_changes_cancel", 1)
            };
            for sample in 0..12 {
                let request = if all {
                    PopoverKind::DiscardAllConfirm { repo_id }
                } else {
                    PopoverKind::DiscardChangesConfirm {
                        repo_id,
                        area: DiffArea::Unstaged,
                        path: Some(path.clone()),
                    }
                };
                let start = Instant::now();
                cx.update(|window, app| {
                    host.update(app, |host, cx| {
                        host.open_popover_centered(request, window, cx)
                    });
                });
                draw_and_drain_test_window(cx);
                let open_us = start.elapsed().as_micros();
                assert!(cx.debug_bounds(go).is_some());
                let start = Instant::now();
                cx.update(|_, app| host.update(app, |_, cx| cx.notify()));
                draw_and_drain_test_window(cx);
                let redraw_us = start.elapsed().as_micros();
                assert!(cx.debug_bounds(cancel).is_some());
                cx.update(|window, app| {
                    host.update(app, |host, cx| {
                        host.close_popover_and_restore_focus(window, cx)
                    })
                });
                draw_and_drain_test_window(cx);
                assert!(!cx.update(|_, app| host.read(app).is_open()));
                eprintln!(
                    "cached_discard kind={kind} files={n} modules={modules} sample={sample} open_us={open_us} redraw_us={redraw_us} eligible={eligible}"
                );
            }
        }
        drain_store_worker(&view, cx);
        assert_eq!(repo_ops_rev(&view, cx, repo_id), before);
    }
}
