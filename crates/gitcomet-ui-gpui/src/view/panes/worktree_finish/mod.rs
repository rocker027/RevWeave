//! The finish workspace takes over the repository canvas until closed. Its draft
//! follows the repository across checkouts. Confirmed runs belong to the store.
use crate::localization::Language;
use crate::view::*;
use gitcomet_state::model::WorktreeFinishRunId;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(in crate::view) mod branch_status;
pub(in crate::view) mod conflict_file;
mod keyboard;
mod overlap;
mod pins;
mod plan;
mod preview;
mod queue;
mod sequence;
pub(in crate::view) use queue::result_summary;
pub(in crate::view) mod setup;

pub(in crate::view) struct VisibilityChanged;

pub(in crate::view) struct ParkedPlan {
    pub(in crate::view) draft: setup::SetupDraft,
    pub(in crate::view) selected_path: Option<PathBuf>,
}

/// Leave the plan on the Worktrees page before requesting a linked checkout.
/// The normal checkout route checks ownership and may decline the switch.
pub(in crate::view) fn open_source_worktree(
    this: &mut WorktreeFinishView,
    path: PathBuf,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some((repo_id, _)) = this.route.clone() else {
        return;
    };
    this.back(cx);
    crate::app::open_worktree_from_view(cx, window.window_handle().window_id(), repo_id, path);
}

/// A run's progress as settled sources out of all, such as `2/5`.
pub(in crate::view) fn progress(run: &gitcomet_state::model::WorktreeFinishRun) -> String {
    let settled = run
        .sources
        .iter()
        .filter(|source| source.phase.is_terminal())
        .count();
    format!("{settled}/{}", run.sources.len())
}

pub(in crate::view) struct WorktreeFinishView {
    root_view: WeakEntity<GitCometView>,
    state: Arc<AppState>,
    store: crate::view::pane_store::PaneStore,
    pub(super) theme: AppTheme,
    pub(in crate::view) route: Option<(RepoId, WorktreePopoverKind)>,
    pub(in crate::view) worktree_finish_setup: Option<setup::SetupDraft>,
    /// Plans left by switching checkouts or views, one per repository by
    /// its `common_dir`: any checkout sharing it can resume the plan.
    pub(in crate::view) parked_plans: HashMap<Arc<Path>, ParkedPlan>,
    /// Set when the user leaves the plan or queue; the window then shows the
    /// Worktrees page, where the plan lives.
    pub(in crate::view) return_to_worktrees: bool,
    inspection: Option<overlap::Inspection>,
    simulation: Option<sequence::Simulation>,
    pub(in crate::view) branch_status: Option<branch_status::BranchStatusDraft>,
    worktree_finish_squash_input: Entity<components::TextInput>,
    pub(in crate::view) worktree_finish_target_filter_input: Entity<components::TextInput>,
    pub(in crate::view) branch_status_filter_input: Entity<components::TextInput>,
    pub(in crate::view) branch_status_list_scroll: ScrollHandle,
    pub(in crate::view) branch_status_detail_scroll: ScrollHandle,
    pub(in crate::view) selected_path: Option<PathBuf>,
    agent_poll: Option<queue::AgentPoll>,
    pub(in crate::view) focus: FocusHandle,
    target_picker_focus: FocusHandle,
    sources_scroll: ScrollHandle,
    focus_return: Option<FocusHandle>,
    window: gpui::AnyWindowHandle,
    _subscriptions: [gpui::Subscription; 3],
}

impl gpui::EventEmitter<VisibilityChanged> for WorktreeFinishView {}

