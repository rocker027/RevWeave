use super::worktree_workspace::{divergent_sync_fixture, open_repository_window};
use super::*;
use crate::test_support::git;
use crate::view::{incremental_review::Filter, repository_views::MainSlot, rows::FileListId};
use gitcomet_state::browser_action::BrowserAction;

#[gpui::test]
fn directed_browser_resolves_against_the_requested_checkout_and_discards_old_clicks(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let rev = |name: &str| {
        String::from_utf8(git(&linked, &["rev-parse", name]))
            .unwrap()
            .trim()
            .to_owned()
    };
    let tip = rev("HEAD");
    let main = rev("main");
    let blob = rev("HEAD:shared.txt");
    let refs = git(&primary, &["show-ref"]);
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let request = |cx: &mut gpui::VisualTestContext, action| {
        cx.update(|_, app| {
            view.update(app, |root, cx| {
                assert!(root.prepare_browser_action(&linked, Some(action), cx));
                root.activate_or_open_repo_path(linked.clone(), cx);
            })
        });
    };

    for (pending, expected) in [(true, Filter::Pending), (false, Filter::All)] {
        request(
            cx,
            BrowserAction::Compare {
                from: "main".into(),
                to: "HEAD".into(),
                pending,
            },
        );
        pump_until(
            cx,
            "comparison opened with the requested filter in the linked checkout",
            |cx| {
                sync_view_snapshot(cx, &view);
                cx.update(|_, app| {
                    let root = view.read(app);
                    root.browser_action.is_none()
                        && root.active_repo().is_some_and(|repo| {
                            repo.spec.workdir == linked
                                && repo
                                    .history_state
                                    .range_selection
                                    .as_ref()
                                    .is_some_and(|r| {
                                        r.from.as_ref() == main
                                            && r.to.as_ref().is_some_and(|id| id.as_ref() == tip)
                                            && r.from_label == "main"
                                            && r.to_label == "HEAD"
                                    })
                                && repo
                                    .history_state
                                    .range_files
                                    .ready()
                                    .is_some_and(|files| files.len() == 1)
                                && root
                                    .details_pane
                                    .read(app)
                                    .file_controller(repo.id, FileListId::RangeFiles)
                                    .borrow()
                                    .review
                                    .filter
                                    == expected
                        })
                })
            },
        );
    }
    request(cx, BrowserAction::Worktrees);
    pump_until(cx, "worktree workspace on the same checkout", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| view.read(app).main_slot() == MainSlot::Worktrees)
    });
    for reference in ["missing-branch".to_string(), blob] {
        request(cx, BrowserAction::Commit { reference });
        pump_until(cx, "rejected unresolvable or non-commit reference", |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| view.read(app).browser_action.is_none())
        });
        assert_eq!(
            cx.update(|_, app| view.read(app).main_slot()),
            MainSlot::Worktrees
        );
    }
    request(
        cx,
        BrowserAction::Commit {
            reference: main[..9].into(),
        },
    );
    pump_until(
        cx,
        "revealed the exact abbreviated commit in history",
        |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| {
                let root = view.read(app);
                root.main_slot() == MainSlot::History
                    && root.active_repo().is_some_and(|r| {
                        r.spec.workdir == linked
                            && r.history_state
                                .selected_commit
                                .as_ref()
                                .is_some_and(|id| id.as_ref() == main)
                    })
            })
        },
    );

    // Start resolution, then supersede it before the async callback can run.
    cx.update(|window, app| {
        view.update(app, |root, cx| {
            assert!(root.prepare_browser_action(&linked, Some(BrowserAction::Worktrees), cx));
            root.observe_browser_action(window, cx);
            assert!(root.prepare_browser_action(
                &primary,
                Some(BrowserAction::Commit {
                    reference: "HEAD".into()
                }),
                cx
            ));
            root.activate_or_open_repo_path(primary.clone(), cx);
        })
    });
    pump_until(
        cx,
        "only the newer request affected the active repository",
        |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|_, app| {
                let root = view.read(app);
                root.browser_action.is_none()
                    && root.main_slot() == MainSlot::History
                    && root.active_repo().is_some_and(|r| {
                        r.spec.workdir == primary
                            && r.history_state
                                .selected_commit
                                .as_ref()
                                .is_some_and(|id| id.as_ref() == main)
                    })
            })
        },
    );
    assert_eq!(store.snapshot().repos.len(), 2);
    assert_eq!(git(&primary, &["show-ref"]), refs);
    assert!(git(&linked, &["status", "--porcelain"]).is_empty());
}
