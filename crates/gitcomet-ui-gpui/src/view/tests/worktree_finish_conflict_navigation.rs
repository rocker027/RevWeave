use super::extension_view_panels::{click, shows};
use super::worktree_workspace::{divergent_sync_fixture, open_repository_window};
use super::*;
use crate::test_support::git;
use crate::view::repository_views::MainSlot;
use gitcomet_state::model::{FinishMode, ItemPhase, RunPhase};

fn open_topic_finish_preview(
    cx: &mut gpui::VisualTestContext,
    view: &Entity<GitCometView>,
    store: &AppStore,
    linked: &Path,
) {
    click(cx, "repository_view_worktrees");
    pump_until(cx, "finish action for the linked checkout", |cx| {
        sync_view_snapshot(cx, view);
        shows(cx, "worktree_workspace_finish_1")
            && cx.update(|_, app| {
                view.read(app)
                    .sidebar_pane
                    .read(app)
                    .worktree_workspace_counts_for_test(linked)
                    .is_some()
            })
    });
    click(cx, "worktree_workspace_finish_1");
    pump_until(cx, "merge preview for topic into main", |cx| {
        sync_view_snapshot(cx, view);
        shows(cx, "worktree_finish_confirm_go")
            && !shows(cx, "worktree_finish_confirm_hint")
            && store.snapshot().worktree_finish_runs.iter().any(|run| {
                run.can_confirm()
                    && run.mode == FinishMode::MergeInto
                    && run.target.branch == "main"
                    && run.sources.len() == 1
                    && run.sources[0].path == linked
            })
    });
}

fn confirm_and_wait_for_conflict(cx: &mut gpui::VisualTestContext, view: &Entity<GitCometView>) {
    click(cx, "worktree_finish_confirm_go");
    pump_until(cx, "actual conflict file in the finish queue", |cx| {
        sync_view_snapshot(cx, view);
        shows(cx, "worktree_finish_conflict_file_0")
    });
}

#[gpui::test]
fn worktree_finish_conflict_file_opens_the_unopened_target_checkout_without_continuing(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let main_head = git(&primary, &["rev-parse", "main"]);
    let topic_head = git(&linked, &["rev-parse", "topic"]);
    let (store, view, cx) = open_repository_window(cx, &linked);
    open_topic_finish_preview(cx, &view, &store, &linked);
    confirm_and_wait_for_conflict(cx, &view);

    for theme in [AppTheme::gitcomet_dark(), AppTheme::gitcomet_light()] {
        cx.simulate_resize(gpui::size(px(820.), px(780.)));
        cx.update(|_, app| view.update(app, |root, cx| root.set_theme(theme, cx)));
        test_support::redraw(cx);
        let file = cx.debug_bounds("worktree_finish_conflict_file_0").unwrap();
        let check = cx.debug_bounds("worktree_finish_recheck").unwrap();
        let ai = cx.debug_bounds("worktree_finish_resolve_with_ai").unwrap();
        let restore = cx.debug_bounds("worktree_finish_skip").unwrap();
        let stop = cx.debug_bounds("worktree_finish_abort_remaining").unwrap();
        assert!(file.bottom() <= check.top() && check.bottom() <= ai.top());
        assert!(check.bottom() <= restore.top());
        for control in [file, check, ai, restore, stop] {
            assert!(control.left() >= px(0.) && control.right() <= px(820.));
            assert!(control.top() >= px(0.) && control.bottom() <= px(780.));
        }
    }

    let state = store.snapshot();
    assert_eq!(state.repos.len(), 1);
    assert_eq!(state.repos[0].spec.workdir, linked);
    let run = &state.worktree_finish_runs[0];
    let run_id = run.id;
    let file = Path::new("shared.txt");
    assert_eq!(run.phase, RunPhase::Paused { current: 0 });
    assert!(
        matches!(&run.sources[0].phase, ItemPhase::PausedConflict { site, snapshot, .. }
        if site == &primary && snapshot.unmerged.iter().any(|path| path == file))
    );

    click(cx, "worktree_finish_conflict_file_0");
    pump_until(
        cx,
        "three-way resolver for shared.txt in the primary checkout",
        |cx| {
            sync_view_snapshot(cx, &view);
            let state = store.snapshot();
            cx.update(|_, app| view.read(app).main_slot() == MainSlot::History)
                && active_merge_view_target(&state).is_some_and(|(id, target)| {
                    state.active_repo == Some(id)
                        && target.file_path() == Some(file)
                        && state.repos.iter().any(|repo| {
                            repo.id == id
                                && repo.spec.workdir == primary
                                && repo
                                    .conflict_state
                                    .conflict_file
                                    .ready()
                                    .is_some_and(Option::is_some)
                        })
                })
        },
    );
    pump_until(cx, "merge controls beside the paused finish banner", |cx| {
        sync_view_snapshot(cx, &view);
        cx.debug_bounds("worktree_finish_banner").is_some()
            && cx.debug_bounds("merge_controls").is_some()
    });
    let banner = cx.debug_bounds("worktree_finish_banner").unwrap();
    let merge = cx.debug_bounds("merge_controls").unwrap();
    let create = cx.debug_bounds("create_branch").unwrap();
    assert!(banner.size.width > px(0.) && banner.right() <= merge.left());
    assert!(merge.right() <= create.left());
    assert!(cx.debug_bounds("toolbar_branch_status").unwrap().right() <= px(820.));
    let state = store.snapshot();
    let run = state
        .worktree_finish_runs
        .iter()
        .find(|run| run.id == run_id)
        .unwrap();
    assert_eq!(run.phase, RunPhase::Paused { current: 0 });
    assert_eq!(git(&primary, &["rev-parse", "main"]), main_head);
    assert_eq!(git(&linked, &["rev-parse", "topic"]), topic_head);
    assert!(git(&linked, &["status", "--porcelain"]).is_empty());
    assert_eq!(git(&primary, &["show", ":1:shared.txt"]), b"base\n");
    assert_eq!(git(&primary, &["show", ":2:shared.txt"]), b"primary\n");
    assert_eq!(git(&primary, &["show", ":3:shared.txt"]), b"topic\n");
}

