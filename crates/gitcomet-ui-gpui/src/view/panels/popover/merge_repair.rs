//! Keep a failed merge's diagnostic after its command-log acknowledgement.
//! Both the Git activity and error dialogs act on that same worktree.
use super::*;
use crate::localization::Language;
use gitcomet_state::model::{CommandLogEntry, CommandLogKind};
use std::time::SystemTime;

pub(super) struct MergeRepair {
    lifetime: u64,
    head: Option<CommitId>,
    failed_at: SystemTime,
    operation: Option<GitOperationId>,
    summary: String,
    diagnostic: String,
    phase: Phase,
}

enum Phase {
    Ready,
    Running,
    Replied(String),
    Failed(String),
}

impl MergeRepair {
    fn new(repo: &RepoState, entry: &CommandLogEntry) -> Option<Self> {
        if entry.ok
            || entry.handled_by_prompt
            || !(matches!(entry.kind, CommandLogKind::Merge | CommandLogKind::Pull)
                || entry.command == "Commit")
        {
            return None;
        }
        let mut diagnostic = format!(
            "{}\n{}\n{}\n{}",
            entry.command, entry.summary, entry.stdout, entry.stderr
        );
        if let Some(operation) = entry
            .hook_operation_id
            .and_then(|id| repo.feedback.hook_activity.iter().find(|op| op.id == id))
        {
            diagnostic.push('\n');
            diagnostic.push_str(&operation.combined_output());
        }
        Some(Self {
            lifetime: repo.lifetime(),
            head: repo.head_commit.clone(),
            failed_at: entry.time,
            operation: entry.hook_operation_id,
            summary: entry.summary.clone(),
            diagnostic,
            phase: Phase::Ready,
        })
    }

    fn current(&self, repo: &RepoState) -> bool {
        repo.lifetime() == self.lifetime
            && repo.has_working_tree()
            && merge_in_progress(repo)
            && self
                .head
                .as_ref()
                .is_none_or(|head| repo.head_commit.as_ref() == Some(head))
    }

    fn result(&self) -> Option<&str> {
        match &self.phase {
            Phase::Replied(text) | Phase::Failed(text) => Some(text),
            _ => None,
        }
    }

    fn busy(&self, repo: &RepoState) -> bool {
        matches!(self.phase, Phase::Running)
            || repo.local_actions_in_flight > 0
            || repo.worktree_pull_in_flight > 0
            || repo.commit_in_flight > 0
    }
}

impl PopoverHost {
    pub(in crate::view) fn record_merge_failure(
        &mut self,
        repo: &RepoState,
        entry: &CommandLogEntry,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(failure) = MergeRepair::new(repo, entry)
            && !self.merge_repairs.get(&repo.id).is_some_and(|old| {
                old.lifetime == repo.lifetime() && matches!(old.phase, Phase::Running)
            })
        {
            self.merge_repairs.insert(repo.id, failure);
            cx.notify();
        }
    }

    pub(in crate::view) fn retain_open_merge_repairs(&mut self, state: &AppState) {
        self.merge_repairs.retain(|id, repair| {
            state
                .repos
                .iter()
                .any(|repo| repo.id == *id && repo.lifetime() == repair.lifetime)
        });
    }

    pub(super) fn merge_repair_result(
        &self,
        repo_id: RepoId,
        operation: GitOperationId,
    ) -> Option<&str> {
        self.merge_repairs
            .get(&repo_id)
            .filter(|repair| repair.operation == Some(operation))?
            .result()
    }

    pub(super) fn merge_repair_button(
        &self,
        repo_id: RepoId,
        operation: GitOperationId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        self.merge_repairs
            .get(&repo_id)
            .filter(|repair| repair.operation == Some(operation))?;
        self.repair_button(repo_id, cx)
    }

    pub(super) fn merge_repair_notice_result(&self, notice: &ErrorNotice) -> Option<&str> {
        self.merge_repairs
            .get(&notice.repo_id?)
            .filter(|repair| repair.summary == notice.message)?
            .result()
    }

    pub(super) fn merge_repair_notice_button(
        &self,
        notice: &ErrorNotice,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let repo_id = notice.repo_id?;
        self.merge_repairs
            .get(&repo_id)
            .filter(|repair| repair.summary == notice.message)?;
        self.repair_button(repo_id, cx)
    }

    fn repair_button(&self, repo_id: RepoId, cx: &mut gpui::Context<Self>) -> Option<AnyElement> {
        let repair = self.merge_repairs.get(&repo_id)?;
        let repo = self
            .state
            .repos
            .iter()
            .find(|repo| repo.id == repo_id && repair.current(repo))?;
        let language = Language::current(cx);
        let label = match repair.phase {
            Phase::Ready => language.text("Repair with AI", "請 AI 修復"),
            Phase::Running => language.text("AI repair in progress…", "AI 正在修復…"),
            Phase::Replied(_) => language.text("Review merge", "檢視合併"),
            Phase::Failed(_) => language.text("Retry AI repair", "重試 AI 修復"),
        };
        let failed_at = repair.failed_at;
        Some(
            components::Button::new("merge_repair", label)
                .style(components::ButtonStyle::Outlined)
                .disabled(
                    repair.busy(repo)
                        || self.state.worktree_finish_blocks_workdir_mutation(repo_id),
                )
                .on_click(self.theme, cx, move |this, _e, window, cx| {
                    this.run_merge_repair(repo_id, failed_at, window, cx);
                })
                .debug_selector(|| "merge_repair".to_string())
                .into_any_element(),
        )
    }

