use super::branch::wait_until;
use super::worktree_finish::{open_popover, sample_run};
use super::*;
use crate::view::panels::tests::status_staging::conflicted_merge;
use crate::view::panels::tests::{app_state_with_repo, opening_repo_state};
use crate::view::test_support::{push_test_state, redraw};
use gitcomet_core::services::CancellationToken;
use gitcomet_core::worktree_finish::{
    AgentDispatchAvailability, AgentDispatcher, AgentLaunch, AgentSession, ConflictOperation,
    InstalledAgent,
};
use gitcomet_git_gix::GixBackend;
use gitcomet_state::model::{
    ItemPhase, Loadable, RepoId, RunPhase, TargetHost, WorktreeFinishRunId,
};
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

#[gpui::test]
fn resolve_with_ai_click_uses_only_the_displayed_conflict_and_discovers_the_agent(
    cx: &mut gpui::TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let site = temp.path().canonicalize().unwrap();
    conflicted_merge(&site);
    let git = GixBackend.open(&site).unwrap();
    let snapshot = git.finish_snapshot(&CancellationToken::new()).unwrap();
    let head = snapshot.head.clone().unwrap();
    let stop = snapshot.conflict_stop.clone().unwrap();
    let ConflictOperation::Merge { source } = &stop.operation else {
        panic!("expected a merge conflict")
    };

    let repo_id = RepoId(1);
    let run_id = WorktreeFinishRunId(77);
    let mut run = sample_run(
        repo_id,
        run_id,
        RunPhase::Paused { current: 0 },
        ItemPhase::PausedConflict {
            site: site.clone(),
            stops: 1,
            before_head: head.clone(),
            snapshot,
        },
    );
    run.common_dir = git.common_dir().unwrap();
    run.target.host = TargetHost::OpenTab {
        repo_id,
        path: site.clone(),
    };
    run.target.locked_head = Some(head);
    run.sources[0].locked_head = Some(source.clone());
    run.sources[0].conflict_stop = Some(stop);
    run.agent_dispatch.installed = Loadable::NotLoaded;
    let mut state = app_state_with_repo(opening_repo_state(repo_id, &site), repo_id);
    Arc::make_mut(&mut state).worktree_finish_runs.push(run);

    let dispatcher = Arc::new(RecordingDispatcher::default());
    let (store, events) =
        AppStore::new_test_with_agent_dispatcher(Arc::new(GixBackend), dispatcher.clone());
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
    assert_eq!(*dispatcher.discovery.lock().unwrap(), [site.clone()]);
    let chats = dispatcher.chats.lock().unwrap();
    let [(launched_site, agent, prompt)] = chats.as_slice() else {
        panic!("expected exactly one chat launch")
    };
    assert_eq!(launched_site, &site);
    assert_eq!(agent, "test-agent");
    assert!(prompt.contains("a.txt"));
}
