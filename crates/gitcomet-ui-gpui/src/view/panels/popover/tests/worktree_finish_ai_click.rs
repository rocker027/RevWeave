use super::branch::wait_until;
use super::worktree_finish::open_popover;
use super::*;
use crate::test_support::git;
use crate::view::panels::tests::status_staging::conflicted_merge;
use crate::view::test_support::{push_test_state, redraw};
use gitcomet_core::services::CancellationToken;
use gitcomet_core::worktree_finish::{
    AgentDispatchAvailability, AgentDispatcher, AgentLaunch, AgentSession, InstalledAgent,
};
use gitcomet_git_gix::GixBackend;
use gitcomet_state::model::{FinishMode, FinishSourceRequest, ItemPhase, RunPhase};
use gitcomet_state::msg::{Msg, WorktreeFinishMsg};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct RecordingDispatcher {
    discovery: Mutex<Vec<PathBuf>>,
    chats: Mutex<Vec<(PathBuf, String, String)>>,
}

impl AgentDispatcher for RecordingDispatcher {
    fn availability(&self) -> AgentDispatchAvailability {
        AgentDispatchAvailability::Available {
            executable: PathBuf::from("in-memory-dispatcher"),
        }
    }

    fn installed(&self, workspace: &Path, _: &CancellationToken) -> Result<Vec<InstalledAgent>> {
        self.discovery.lock().unwrap().push(workspace.to_owned());
        Ok(vec![InstalledAgent {
            id: "test-agent".into(),
            name: "Test Agent".into(),
            is_default: true,
        }])
    }

    fn launch(&self, _: &Path, _: &str, _: &str, _: Option<&str>) -> Result<AgentLaunch> {
        panic!("one-click resolution must dispatch the chat action")
    }

    fn launch_chat(&self, workspace: &Path, agent_id: &str, prompt: &str) -> Result<AgentLaunch> {
        self.chats.lock().unwrap().push((
            workspace.to_owned(),
            agent_id.to_owned(),
            prompt.to_owned(),
        ));
        Ok(AgentLaunch {
            session_id: Some("test-session".into()),
            ..Default::default()
        })
    }

    fn sessions(&self, _: &Path, _: &CancellationToken) -> Result<Vec<AgentSession>> {
        Ok(Vec::new())
    }
}

fn click_resolve(cx: &mut gpui::VisualTestContext) {
    let button = cx.debug_bounds("worktree_finish_resolve_with_ai").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::default());
}

fn paused_finish(
    root: &Path,
    dispatcher: Arc<RecordingDispatcher>,
) -> (AppStore, smol::channel::Receiver<StoreEvent>) {
    let site = root.join("main");
    std::fs::create_dir(&site).unwrap();
    conflicted_merge(&site);
    // Replay the conflict through Finish. Only a confirmed run owns the
    // process-wide reservation that a real agent launch must acquire.
    git(&site, &["merge", "--abort"]);
    git(&site, &["config", "user.name", "Test"]);
    git(&site, &["config", "user.email", "test@example.com"]);
    git(&site, &["worktree", "add", "../source", "theirs"]);
    let (store, events) =
        AppStore::new_test_with_agent_dispatcher(Arc::new(GixBackend), dispatcher);
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::OpenRepo(site.clone()));
    wait_until("the conflict repository", || {
        store
            .snapshot()
            .repos
            .first()
            .is_some_and(|r| r.open.ready().is_some() && r.common_dir.is_some())
    });
    let repo_id = store.snapshot().repos[0].id;
    store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Preview {
        repo_id,
        target_branch: "main".into(),
        mode: FinishMode::MergeInto,
        sources: vec![FinishSourceRequest::new(
            root.join("source"),
            "theirs".into(),
        )],
        running_terminal_paths: Vec::new(),
    }));
    wait_until("the divergent preview", || {
        store
            .snapshot()
            .worktree_finish_runs
            .first()
            .is_some_and(|run| run.can_confirm())
    });
    let preview = store.snapshot();
    let run = &preview.worktree_finish_runs[0];
    let run_id = run.id;
    let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
        unreachable!()
    };
    store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Confirm {
        run_id,
        fingerprint,
        running_terminal_paths: Vec::new(),
    }));
    wait_until("the confirmed conflict stop", || {
        matches!(&store.snapshot().worktree_finish_runs[0].sources[0].phase,
            ItemPhase::PausedConflict { site: paused, stops: 1, .. } if paused == &site)
    });
    (store, events)
}