impl WorktreeFinishView {
    pub(super) fn new(
        root_view: WeakEntity<GitCometView>,
        store: Arc<AppStore>,
        model: Entity<AppUiModel>,
        theme: AppTheme,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let state = model.read(cx).state.clone();
        let make_input =
            |placeholder: &'static str, window: &mut Window, cx: &mut gpui::Context<Self>| {
                cx.new(|cx| {
                    components::TextInput::new(
                        components::TextInputOptions {
                            placeholder: placeholder.into(),
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                })
            };
        let language = crate::localization::Language::current(cx);
        let squash_input = make_input(
            language.text("Squash commit message", "壓縮提交訊息"),
            window,
            cx,
        );
        let filter_input = make_input(
            language.text("Filter target branches…", "篩選目標分支…"),
            window,
            cx,
        );
        let branch_status_filter_input = make_input(
            language.text("Filter branches… (/)", "篩選分支名稱… (/)"),
            window,
            cx,
        );
        let subscriptions = [
            cx.observe(&model, |this, model, cx| {
                let next = &model.read(cx).state;
                let windows_changed =
                    this.state.finish_window_revision != next.finish_window_revision;
                this.state = next.clone();
                this.drop_orphaned_plan();
                let Some((repo_id, _)) = this.route.as_ref() else {
                    if this
                        .worktree_finish_setup
                        .as_ref()
                        .is_some_and(|draft| !draft.belongs_to(&this.state))
                    {
                        this.park_plan();
                    }
                    return;
                };
                if Some(*repo_id) != this.state.active_repo
                    || !this.state.repos.iter().any(|repo| repo.id == *repo_id)
                {
                    this.park_plan();
                    this.focus_return = None;
                    this.close(cx);
                    return;
                }
                setup::sync_pending_setup(this, windows_changed, cx);
                sequence::discard_outdated(this);
                if let Some((repo_id, WorktreePopoverKind::BranchStatus)) = this.route.clone() {
                    branch_status::sync(this, repo_id, cx);
                    branch_status::finish_action::sync_pending(this, repo_id, cx);
                }
                cx.notify();
            }),
            cx.observe(&filter_input, |this, _, cx| {
                if this.worktree_finish_setup.is_some() || this.branch_status.is_some() {
                    cx.notify();
                }
            }),
            cx.observe(&branch_status_filter_input, |this, _, cx| {
                if let Some((repo_id, WorktreePopoverKind::BranchStatus)) = this.route.clone() {
                    branch_status::reconcile_selected_branch(this, repo_id, cx);
                    cx.notify();
                }
            }),
        ];
        Self {
            root_view,
            state,
            store: store.into(),
            theme,
            route: None,
            worktree_finish_setup: None,
            parked_plans: HashMap::new(),
            return_to_worktrees: false,
            inspection: None,
            simulation: None,
            branch_status: None,
            worktree_finish_squash_input: squash_input,
            worktree_finish_target_filter_input: filter_input,
            branch_status_filter_input,
            branch_status_list_scroll: ScrollHandle::new(),
            branch_status_detail_scroll: ScrollHandle::new(),
            selected_path: None,
            agent_poll: None,
            focus: cx.focus_handle(),
            target_picker_focus: cx.focus_handle(),
            sources_scroll: ScrollHandle::new(),
            focus_return: None,
            window: window.window_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(in crate::view) fn open(
        &mut self,
        repo_id: RepoId,
        kind: WorktreePopoverKind,
        focus_return: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.state.active_repo != Some(repo_id) {
            return;
        }
        // A second setup cannot run while this repository is busy. Reopen
        // the existing queue instead of presenting a disabled confirmation.
        let kind = if matches!(kind, WorktreePopoverKind::FinishSetup { .. })
            && let Some(run) = self
                .state
                .worktree_finish_run_for_repo(repo_id)
                .filter(|run| run.is_active())
        {
            WorktreePopoverKind::FinishQueue { run_id: run.id }
        } else {
            kind
        };
        let was_open = self.route.is_some();
        if was_open
            && self
                .route
                .as_ref()
                .is_some_and(|(id, old)| *id == repo_id && old == &kind)
        {
            window.focus(&self.focus, cx);
            return;
        }
        if !was_open {
            self.focus_return = focus_return;
        }
        // A source comparison hides the workspace without discarding its draft.
        if !was_open
            && matches!(&kind, WorktreePopoverKind::FinishSetup { preselected, target: None, mode: None } if preselected.is_empty())
            && let Some(draft) = self
                .worktree_finish_setup
                .as_mut()
                .filter(|d| d.repo_id == repo_id)
        {
            draft.refresh_after_comparison();
            self.route = Some((repo_id, kind));
            setup::trigger_preview_if_needed(self);
        } else {
            // Another entry, open or hidden behind a comparison, resumes
            // the plan rather than replacing it.
            self.park_plan();
            self.show(repo_id, kind, cx);
        }
        window.focus(&self.focus, cx);
        if !was_open {
            cx.emit(VisibilityChanged);
        }
        cx.notify();
    }

    /// Switches an open workspace to another route without a window, for a
    /// switch made by a model change rather than a click.
    pub(in crate::view) fn show_in_place(
        &mut self,
        repo_id: RepoId,
        kind: WorktreePopoverKind,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.route.is_none() || self.state.active_repo != Some(repo_id) {
            return;
        }
        self.show(repo_id, kind, cx);
        // The control that had focus may be gone with the old route.
        let (handle, focus) = (self.window, self.focus.clone());
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| window.focus(&focus, cx));
        });
        cx.notify();
    }

