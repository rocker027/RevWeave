//! Opt-in, real Git fixtures with a simulated GPUI window. The timer includes
//! event routing, the store, background reads and the test draw, not the OS compositor.
use super::worktree_workspace::{open_repository_window, primary_repo};
use super::*;
use crate::test_support::git;
use gitcomet_core::domain::{DiffArea, DiffTarget};

fn review_window<'a>(
    cx: &'a mut gpui::TestAppContext,
    path: &Path,
) -> (
    AppStore,
    Entity<GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, view, cx) = open_repository_window(cx, path);
    install_app_shortcuts_for_test(cx, Arc::new(gitcomet_git_gix::GixBackend));
    cx.simulate_resize(gpui::size(px(1280.), px(800.)));
    (store, view, cx)
}

fn wait_for_frame(
    cx: &mut gpui::VisualTestContext,
    view: &Entity<GitCometView>,
    store: &AppStore,
    ready: impl Fn(&RepoState) -> bool,
    require_diff: bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut previous = None;
    loop {
        cx.run_until_parked();
        let snapshot = store.snapshot();
        let repo = snapshot
            .repos
            .iter()
            .find(|r| Some(r.id) == snapshot.active_repo)
            .unwrap();
        let loaded = ready(repo);
        if loaded
            || previous
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &snapshot))
        {
            sync_view_snapshot(cx, view);
            if loaded
                && cx.update(|_, app| {
                    let root = view.read(app);
                    let Some(active) = root.active_repo().filter(|r| r.id == repo.id && ready(r))
                    else {
                        return false;
                    };
                    if !require_diff {
                        return true;
                    }
                    let pane = root.diff_renderer.read(app);
                    pane.active_repo()
                        .is_some_and(|r| r.id == active.id && ready(r))
                        && pane.diff_cache_rev == active.diff_state.diff_rev
                        && pane.file_diff_cache_rev == active.diff_state.diff_file_rev
                        && pane.file_diff_cache_inflight.is_none()
                })
            {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {:?}, target {:?}, status ready {}, loaded {loaded}",
            repo.spec.workdir,
            repo.diff_state.diff_target,
            repo.status.ready().is_some()
        );
        previous = Some(snapshot);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn name(ix: usize) -> PathBuf {
    format!("file-{ix:03}.txt").into()
}

fn ready_diff(repo: &RepoState, path: &Path) -> bool {
    let diff = &repo.diff_state;
    matches!(&diff.diff_target, Some(DiffTarget::WorkingTree { path: target, area: DiffArea::Unstaged, .. }) if target == path)
        && diff.diff.ready().is_some()
        && diff.diff_file.ready().is_some()
        && !diff.diff_reload_in_flight
        && repo.local_actions_in_flight == 0
}

#[gpui::test]
#[ignore = "review timing probe"]
fn timing_review_files_and_stage(cx: &mut gpui::TestAppContext) {
    files_and_stage(cx, false);
}

#[gpui::test]
#[ignore = "review timing probe with production view caching"]
fn timing_cached_files_and_stage(cx: &mut gpui::TestAppContext) {
    files_and_stage(cx, true);
}

fn files_and_stage(cx: &mut gpui::TestAppContext, cached: bool) {
    let (_dir, _, primary) = primary_repo();
    let content = (0..200).map(|i| format!("line {i}\n")).collect::<String>();
    for ix in 0..65 {
        std::fs::write(primary.join(name(ix)), &content).unwrap();
    }
    git(&primary, &["add", "."]);
    git(&primary, &["commit", "-qm", "baseline"]);
    for ix in 0..65 {
        std::fs::write(
            primary.join(name(ix)),
            content.replace("line 88\n", &format!("edit {ix}\n")),
        )
        .unwrap();
    }
    let (store, view, cx) = review_window(cx, &primary);
    // The setup waits on debug bounds, which GPUI only records on fresh mounts.
    let _guard = cached.then(enable_stable_cached_views_for_test);
    wait_for_frame(
        cx,
        &view,
        &store,
        |r| r.status.ready().is_some_and(|s| s.unstaged.len() == 65),
        false,
    );
    let repo_id = store.snapshot().active_repo.unwrap();
    let select = |ix| {
        store.dispatch(Msg::SelectDiff {
            repo_id,
            target: DiffTarget::working_tree(name(ix), DiffArea::Unstaged),
        })
    };
    select(0);
    wait_for_frame(cx, &view, &store, |r| ready_diff(r, &name(0)), true);
    cx.update(|window, app| {
        let focus = view
            .read(app)
            .diff_renderer
            .read(app)
            .diff_panel_focus_handle
            .clone();
        window.focus(&focus, app);
    });
    test_support::redraw(cx);
    for (key, steps) in [("f4", 52), ("space", 12)] {
        for sample in 0..steps {
            let staged = if key == "space" { sample + 1 } else { 0 };
            let ix = if key == "space" {
                52 + staged
            } else {
                sample + 1
            };
            let path = name(ix);
            let start = Instant::now();
            cx.simulate_keystrokes(key);
            wait_for_frame(
                cx,
                &view,
                &store,
                |r| {
                    ready_diff(r, &path)
                        && r.status.ready().is_some_and(|s| s.staged.len() == staged)
                },
                true,
            );
            let elapsed = start.elapsed();
            let snapshot = store.snapshot();
            let patch = snapshot.repos[0].diff_state.diff.ready().unwrap();
            assert!(
                patch
                    .lines
                    .iter()
                    .any(|line| line.text.contains(&format!("edit {ix}")))
            );
            eprintln!(
                "review kind={key} sample={sample} frame_us={}",
                elapsed.as_micros()
            );
        }
    }
    let staged = git(&primary, &["diff", "--cached", "--name-only"]);
    let expected: String = (52..64).map(|i| format!("file-{i:03}.txt\n")).collect();
    assert_eq!(staged, expected.as_bytes());
}

#[gpui::test]
#[ignore = "review timing probe"]
fn timing_review_switch_five_repositories(cx: &mut gpui::TestAppContext) {
    let repos = (0..5).map(|_| primary_repo()).collect::<Vec<_>>();
    let (store, view, cx) = review_window(cx, &repos[0].2);
    let ready = |index: usize, repo: &RepoState| {
        repo.spec.workdir == repos[index].2
            && repo.open.ready().is_some()
            && repo.status.ready().is_some()
            && repo.log.ready().is_some()
    };
    for (index, (_, _, path)) in repos.iter().enumerate() {
        if index != 0 {
            store.dispatch(Msg::OpenRepo(path.clone()));
        }
        wait_for_frame(cx, &view, &store, |repo| ready(index, repo), false);
    }
    for sample in 0..30 {
        let index = sample % 5;
        let snapshot = store.snapshot();
        assert_eq!(snapshot.repos[index].spec.workdir, repos[index].2);
        let parked = snapshot.repos[index].is_backend_parked();
        let key = format!("secondary-{}", index + 1);
        let start = Instant::now();
        cx.simulate_keystrokes(&key);
        if sample == 0 {
            store
                .barrier_for_test()
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            assert_eq!(
                store.snapshot().active_repo,
                Some(snapshot.repos[index].id),
                "shortcut must be routed"
            );
        }
        wait_for_frame(cx, &view, &store, |repo| ready(index, repo), false);
        eprintln!(
            "review kind=switch sample={sample} frame_us={} parked={parked}",
            start.elapsed().as_micros()
        );
    }
}

#[gpui::test]
#[ignore = "tab switch timing with production view caching"]
fn timing_tab_switch_retained(cx: &mut gpui::TestAppContext) {
    cached_tab_switch(cx, 2);
}

#[gpui::test]
#[ignore = "tab switch timing with production view caching"]
fn timing_tab_switch_parked(cx: &mut gpui::TestAppContext) {
    cached_tab_switch(cx, 5);
}

/// Unlike the original empty repositories, every tab has a distinct change.
/// Check the active panes after the draw, outside the measured interval.
fn cached_tab_switch(cx: &mut gpui::TestAppContext, count: usize) {
    let repos = (0..count)
        .map(|i| {
            let repo = primary_repo();
            std::fs::write(repo.2.join(name(i)), "local\n").unwrap();
            repo
        })
        .collect::<Vec<_>>();
    let (store, view, cx) = review_window(cx, &repos[0].2);
    let _guard = enable_stable_cached_views_for_test();
    let ready = |repo: &RepoState| {
        repo.open.ready().is_some() && repo.status.ready().is_some() && repo.log.ready().is_some()
    };
    for (index, (_, _, path)) in repos.iter().enumerate() {
        if index > 0 {
            store.dispatch(Msg::OpenRepo(path.clone()));
        }
        wait_for_frame(
            cx,
            &view,
            &store,
            |r| r.spec.workdir == *path && ready(r),
            false,
        );
    }
    for sample in 0..30 {
        let index = sample % count;
        let snapshot = store.snapshot();
        let target = &snapshot.repos[index];
        assert_eq!(target.spec.workdir, repos[index].2);
        assert_ne!(snapshot.active_repo, Some(target.id));
        assert_eq!(target.is_backend_parked(), count == 5);
        let key = format!("secondary-{}", index + 1);
        let mut waiting = Duration::ZERO;
        let mut updates = 0;
        let mut previous = snapshot.clone();
        let start = Instant::now();
        cx.simulate_keystrokes(&key);
        let dispatch = start.elapsed();
        let final_update = loop {
            assert!(start.elapsed() < Duration::from_secs(10), "{key}");
            cx.run_until_parked();
            let next = store.snapshot();
            if Arc::ptr_eq(&previous, &next) {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            let done = next.active_repo == Some(target.id) && ready(&next.repos[index]);
            // GPUI's visual test executor has no live store poller. Apply the
            // exact snapshot inspected above, even if Git finishes mid-draw.
            // In test mode GPUI draws dirty windows before update returns.
            previous = next.clone();
            let applying = Instant::now();
            cx.update(|_, app| {
                view.update(app, |root, app| {
                    test_support::push_test_state(root, next, app)
                });
            });
            let update = applying.elapsed();
            updates += 1;
            if done {
                break update;
            }
            waiting += update;
        };
        let frame = start.elapsed();
        cx.update(|_, app| {
            let root = view.read(app);
            for pane in [
                root.active_repo(),
                root.sidebar_pane.read(app).active_repo(),
                root.main_pane.read(app).active_repo(),
                root.details_pane.read(app).active_repo(),
            ] {
                let repo = pane.unwrap();
                assert_eq!(repo.id, target.id);
                let status = repo.status.ready().unwrap();
                assert_eq!(status.unstaged.len(), 1);
                assert_eq!(status.unstaged[0].path, name(index));
            }
        });
        eprintln!(
            "tab count={count} sample={sample} frame_us={} dispatch_us={} waiting_update_us={} final_update_us={} updates={updates}",
            frame.as_micros(),
            dispatch.as_micros(),
            waiting.as_micros(),
            final_update.as_micros(),
        );
    }
}

/// The visible strip fits only part of the list. Every checkout shares its
/// last two components, so short labels must distinguish the parent folders.
#[gpui::test]
#[ignore = "overflowing repository tabs, input through test draw"]
fn timing_tab_scroll(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    for count in [12, 60, 240] {
        let mut state = view_state_with_active_ready_repo(RepoId(1));
        state.repos = (1..=count)
            .map(|ix| {
                let mut repo = RepoState::new_opening(
                    RepoId(ix),
                    RepoSpec {
                        workdir: PathBuf::from(format!("/tmp/project-{ix}/src/checkout")),
                    },
                );
                repo.open = Loadable::Ready(());
                repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
                repo
            })
            .collect();
        store.replace_snapshot_for_test(Arc::new(state));
        sync_view_snapshot(cx, &view);
        let position = cx.debug_bounds("repo_tab_1").unwrap().center();
        let _guard = enable_stable_cached_views_for_test();
        cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
        let measure = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, app| test_support::repo_tab_scroll(view.read(app), app))
        };
        let (start, max) = measure(cx);
        assert_eq!(start, px(0.));
        assert!(
            max >= px(120.),
            "expected an overflowing strip, got {max:?}"
        );
        for sample in 0..24 {
            let forward = sample % 2 == 0;
            let delta = if forward { -120. } else { 120. };
            let start = Instant::now();
            cx.simulate_event(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(delta))),
                modifiers: gpui::Modifiers::default(),
                touch_phase: Default::default(),
            });
            let elapsed = start.elapsed();
            let (scrolled, limit) = measure(cx);
            assert_eq!(limit, max);
            assert_eq!(scrolled, if forward { px(120.) } else { px(0.) });
            eprintln!(
                "strip count={count} sample={sample} frame_us={}",
                elapsed.as_micros()
            );
        }
    }
}