// Delay just the requested document open. Preview and merge still use real Git.
struct GatedDocumentBackend {
    target: PathBuf,
    next_open: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl GitBackend for GatedDocumentBackend {
    fn open(&self, workdir: &Path) -> Result<Arc<dyn GitRepository>> {
        if workdir == self.target {
            let release = self.next_open.lock().unwrap().take();
            if let Some(release) = release {
                // Dropping the sender also unblocks the worker if an assertion fails.
                let _ = release.recv();
            }
        }
        gitcomet_git_gix::GixBackend.open(workdir)
    }
}

#[gpui::test]
fn selecting_another_queue_item_during_conflict_file_open_preserves_the_selection(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    git(
        &primary,
        &["worktree", "add", "-qb", "zzz-later", "../zzz-later"],
    );
    let later = primary.with_file_name("zzz-later");
    let backend = Arc::new(GatedDocumentBackend {
        target: primary.clone(),
        next_open: Mutex::new(None),
    });
    let (store, events) = AppStore::new_test_with_agent_dispatcher(
        backend.clone(),
        Arc::new(
            gitcomet_state::store::orca_dispatcher::OrcaCliDispatcher::with_executable(
                primary.join("no-test-agent"),
            ),
        ),
    );
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::SetGitRuntimeState(available_git_runtime_state()));
    store.dispatch(Msg::OpenRepo(linked.clone()));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store.clone(), events, None, window, cx));
    pump_until(cx, "worktrees tab for the linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "repository_view_worktrees")
    });
    open_topic_finish_preview(cx, &view, &store, &linked);
    click(cx, "worktree_finish_batch_mode");
    click(cx, "worktree_finish_src_select_2");
    pump_until(cx, "ordered two-source preview", |cx| {
        sync_view_snapshot(cx, &view);
        !shows(cx, "worktree_finish_confirm_hint")
            && store.snapshot().worktree_finish_runs.iter().any(|run| {
                run.can_confirm()
                    && run.sources.len() == 2
                    && run.sources[0].path == linked
                    && run.sources[1].path == later
            })
    });
    confirm_and_wait_for_conflict(cx, &view);

    let (release, blocked) = std::sync::mpsc::channel();
    *backend.next_open.lock().unwrap() = Some(blocked);
    click(cx, "worktree_finish_conflict_file_0");
    pump_until(cx, "pending file and blocked primary checkout open", |cx| {
        backend.next_open.lock().unwrap().is_none()
            && cx.update(|_, app| view.read(app).pending_finish_file.is_some())
    });
    click(cx, "worktree_finish_queue_item_1");
    assert!(cx.update(|_, app| {
        view.read(app)
            .main_pane
            .read(app)
            .worktree_finish
            .read(app)
            .selected_path
            .as_ref()
            == Some(&later)
    }));
    release.send(()).unwrap();

    pump_until(
        cx,
        "background checkout ready and pending navigation handled",
        |cx| {
            sync_view_snapshot(cx, &view);
            let state = store.snapshot();
            state.repos.iter().any(|repo| {
                repo.spec.workdir == primary && matches!(repo.open, Loadable::Ready(()))
            }) && cx.update(|_, app| view.read(app).pending_finish_file.is_none())
        },
    );
    assert!(shows(cx, "worktree_finish_queue_item_1"));
    assert!(!shows(cx, "worktree_finish_conflict_file_0"));
    click(cx, "worktree_finish_follow");
    assert!(shows(cx, "worktree_finish_conflict_file_0"));
    assert!(!shows(cx, "worktree_finish_follow"));
    click(cx, "worktree_finish_queue_item_1");
    cx.simulate_keystrokes("up");
    test_support::redraw(cx);
    assert!(shows(cx, "worktree_finish_conflict_file_0"));
    cx.simulate_keystrokes("down");
    test_support::redraw(cx);
    assert!(!shows(cx, "worktree_finish_conflict_file_0"));
    assert!(cx.update(|_, app| {
        let root = view.read(app);
        root.main_pane
            .read(app)
            .worktree_finish
            .read(app)
            .selected_path
            .as_ref()
            == Some(&later)
            && root
                .active_repo()
                .is_some_and(|repo| repo.spec.workdir == linked)
    }));
    assert!(active_merge_view_target(&store.snapshot()).is_none());
}