#[gpui::test]
fn worktree_finish_preview_resumes_after_other_window_stops(cx: &mut gpui::TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("source");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let (owner, _events) = paused_finish(&root, dispatcher.clone());
    let (other, events) =
        AppStore::new_test_with_agent_dispatcher(Arc::new(GixBackend), dispatcher);
    other.disable_repo_monitors_for_test();
    other.dispatch(Msg::OpenRepo(source.clone()));
    wait_until("the second window's worktrees and branches", || {
        other.snapshot().repos.first().is_some_and(|r| {
            r.common_dir.is_some() && r.worktrees.ready().is_some() && r.branches.ready().is_some()
        })
    });
    let state = other.snapshot();
    let repo_id = state.repos[0].id;
    assert!(state.finish_in_other_window(repo_id).is_some());
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(other.clone(), events, None, window, cx)
    });
    cx.update(|_, app| view.update(app, |this, cx| push_test_state(this, state.clone(), cx)));
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(
            repo_id,
            WorktreePopoverKind::FinishSetup {
                preselected: vec![source.clone()],
                target: Some("main".into()),
                mode: Some(FinishMode::MergeInto),
            },
        ),
    );
    other
        .barrier_for_test()
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert!(other.snapshot().worktree_finish_runs.is_empty());
    assert!(cx.debug_bounds("worktree_finish_confirm_hint").is_some());

    owner.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::AbortRemaining {
        run_id: owner.snapshot().worktree_finish_runs[0].id,
        keep_conflict_state: false,
    }));
    wait_until(
        "the owner to release its reservation and notify the peer",
        || {
            let next = other.snapshot();
            next.finish_window_revision != state.finish_window_revision
                && !next.has_active_worktree_finish_run(repo_id)
        },
    );
    let sync = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            view.update(app, |this, cx| push_test_state(this, other.snapshot(), cx))
        });
        redraw(cx);
    };
    sync(cx);
    wait_until("a fresh preview without toggling the selection", || {
        other
            .snapshot()
            .worktree_finish_runs
            .iter()
            .any(|run| run.can_confirm())
    });
    let preview = other.snapshot();
    let run = &preview.worktree_finish_runs[0];
    assert_eq!(run.sources[0].path, source);
    sync(cx);
    assert!(cx.debug_bounds("worktree_finish_confirm_hint").is_none());
    other
        .barrier_for_test()
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(other.snapshot().worktree_finish_runs[0].id, run.id);
}

#[gpui::test]
fn resolve_with_ai_click_uses_only_the_displayed_conflict_and_discovers_the_agent(
    cx: &mut gpui::TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let site = root.join("main");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let (store, events) = paused_finish(&root, dispatcher.clone());
    let state = store.snapshot();
    let repo_id = state.repos[0].id;
    let run_id = state.worktree_finish_runs[0].id;
    let reader = store.clone();
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store, events, None, window, cx)
    });
    reader.replace_snapshot_for_test(state.clone());

    // Keep a valid stop in the store while the displayed snapshot has no conflicts.
    // Only the button's disabled state can suppress this click.
    let mut empty = state.clone();
    let run = &mut Arc::make_mut(&mut empty).worktree_finish_runs[0];
    let ItemPhase::PausedConflict { snapshot, .. } = &mut run.sources[0].phase else {
        unreachable!()
    };
    snapshot.unmerged.clear();
    snapshot.conflict_marker_paths.clear();
    cx.update(|_, app| view.update(app, |this, cx| push_test_state(this, empty, cx)));
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo_id, WorktreePopoverKind::FinishQueue { run_id }),
    );
    click_resolve(cx);
    reader
        .barrier_for_test()
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(
        reader.snapshot().worktree_finish_runs[0].next_agent_request_id,
        1
    );

    cx.update(|_, app| view.update(app, |this, cx| push_test_state(this, state.clone(), cx)));
    redraw(cx);
    // Advance the store without redrawing. The old button must not select the next stop.
    let mut newer = state.clone();
    let run = &mut Arc::make_mut(&mut newer).worktree_finish_runs[0];
    let ItemPhase::PausedConflict { stops, .. } = &mut run.sources[0].phase else {
        unreachable!()
    };
    *stops = 2;
    reader.replace_snapshot_for_test(newer);
    click_resolve(cx);
    reader
        .barrier_for_test()
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(
        reader.snapshot().worktree_finish_runs[0].next_agent_request_id,
        1
    );
    assert!(dispatcher.discovery.lock().unwrap().is_empty());

    reader.replace_snapshot_for_test(state);
    click_resolve(cx);
    wait_until("the in-memory chat launch receipt", || {
        matches!(
            &reader.snapshot().worktree_finish_runs[0].sources[0].phase,
            ItemPhase::AgentDispatched { site: launched_site, session_id: Some(id), stops: 1, .. }
                if launched_site == &site && id == "test-session"
        )
    });
    assert_eq!(
        dispatcher.discovery.lock().unwrap().as_slice(),
        std::slice::from_ref(&site)
    );
    let chats = dispatcher.chats.lock().unwrap();
    let [(launched_site, agent, prompt)] = chats.as_slice() else {
        panic!("expected exactly one chat launch")
    };
    assert_eq!(launched_site, &site);
    assert_eq!(agent, "test-agent");
    assert!(prompt.contains("a.txt"));
}