    fn show(&mut self, repo_id: RepoId, kind: WorktreePopoverKind, cx: &mut gpui::Context<Self>) {
        self.route = Some((repo_id, kind.clone()));
        self.worktree_finish_setup = None;
        self.inspection = None;
        self.simulation = None;
        self.branch_status = None;
        self.selected_path = None;
        self.sources_scroll = ScrollHandle::new();
        self.agent_poll = None;
        if kind == WorktreePopoverKind::BranchStatus {
            self.branch_status_filter_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
            self.branch_status_list_scroll = ScrollHandle::new();
            self.branch_status_detail_scroll = ScrollHandle::new();
            self.branch_status = Some(branch_status::BranchStatusDraft::default());
            branch_status::sync(self, repo_id, cx);
        }
        if let WorktreePopoverKind::FinishSetup {
            preselected,
            target,
            mode,
        } = kind
        {
            setup::prepare_setup_draft(self, repo_id, &preselected, target, mode, cx);
        }
    }

    fn open_queue(
        &mut self,
        repo_id: RepoId,
        run_id: WorktreeFinishRunId,
        cx: &mut gpui::Context<Self>,
    ) {
        self.route = Some((repo_id, WorktreePopoverKind::FinishQueue { run_id }));
        self.worktree_finish_setup = None;
        self.inspection = None;
        self.simulation = None;
        self.branch_status = None;
        self.selected_path = None;
        self.sources_scroll = ScrollHandle::new();
        self.agent_poll = None;
        cx.notify();
    }

    pub(in crate::view) fn back(&mut self, cx: &mut gpui::Context<Self>) {
        if self.inspection.take().is_some() {
            cx.notify();
        } else {
            self.park_plan();
            self.close_to_worktrees(cx);
        }
    }

    /// Keeps the open plan for its repository, so a later Finish in any of
    /// its checkouts resumes it. A queue has nothing to keep: its run stays
    /// in the store.
    pub(in crate::view) fn park_plan(&mut self) {
        let Some(draft) = self.worktree_finish_setup.take() else {
            return;
        };
        // An empty plan has nothing to resume.
        if !draft.rows.iter().any(|row| row.selected) {
            return;
        }
        // Kept from the draft, since its checkout may be closed by now; a
        // draft made before the Git directory was known asks again.
        let Some(common_dir) = draft.common_dir.clone().or_else(|| {
            self.state
                .repos
                .iter()
                .find(|repo| repo.id == draft.repo_id)
                .and_then(|repo| repo.common_dir.clone())
        }) else {
            return;
        };
        let selected_path = self.selected_path.take();
        self.parked_plans.insert(
            common_dir,
            ParkedPlan {
                draft,
                selected_path,
            },
        );
    }

    fn drop_orphaned_plan(&mut self) {
        let repos = &self.state.repos;
        self.parked_plans.retain(|dir, _| {
            repos
                .iter()
                .any(|repo| repo.common_dir.as_ref() == Some(dir))
        });
    }