    fn run_merge_repair(
        &mut self,
        repo_id: RepoId,
        failed_at: SystemTime,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repair) = self.merge_repairs.get_mut(&repo_id) else {
            return;
        };
        let Some(state) = self.history_store.snapshot() else {
            return;
        };
        let Some(repo) = state
            .repos
            .iter()
            .find(|repo| repo.id == repo_id && repair.current(repo))
        else {
            return;
        };
        if failed_at != repair.failed_at
            || repair.busy(repo)
            || state.worktree_finish_blocks_workdir_mutation(repo_id)
        {
            return;
        }
        if matches!(repair.phase, Phase::Replied(_)) {
            self.close_popover(cx);
            self.root_view
                .request(RootRequest::ReviewLocalChanges(repo_id), Some(window), cx);
            return;
        }
        repair.phase = Phase::Running;
        let lifetime = repair.lifetime;
        let head = repair.head.clone();
        let diagnostic = repair.diagnostic.clone();
        let workdir = repo.spec.workdir.clone();
        let store = self.history_store.clone();
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || {
                gitcomet_state::store::orca_merge_repair::repair_merge(
                    &workdir,
                    &diagnostic,
                    failed_at,
                    head.as_ref().map(|id| id.0.as_ref()),
                )
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let Some(repair) = this
                    .merge_repairs
                    .get_mut(&repo_id)
                    .filter(|r| r.failed_at == failed_at && r.lifetime == lifetime)
                else {
                    return;
                };
                if !store.snapshot().is_some_and(|state| {
                    state
                        .repos
                        .iter()
                        .any(|r| r.id == repo_id && r.lifetime() == lifetime)
                }) {
                    return;
                }
                let language = Language::current(cx);
                let (phase, kind, summary) = match result {
                    Ok(reply) => (
                        Phase::Replied(reply),
                        components::ToastKind::Success,
                        language.text(
                            "AI replied. Review the merge before committing.",
                            "AI 已回覆，請檢視合併內容再提交。",
                        ),
                    ),
                    Err(err) => (
                        Phase::Failed(err),
                        components::ToastKind::Warning,
                        language.text(
                            "AI repair could not finish. See the failure details.",
                            "AI 修復未完成，請查看失敗詳情。",
                        ),
                    ),
                };
                repair.phase = phase;
                store.dispatch(Msg::RepoExternallyChanged {
                    repo_id,
                    change: gitcomet_state::msg::RepoExternalChange::all(),
                });
                let _ = this
                    .root_view
                    .update(cx, |root, cx| root.push_toast(kind, summary.into(), cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitcomet_core::domain::RepoSpec;
    use gitcomet_state::model::CommandSource;

    fn repo() -> RepoState {
        let mut repo = RepoState::new_opening(
            RepoId(1),
            RepoSpec {
                workdir: "/test/main".into(),
            },
        );
        repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
        repo
    }

    fn failure(kind: CommandLogKind, command: &str) -> CommandLogEntry {
        CommandLogEntry {
            source: CommandSource::User,
            time: SystemTime::now(),
            ok: false,
            kind,
            command: command.into(),
            summary: "failure".into(),
            stdout: "".into(),
            stderr: "base_head".into(),
            announce_success: false,
            handled_by_prompt: false,
            failure_id: None,
            hook_operation_id: Some(GitOperationId(7)),
        }
    }

    #[test]
    fn merge_repair_retains_only_eligible_failures() {
        let repo = repo();
        for (kind, command) in [
            (CommandLogKind::Merge, "Merge"),
            (CommandLogKind::Pull, "Pull"),
            (CommandLogKind::Other, "Commit"),
        ] {
            let entry = failure(kind, command);
            let repair = MergeRepair::new(&repo, &entry).expect("merge operation");
            assert_eq!(repair.operation, entry.hook_operation_id);
            assert!(repair.diagnostic.contains("base_head"));
        }
        for command in ["Abort merge", "Push after commit", "Amend"] {
            assert!(MergeRepair::new(&repo, &failure(CommandLogKind::Other, command)).is_none());
        }
        let mut entry = failure(CommandLogKind::Merge, "Merge");
        entry.handled_by_prompt = true;
        assert!(MergeRepair::new(&repo, &entry).is_none());
        entry.handled_by_prompt = false;
        entry.ok = true;
        assert!(MergeRepair::new(&repo, &entry).is_none());
    }

    #[test]
    fn merge_repair_waits_for_pending_merge_and_tracks_head_and_lifetime() {
        let mut current = repo();
        current.head_commit = Some(CommitId("first".into()));
        let mut repair =
            MergeRepair::new(&current, &failure(CommandLogKind::Merge, "Merge")).unwrap();
        assert!(!repair.current(&current));
        current.merge_commit_message = Loadable::Ready(Some("Merge topic".into()));
        assert!(repair.current(&current));
        assert!(!repair.busy(&current));
        current.worktree_pull_in_flight = 1;
        assert!(repair.busy(&current));
        current.worktree_pull_in_flight = 0;
        repair.phase = Phase::Running;
        assert!(repair.busy(&current));
        let mut reopened = repo();
        reopened.head_commit = current.head_commit.clone();
        reopened.merge_commit_message = current.merge_commit_message.clone();
        assert!(!repair.current(&reopened));
        current.head_commit = Some(CommitId("another".into()));
        assert!(!repair.current(&current));
    }
}