#[gpui::test]
fn repair_report_in_finish_retains_original_paths_and_opens_the_extra_diff(
    cx: &mut gpui::TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let site = root.join("main");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let (store, events) = paused_finish(&root, dispatcher.clone());
    let head = git(&site, &["rev-parse", "HEAD"]);
    let state = store.snapshot();
    let repo_id = state.repos[0].id;
    let run_id = state.worktree_finish_runs[0].id;
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate();
        GitCometView::new(store.clone(), events, None, window, cx)
    });
    cx.simulate_resize(gpui::size(px(1400.), px(970.)));
    let sync = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            view.update(app, |this, cx| push_test_state(this, store.snapshot(), cx))
        });
        redraw(cx);
    };
    sync(cx);
    open_popover(
        &view,
        cx,
        PopoverKind::worktree(repo_id, WorktreePopoverKind::FinishQueue { run_id }),
    );
    click_resolve(cx);
    wait_until("recorded the conflict request", || {
        matches!(
            store.snapshot().worktree_finish_runs[0].sources[0].phase,
            ItemPhase::AgentDispatched { .. }
        )
    });
    std::fs::write(site.join("a.txt"), "resolved\n").unwrap();
    std::fs::write(site.join("b.txt"), "extra\n").unwrap();
    git(&site, &["add", "a.txt", "b.txt"]);
    store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck { run_id }));
    crate::view::tests::pump_until(cx, "both staged paths in the Finish report", |cx| {
        sync(cx);
        cx.debug_bounds("repair_staged_1").is_some()
    });
    let current = store.snapshot();
    let source = &current.worktree_finish_runs[0].sources[0];
    assert!(matches!(source.phase, ItemPhase::AwaitingReview { .. }));
    let evidence = source.agent_review.as_ref().unwrap();
    let report = evidence.report.as_ref().unwrap();
    assert_eq!(report.files.len(), 2);
    assert!(!report.incomplete());
    assert!(report.files[0].original && !report.files[0].unresolved());
    assert!(!report.files[1].original && report.files[1].path == Path::new("b.txt"));
    let click = |cx: &mut gpui::VisualTestContext, name: &'static str| {
        let bounds = cx.debug_bounds(name).unwrap();
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
    };
    click(cx, "repair_recheck");
    crate::view::tests::pump_until(cx, "fresh Git report with the same baseline", |cx| {
        sync(cx);
        let current = store.snapshot();
        let review = current.worktree_finish_runs[0].sources[0]
            .agent_review
            .as_ref()
            .unwrap();
        Arc::ptr_eq(&review.before, &evidence.before)
            && review
                .report
                .as_ref()
                .is_some_and(|r| r == report && !Arc::ptr_eq(r, report))
            && cx.debug_bounds("repair_staged_1").is_some()
    });
    click(cx, "repair_staged_1");
    crate::view::tests::pump_until(cx, "extra file opened in the execution checkout", |cx| {
        sync(cx);
        matches!(&store.snapshot().repos[0].diff_state.diff_target,
            Some(gitcomet_core::domain::DiffTarget::WorkingTree {path, area:gitcomet_core::domain::DiffArea::Staged,..}) if path == Path::new("b.txt"))
    });
    assert_eq!(git(&site, &["rev-parse", "HEAD"]), head);
    assert!(site.join(".git/MERGE_HEAD").exists());
    assert_eq!(dispatcher.chats.lock().unwrap().len(), 1);
    assert_eq!(
        store.snapshot().worktree_finish_runs[0].phase,
        RunPhase::Paused { current: 0 }
    );
}
