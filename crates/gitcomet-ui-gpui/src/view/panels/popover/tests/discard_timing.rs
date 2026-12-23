//! Measure an actual review without authorizing any file operation. The status
//! and submodule list are already available. Exclude fixture construction.
use super::*;
use crate::view::panels::tests::{
    TestBackend, app_state_with_repo, draw_and_drain_test_window, opening_repo_state,
    push_test_state,
};
use gitcomet_core::domain::{FileStatus, RepoStatus, RepositoryMode, Submodule, SubmoduleStatus};
use gitcomet_state::store::AppStore;
use std::time::Instant;

#[gpui::test]
#[ignore = "discard review timing probe"]
fn timing_discard_review(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(719);
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    crate::view::test_support::drain_store_worker(&view, cx);
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    for (n, count) in [(200, 0), (50_000, 0), (50_000, 64)] {
        let mut repo = opening_repo_state(repo_id, Path::new("discard-review-fixture"));
        repo.open = Loadable::Ready(());
        repo.repository_mode = Some(RepositoryMode::WorkingTree);
        let entries = Arc::new(
            (0..n)
                .map(|i| FileStatus {
                    path: format!("src/file-{i:05}").into(),
                    kind: if i >= count && i % 4 == 0 {
                        FileStatusKind::Untracked
                    } else {
                        FileStatusKind::Modified
                    },
                    conflict: None,
                })
                .collect::<Vec<_>>(),
        );
        repo.worktree_status = Loadable::Ready(Arc::clone(&entries));
        repo.status = Loadable::Ready(Arc::new(RepoStatus {
            staged: Arc::new(Vec::new()),
            unstaged: Arc::clone(&entries),
        }));
        repo.submodules = Loadable::Ready(Arc::new(
            entries[..count]
                .iter()
                .map(|entry| Submodule {
                    path: entry.path.clone(),
                    recorded_head: CommitId("a".repeat(40).into()),
                    checked_out_head: None,
                    status: SubmoduleStatus::HeadMismatch,
                })
                .collect(),
        ));
        let (paths, skipped) =
            super::super::destructive_confirms::discard_all_paths(&repo).unwrap();
        assert_eq!(skipped, count);
        assert!(paths.iter().eq(entries[count..].iter().map(|f| &f.path)));
        drop(paths);

        cx.update(|_, app| {
            view.update(app, |this, cx| {
                push_test_state(this, app_state_with_repo(repo, repo_id), cx)
            });
        });
        draw_and_drain_test_window(cx);
        let host = cx.update(|_, app| view.read(app).popover_host.clone());
        let before = crate::view::test_support::repo_ops_rev(&view, cx, repo_id);
        for sample in 0..12 {
            let start = Instant::now();
            cx.update(|window, app| {
                host.update(app, |host, cx| {
                    host.open_popover_centered(
                        PopoverKind::DiscardAllConfirm { repo_id },
                        window,
                        cx,
                    )
                });
            });
            draw_and_drain_test_window(cx);
            let open_us = start.elapsed().as_micros();
            assert!(cx.debug_bounds("discard_all_confirm_go").is_some());
            let start = Instant::now();
            cx.update(|_, app| host.update(app, |_, cx| cx.notify()));
            draw_and_drain_test_window(cx);
            let redraw_us = start.elapsed().as_micros();
            assert!(cx.debug_bounds("discard_all_confirm_cancel").is_some());
            cx.update(|window, app| {
                host.update(app, |host, cx| {
                    host.close_popover_and_restore_focus(window, cx)
                })
            });
            draw_and_drain_test_window(cx);
            assert!(!cx.update(|_, app| host.read(app).is_open()));
            eprintln!(
                "discard files={n} modules={count} sample={sample} open_us={open_us} redraw_us={redraw_us} eligible={}",
                n - count
            );
        }
        crate::view::test_support::drain_store_worker(&view, cx);
        assert_eq!(
            crate::view::test_support::repo_ops_rev(&view, cx, repo_id),
            before
        );
    }
}