    /// The number of sources in the plan for `repo_id`'s repository: open,
    /// hidden behind a comparison or parked; `None` when it has no plan.
    pub(in crate::view) fn plan_sources(&self, repo_id: RepoId) -> Option<usize> {
        if let Some(draft) = &self.worktree_finish_setup
            && draft.repo_id == repo_id
        {
            return Some(draft.selected_requests().len());
        }
        let common_dir = self
            .state
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)?
            .common_dir
            .as_ref()?;
        self.parked_plans
            .get(common_dir)
            .map(|plan| plan.draft.selected_requests().len())
    }

    /// True while the plan or the queue fills the canvas, which the window
    /// presents as the Worktrees page.
    pub(in crate::view) fn shows_plan_or_queue(&self) -> bool {
        matches!(
            self.route,
            Some((
                _,
                WorktreePopoverKind::FinishSetup { .. } | WorktreePopoverKind::FinishQueue { .. }
            ))
        )
    }

    /// What the Worktrees tab adds to its label while the plan or the queue
    /// fills the canvas: the plan's source count, or the queue's settled
    /// sources out of all.
    pub(in crate::view) fn tab_note(&self, language: Language) -> Option<String> {
        match self.route.as_ref()? {
            (repo_id, WorktreePopoverKind::FinishSetup { .. }) => {
                let count = self.plan_sources(*repo_id)?;
                Some(match language {
                    Language::English => format!("Plan {count}"),
                    Language::TraditionalChinese => format!("計畫 {count}"),
                })
            }
            (_, WorktreePopoverKind::FinishQueue { run_id }) => {
                let run = self
                    .state
                    .worktree_finish_runs
                    .iter()
                    .find(|run| run.id == *run_id)?;
                Some(progress(run))
            }
            _ => None,
        }
    }

    /// Leaves for another view: an open plan is kept for later, and focus
    /// stays where the new view puts it.
    pub(in crate::view) fn leave_for_navigation(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.shows_plan_or_queue() {
            return;
        }
        self.park_plan();
        self.focus_return = None;
        self.close(cx);
    }

    /// Explicit Cancel discards the draft. Navigation parks it before closing.
    pub(in crate::view) fn close_to_worktrees(&mut self, cx: &mut gpui::Context<Self>) {
        self.return_to_worktrees = self.shows_plan_or_queue();
        if self.return_to_worktrees {
            self.focus_return = None;
        }
        self.close(cx);
    }

    pub(in crate::view) fn close(&mut self, cx: &mut gpui::Context<Self>) {
        if self.route.take().is_none() {
            return;
        }
        self.worktree_finish_setup = None;
        self.inspection = None;
        self.simulation = None;
        self.branch_status = None;
        self.selected_path = None;
        self.sources_scroll = ScrollHandle::new();
        self.agent_poll = None;
        if let Some(focus) = self.focus_return.take() {
            let handle = self.window;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| window.focus(&focus, cx));
            });
        }
        cx.emit(VisibilityChanged);
        cx.notify();
    }
}

impl Render for WorktreeFinishView {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let panel = match self.route.as_ref() {
            Some((id, WorktreePopoverKind::FinishSetup { .. })) => {
                let id = *id;
                if self
                    .inspection
                    .as_ref()
                    .is_some_and(|inspection| !inspection.current(self))
                {
                    self.inspection = None;
                }
                if let Some(inspection) = self.inspection.as_ref() {
                    inspection.panel(self.theme, cx)
                } else {
                    setup::panel(self, id, cx)
                }
            }
            Some((id, WorktreePopoverKind::BranchStatus)) => branch_status::panel(self, *id, cx),
            Some((id, WorktreePopoverKind::FinishQueue { run_id })) => {
                queue::panel(self, *id, *run_id, cx)
            }
            _ => div(),
        };
        div()
            .id("worktree_finish_workspace")
            .debug_selector(|| "worktree_finish_workspace".into())
            .key_context("WorktreeFinish")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.inspection.is_some() {
                    if event.keystroke.key == "escape"
                        && event.keystroke.modifiers == gpui::Modifiers::default()
                    {
                        this.back(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                // The row menu does not take focus, so its Escape lands
                // here; it closes the menu, not the plan.
                if event.keystroke.key == "escape"
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && this
                        .worktree_finish_setup
                        .as_ref()
                        .is_some_and(|draft| draft.verb_menu.is_some())
                {
                    plan::close_verb_menu(this, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if setup::handle_source_key(this, event, window, cx)
                    || keyboard::navigate(this, event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if branch_status::handle_key_down(this, event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                {
                    this.back(cx);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(self.theme.colors.surface.canvas)
            .child(panel)
    }
}
