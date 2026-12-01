use super::*;
use gitcomet_core::domain::RepoSpec;
use gitcomet_core::services::{ForcePushLease, RejectedPush};
use gitcomet_state::model::RejectedPushPrompt;

fn prompt(generation: u64) -> RejectedPushPrompt {
    RejectedPushPrompt {
        repo_id: RepoId(1),
        generation,
        reviewed: RejectedPush {
            lease: ForcePushLease {
                local_branch: "rebased/topic".into(),
                local_head: CommitId("a".repeat(40).into()),
                remote: "fork".into(),
                branch: "published/topic".into(),
                expected: CommitId("b".repeat(40).into()),
            },
            destination_fingerprint: "fixture-destination".into(),
        },
    }
}

fn state(prompt: Option<RejectedPushPrompt>) -> Arc<AppState> {
    let mut repo = RepoState::new_opening(
        RepoId(1),
        RepoSpec {
            workdir: "/tmp/rejected-push-ui".into(),
        },
    );
    repo.open = Loadable::Ready(());
    repo.head_branch = Loadable::Ready("main".into());
    Arc::new(AppState {
        repos: vec![repo],
        active_repo: Some(RepoId(1)),
        rejected_push_prompt: prompt,
        ..AppState::test_default()
    })
}

fn apply(
    view: &gpui::Entity<GitCometView>,
    state: Arc<AppState>,
    cx: &mut gpui::VisualTestContext,
) {
    cx.update(|_, app| {
        view.update(app, |view, cx| {
            crate::view::test_support::push_test_state(view, state, cx);
        });
    });
    cx.run_until_parked();
    crate::view::test_support::redraw(cx);
}

#[gpui::test]
fn rejected_push_escape_cancels_and_a_new_refusal_reopens(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    cx.update(|_, app| crate::app::bind_text_input_keys_for_test(app));
    apply(&view, state(Some(prompt(1))), cx);
    assert!(cx.debug_bounds("rejected_push_go").is_some());
    cx.update(|_, app| {
        assert_eq!(
            view.read(app)
                .popover_host
                .read(app)
                .popover_kind_for_tests(),
            Some(PopoverKind::RejectedPushConfirm(prompt(1)))
        );
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    crate::view::test_support::redraw(cx);
    assert!(cx.debug_bounds("rejected_push_go").is_none());
    apply(&view, state(None), cx);
    apply(&view, state(Some(prompt(2))), cx);
    assert!(cx.debug_bounds("rejected_push_go").is_some());
    cx.update(|_, app| {
        assert_eq!(
            view.read(app)
                .popover_host
                .read(app)
                .popover_kind_for_tests(),
            Some(PopoverKind::RejectedPushConfirm(prompt(2)))
        );
    });
}

#[gpui::test]
fn rejected_push_dialog_closes_when_switching_repositories(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    apply(&view, state(Some(prompt(1))), cx);
    assert!(cx.debug_bounds("rejected_push_go").is_some());
    let mut switched = (*state(Some(prompt(1)))).clone();
    let mut other = RepoState::new_opening(
        RepoId(2),
        RepoSpec {
            workdir: "/tmp/rejected-push-other".into(),
        },
    );
    other.open = Loadable::Ready(());
    switched.repos.push(other);
    switched.active_repo = Some(RepoId(2));
    apply(&view, Arc::new(switched), cx);
    assert!(cx.debug_bounds("rejected_push_go").is_none());
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .popover_kind_for_tests()
                .is_none()
        );
    });
}
