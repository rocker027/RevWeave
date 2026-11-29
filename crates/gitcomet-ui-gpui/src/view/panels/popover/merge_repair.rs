//! Keep a repair with its failed operation after the command log is acknowledged.
use super::*;
use crate::localization::Language;
use gitcomet_state::model::{
    BranchExistsPromptState, CommandLogEntry, CommandLogKind, RemoteOverwriteContext,
};
use gitcomet_state::store::orca_merge_repair;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum RepairKind {
    Merge,
    RemoteOverwrite,
}

type RepairKey = (RepoId, RepairKind);

pub(super) struct MergeRepair {
    lifetime: u64,
    head: Option<CommitId>,
    overwrite: Option<Arc<RemoteOverwriteContext>>,
    failed_at: SystemTime,
    operation: Option<GitOperationId>,
    summary: String,
    diagnostic: String,
    report: Option<String>,
    phase: Phase,
    // Check MERGE_HEAD off the render thread when reopening the merge panel.
    panel_checked_rev: Option<u64>,
    checking_panel: bool,
}

enum Phase {
    Ready,
    Running {
        since: SystemTime,
        workdir: std::path::PathBuf,
    },
    Failed(String),
}

impl MergeRepair {
    fn pending(repo: &RepoState) -> Self {
        let message = repo
            .merge_commit_message
            .ready()
            .and_then(Option::as_deref)
            .unwrap_or_default();
        let diagnostic = format!(
            "使用者從合併工具列要求修復待完成的合併。請查看目前的 Git 狀態、合併衝突與 hook 的診斷。\n合併訊息：{message}"
        );
        Self {
            lifetime: repo.lifetime(),
            head: repo.head_commit.clone(),
            overwrite: None,
            failed_at: SystemTime::now(),
            operation: None,
            summary: String::new(),
            diagnostic,
            report: None,
            phase: Phase::Ready,
            panel_checked_rev: None,
            checking_panel: false,
        }
    }

    fn new(repo: &RepoState, entry: &CommandLogEntry) -> Option<Self> {
        if entry.ok || entry.handled_by_prompt {
            return None;
        }
        let overwrite = match &entry.kind {
            CommandLogKind::RemoteOverwrite(context) => Some(Arc::clone(context)),
            CommandLogKind::Merge | CommandLogKind::Pull => None,
            CommandLogKind::Other if entry.command == "Commit" => None,
            _ => return None,
        };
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
            overwrite,
            failed_at: entry.time,
            operation: entry.hook_operation_id,
            summary: entry.summary.clone(),
            diagnostic,
            report: None,
            phase: Phase::Ready,
            panel_checked_rev: None,
            checking_panel: false,
        })
    }

    fn kind(&self) -> RepairKind {
        if self.overwrite.is_some() {
            RepairKind::RemoteOverwrite
        } else {
            RepairKind::Merge
        }
    }

    fn workdir<'a>(&'a self, repo: &'a RepoState) -> &'a std::path::Path {
        self.overwrite
            .as_ref()
            .map_or(&repo.spec.workdir, |ctx| &ctx.workdir)
    }

    fn current(&self, repo: &RepoState) -> bool {
        repo.lifetime() == self.lifetime
            && repo.has_working_tree()
            && (self.overwrite.is_some()
                || (merge_in_progress(repo)
                    && self
                        .head
                        .as_ref()
                        .is_none_or(|head| repo.head_commit.as_ref() == Some(head))))
    }

    fn apply_panel_check(
        &mut self,
        repo: &RepoState,
        revision: u64,
        head: Option<&CommitId>,
        replaced_at: Option<SystemTime>,
        report: Option<String>,
    ) {
        self.checking_panel = false;
        if !self.current(repo)
            || repo.merge_message_rev != revision
            || repo.head_commit.as_ref() != head
        {
            return;
        }
        if let Some(at) = replaced_at {
            *self = Self::pending(repo);
            self.failed_at = at;
        }
        self.panel_checked_rev = Some(revision);
        if let Some(report) = report {
            self.report = Some(report);
        }
    }

    fn result(&self) -> Option<&str> {
        match &self.phase {
            Phase::Failed(text) => Some(text),
            _ => self.report.as_deref(),
        }
    }

    fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    fn offers_new_chat(&self) -> bool {
        matches!(&self.phase, Phase::Failed(error) if orca_merge_repair::offers_new_chat(error))
    }

    fn incorporate(&mut self, new: Self, repo: &RepoState, commit: bool) {
        // A failed second commit has a fresh diagnostic but still belongs to
        // the same conversation. An unrelated merge starts with a clean panel.
        let follow_up = self.current(repo)
            && self.overwrite == new.overwrite
            && (commit || self.overwrite.is_some());
        let report = if follow_up { self.report.take() } else { None };
        let running = self.running() && self.lifetime == new.lifetime;
        let phase = std::mem::replace(&mut self.phase, Phase::Ready);
        *self = new;
        self.report = report;
        if running {
            self.phase = phase;
        }
    }
}

impl PopoverHost {
    #[cfg(test)]
    pub(in crate::view) fn receive_overwrite_report_for_test(
        &mut self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) {
        self.merge_repairs
            .get_mut(&(repo_id, RepairKind::RemoteOverwrite))
            .expect("overwrite repair")
            .report = Some("Verified hook repair".to_owned());
        cx.notify();
    }

    pub(in crate::view) fn record_merge_failure(
        &mut self,
        repo: &RepoState,
        entry: &CommandLogEntry,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(new) = MergeRepair::new(repo, entry) {
            let key = (repo.id, new.kind());
            if let Some(old) = self.merge_repairs.get_mut(&key) {
                old.incorporate(new, repo, entry.command == "Commit");
            } else {
                self.merge_repairs.insert(key, new);
            }
            cx.notify();
        }
    }

    pub(in crate::view) fn retain_open_merge_repairs(&mut self, state: &AppState) {
        self.merge_repairs.retain(|(id, _), repair| {
            state
                .repos
                .iter()
                .any(|repo| repo.id == *id && repo.lifetime() == repair.lifetime)
        });
    }

    fn matching_repair(
        &self,
        repo_id: RepoId,
        test: impl Fn(&MergeRepair) -> bool,
    ) -> Option<RepairKey> {
        [RepairKind::Merge, RepairKind::RemoteOverwrite]
            .into_iter()
            .map(|kind| (repo_id, kind))
            .filter_map(|key| {
                self.merge_repairs
                    .get(&key)
                    .filter(|repair| test(repair))
                    .map(|repair| (key, repair.failed_at))
            })
            .max_by_key(|(_, time)| *time)
            .map(|(key, _)| key)
    }

    pub(super) fn merge_repair_result(
        &self,
        repo_id: RepoId,
        operation: GitOperationId,
    ) -> Option<&str> {
        let key = self.matching_repair(repo_id, |r| r.operation == Some(operation))?;
        self.merge_repairs.get(&key)?.result()
    }

    pub(super) fn repair_operation_actions(
        &self,
        repo_id: RepoId,
        operation: GitOperationId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.matching_repair(repo_id, |r| r.operation == Some(operation))?;
        self.repair_actions(key, cx)
    }

    pub(super) fn merge_repair_notice_result(&self, notice: &ErrorNotice) -> Option<&str> {
        let key = self.matching_repair(notice.repo_id?, |r| r.summary == notice.message)?;
        self.merge_repairs.get(&key)?.result()
    }

    pub(super) fn repair_notice_actions(
        &self,
        notice: &ErrorNotice,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.matching_repair(notice.repo_id?, |r| r.summary == notice.message)?;
        self.repair_actions(key, cx)
    }

    fn repair_blocked(&self, key: RepairKey, state: &AppState) -> bool {
        let Some(repo) = state.repos.iter().find(|r| r.id == key.0) else {
            return true;
        };
        let Some(repair) = self.merge_repairs.get(&key).filter(|r| r.current(repo)) else {
            return true;
        };
        let workdir = repair.workdir(repo);
        let blocked = |repo: &RepoState| {
            repo.local_actions_in_flight > 0
                || repo.git_operation_in_flight()
                || state.worktree_finish_blocks_workdir_mutation(repo.id)
        };
        blocked(repo)
            || repair.running()
            || repair.checking_panel
            || (workdir != repo.spec.workdir && state.worktree_finish_owns_workdir(workdir))
            || repair.overwrite.as_ref().is_some_and(|ctx| {
                state.worktree_finish_protects_branch(repo.id, &ctx.local_branch)
            })
            || state
                .repos
                .iter()
                .filter(|r| r.id != repo.id && r.spec.workdir == workdir)
                .any(blocked)
            || self.merge_repairs.values().any(|other| {
                matches!(&other.phase, Phase::Running { workdir: active, .. } if active == workdir)
            })
    }

    fn repair_actions(&self, key: RepairKey, cx: &mut gpui::Context<Self>) -> Option<AnyElement> {
        let repair = self.merge_repairs.get(&key)?;
        self.state
            .repos
            .iter()
            .find(|repo| repo.id == key.0 && repair.current(repo))?;
        let language = Language::current(cx);
        let new_chat = repair.offers_new_chat();
        let label = match &repair.phase {
            Phase::Failed(_) if new_chat => {
                language.text("Repair in a new conversation", "改用新對話修復")
            }
            Phase::Running { .. } => language.text("AI repair in progress…", "AI 正在修復…"),
            Phase::Failed(_) => language.text("Retry AI repair", "重試 AI 修復"),
            _ if repair.report.is_some() => language.text("Continue AI repair", "繼續修復"),
            _ => language.text("Repair with AI", "請 AI 修復"),
        };
        let failed_at = repair.failed_at;
        let disabled = self.repair_blocked(key, &self.state);
        let mut actions = div().flex().flex_wrap().items_center().gap_2().child(
            components::Button::new("merge_repair", label)
                .style(components::ButtonStyle::Outlined)
                .disabled(disabled)
                .on_click(self.theme, cx, move |this, _e, _window, cx| {
                    this.run_repair(key, failed_at, new_chat, cx);
                })
                .debug_selector(|| "merge_repair".to_owned()),
        );
        if repair.report.is_some() {
            let review = match key.1 {
                RepairKind::Merge => language.text("Review merge", "檢視合併"),
                RepairKind::RemoteOverwrite => language.text("Review overwrite…", "重新確認覆寫…"),
            };
            actions = actions.child(
                components::Button::new("repair_review", review)
                    .style(components::ButtonStyle::Outlined)
                    .disabled(disabled)
                    .on_click(self.theme, cx, move |this, _e, window, cx| {
                        this.review_repair(key, failed_at, window, cx);
                    })
                    .debug_selector(|| "repair_review".to_owned()),
            );
        }
        if key.1 == RepairKind::Merge
            && matches!(repair.phase, Phase::Failed(_))
            && !matches!(self.popover, Some(PopoverKind::MergeRepair { .. }))
        {
            // A retained error can belong to a merge Git has since replaced.
            // The toolbar panel rechecks MERGE_HEAD before reusing its context.
            actions = actions.child(
                components::Button::new(
                    "repair_current_merge",
                    language.text("Inspect current merge", "查看目前合併"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(self.theme, cx, move |this, _event, window, cx| {
                    this.open_popover_centered(
                        PopoverKind::MergeRepair { repo_id: key.0 },
                        window,
                        cx,
                    );
                }),
            );
        }
        if let Some(context) = &repair.overwrite {
            let workdir = context.workdir.clone();
            let open_repo = self
                .state
                .repos
                .iter()
                .find(|repo| repo.spec.workdir == workdir)
                .map(|r| r.id);
            let label = if open_repo.is_some() {
                language.text("Review working tree", "檢視工作樹變更")
            } else {
                language.text("Open working tree", "開啟工作樹")
            };
            actions = actions.child(
                components::Button::new("repair_review_worktree", label)
                    .style(components::ButtonStyle::Outlined)
                    .on_click(self.theme, cx, move |this, _e, window, cx| {
                        this.close_popover(cx);
                        let request = match open_repo {
                            Some(repo_id) => RootRequest::ReviewLocalChanges(repo_id),
                            None => RootRequest::OpenRepoPath(workdir.clone()),
                        };
                        this.root_view.request(request, Some(window), cx);
                    })
                    .debug_selector(|| "repair_review_worktree".to_owned()),
            );
            let note = language.text(
                "Git may have updated the working tree and index. Review the changes before confirming the overwrite.",
                "Git 可能已更新工作樹和暫存區，請檢視變更後再確認覆寫。",
            );
            return Some(
                div()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(self.theme.ui_text(12.0))
                            .text_color(self.theme.colors.foreground.secondary)
                            .child(note),
                    )
                    .child(actions)
                    .into_any_element(),
            );
        }
        Some(actions.into_any_element())
    }

    fn review_repair(
        &mut self,
        key: RepairKey,
        failed_at: SystemTime,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(state) = self.history_store.snapshot() else {
            return;
        };
        if self.repair_blocked(key, &state) {
            return;
        }
        let Some(repair) = self
            .merge_repairs
            .get(&key)
            .filter(|r| r.failed_at == failed_at && r.report.is_some())
        else {
            return;
        };
        if let Some(context) = repair.overwrite.clone() {
            self.close_popover(cx);
            self.history_store.dispatch(Msg::ShowBranchExistsPrompt {
                prompt: BranchExistsPromptState::for_remote_overwrite(key.0, context),
            });
        } else {
            self.close_popover(cx);
            self.root_view
                .request(RootRequest::ReviewLocalChanges(key.0), Some(window), cx);
        }
    }

    fn run_repair(
        &mut self,
        key: RepairKey,
        failed_at: SystemTime,
        new_chat: bool,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(state) = self.history_store.snapshot() else {
            return;
        };
        if self.repair_blocked(key, &state) {
            return;
        }
        let Some(repair) = self
            .merge_repairs
            .get_mut(&key)
            .filter(|r| r.failed_at == failed_at && r.offers_new_chat() == new_chat)
        else {
            return;
        };
        let Some(repo) = state.repos.iter().find(|r| r.id == key.0) else {
            return;
        };
        let lifetime = repair.lifetime;
        let head = repair.head.clone();
        let diagnostic = repair.diagnostic.clone();
        let overwrite = repair.overwrite.clone();
        let workdir = repair.workdir(repo).to_owned();
        repair.phase = Phase::Running {
            since: failed_at,
            workdir: workdir.clone(),
        };
        let refresh_path = workdir.clone();
        let store = self.history_store.clone();
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || {
                if let Some(context) = overwrite {
                    if new_chat {
                        orca_merge_repair::repair_remote_overwrite_with_new_chat(
                            &context,
                            &diagnostic,
                        )
                    } else {
                        orca_merge_repair::repair_remote_overwrite(&context, &diagnostic)
                    }
                } else {
                    let repair = if new_chat {
                        orca_merge_repair::repair_merge_with_new_chat
                    } else {
                        orca_merge_repair::repair_merge
                    };
                    repair(
                        &workdir,
                        &diagnostic,
                        failed_at,
                        head.as_ref().map(|id| id.0.as_ref()),
                    )
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = store.snapshot() else {
                    return;
                };
                // A redirected overwrite may have edited another open tab.
                for r in &state.repos {
                    if (r.id == key.0 && r.lifetime() == lifetime) || r.spec.workdir == refresh_path
                    {
                        store.dispatch(Msg::RepoExternallyChanged {
                            repo_id: r.id,
                            change: gitcomet_state::msg::RepoExternalChange::all(),
                        });
                    }
                }
                let Some(repair) = this.merge_repairs.get_mut(&key).filter(|r| {
                    r.lifetime == lifetime
                        && matches!(r.phase, Phase::Running { since, .. } if since == failed_at)
                }) else {
                    return;
                };
                if !state
                    .repos
                    .iter()
                    .any(|r| r.id == key.0 && r.lifetime() == lifetime)
                {
                    return;
                }
                // A newer failure can arrive while Orca is replying. Keep its
                // diagnostic and wait for the user to send the new turn.
                if repair.failed_at != failed_at {
                    repair.phase = Phase::Ready;
                    cx.notify();
                    return;
                }
                let language = Language::current(cx);
                let (kind, summary) = match result {
                    Ok(reply) => {
                        repair.report = Some(reply);
                        repair.phase = Phase::Ready;
                        (
                            components::ToastKind::Success,
                            match key.1 {
                                RepairKind::Merge => language.text(
                                    "AI replied. Review the merge before committing.",
                                    "AI 已回覆，請檢視合併內容再提交。",
                                ),
                                RepairKind::RemoteOverwrite => language.text(
                                    "AI replied. Review the overwrite before retrying.",
                                    "AI 已回覆，請重新確認覆寫操作。",
                                ),
                            },
                        )
                    }
                    Err(err) => {
                        repair.phase = Phase::Failed(err);
                        (
                            components::ToastKind::Warning,
                            language.text(
                                "AI repair could not finish. See the failure details.",
                                "AI 修復未完成，請查看失敗詳情。",
                            ),
                        )
                    }
                };
                let _ = this
                    .root_view
                    .update(cx, |root, cx| root.push_toast(kind, summary.into(), cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn invalidate_merge_panel_check(&mut self, repo_id: RepoId) {
        if let Some(repair) = self.merge_repairs.get_mut(&(repo_id, RepairKind::Merge)) {
            repair.panel_checked_rev = None;
        }
    }

    fn prepare_merge_panel(&mut self, repo_id: RepoId, cx: &mut gpui::Context<Self>) {
        let Some(repo) = self
            .state
            .repos
            .iter()
            .find(|r| r.id == repo_id && r.has_working_tree() && merge_in_progress(r))
        else {
            return;
        };
        let key = (repo_id, RepairKind::Merge);
        let repair = self
            .merge_repairs
            .entry(key)
            .or_insert_with(|| MergeRepair::pending(repo));
        if repair.running() {
            return;
        }
        if !repair.current(repo) {
            *repair = MergeRepair::pending(repo);
        }
        let rev = repo.merge_message_rev;
        if repair.panel_checked_rev == Some(rev) || repair.checking_panel {
            return;
        }
        repair.checking_panel = true;
        let workdir = repo.spec.workdir.clone();
        let failed_at = repair.failed_at;
        let lifetime = repair.lifetime;
        let head = repo.head_commit.clone();
        let lookup_head = head.clone();
        let lookup = cx.background_executor().spawn(async move {
            let replaced_at = merge_started_after(&workdir, failed_at).then(SystemTime::now);
            let report = orca_merge_repair::saved_merge_report(
                &workdir,
                replaced_at.unwrap_or(failed_at),
                lookup_head.as_ref().map(|id| id.0.as_ref()),
            );
            (replaced_at, report)
        });
        cx.spawn(async move |this, cx| {
            let (replaced_at, report) = lookup.await;
            let _ = this.update(cx, |this, cx| {
                let Some(repair) = this
                    .merge_repairs
                    .get_mut(&key)
                    .filter(|r| r.failed_at == failed_at && r.lifetime == lifetime)
                else {
                    return;
                };
                if let Some(repo) = this.state.repos.iter().find(|r| r.id == repo_id) {
                    repair.apply_panel_check(repo, rev, head.as_ref(), replaced_at, report);
                } else {
                    repair.checking_panel = false;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn merge_started_after(workdir: &std::path::Path, failure_time: SystemTime) -> bool {
    gitcomet_core::path_utils::resolved_git_dir(workdir)
        .and_then(|dir| std::fs::metadata(dir.join("MERGE_HEAD")).ok())
        .and_then(|meta| meta.modified().ok())
        .is_some_and(|created| created > failure_time)
}

pub(super) fn panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    this.prepare_merge_panel(repo_id, cx);
    let language = Language::current(cx);
    let theme = this.theme;
    let key = (repo_id, RepairKind::Merge);
    let actions = this.repair_actions(key, cx);
    let repair = actions.as_ref().and_then(|_| this.merge_repairs.get(&key));
    let body = match repair {
        Some(r) if r.checking_panel => {
            language.text("Checking the pending merge…", "正在確認待完成的合併…")
        }
        Some(r) => r.result().unwrap_or_else(|| {
            if r.summary.is_empty() {
                language.text(
                    "AI can inspect this pending merge and repair the problem in this worktree.",
                    "AI 可以檢查這次待完成的合併，並在這個工作樹修復問題。",
                )
            } else {
                &r.summary
            }
        }),
        None => language.text(
            "There is no pending merge in this worktree.",
            "這個工作樹目前沒有待完成的合併。",
        ),
    }
    .to_owned();
    let scaled = popover_scaled_px_fn(cx);
    ConfirmDialog::new(
        language.text("AI merge repair", "AI 合併修復"),
        DIALOG_540_WIDTH,
    )
    .section(
        div()
            .id("merge_repair_body")
            .px_2()
            .py_1()
            .max_h(scaled(260.0))
            .overflow_y_scroll()
            .child(super::error_details::text(
                this,
                "pending_merge_report",
                body,
                true,
                cx,
            )),
    )
    .render(
        theme,
        cancel_button_labeled(
            "merge_repair_close",
            "merge_repair_close_hint",
            language.text("Close", "關閉"),
            theme,
        )
        .on_click(theme, cx, |this, _e, window, cx| {
            this.close_popover_and_restore_focus(window, cx)
        }),
        div().children(actions),
        cx,
    )
    .debug_selector(|| "merge_repair_panel".to_owned())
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
        assert!(!repair.running());
        repair.phase = Phase::Running {
            since: repair.failed_at,
            workdir: current.spec.workdir.clone(),
        };
        assert!(repair.running());
        let mut reopened = repo();
        reopened.head_commit = current.head_commit.clone();
        reopened.merge_commit_message = current.merge_commit_message.clone();
        assert!(!repair.current(&reopened));
        current.head_commit = Some(CommitId("another".into()));
        assert!(!repair.current(&current));
    }
    #[test]
    fn pending_merge_without_a_command_log_supplies_current_context() {
        let mut repo = repo();
        repo.merge_commit_message = Loadable::Ready(Some("Merge origin/topic".into()));
        repo.head_commit = Some(CommitId("current".into()));
        let repair = MergeRepair::pending(&repo);
        assert!(repair.current(&repo));
        assert!(repair.diagnostic.contains("Merge origin/topic"));
        assert_eq!(repair.head, repo.head_commit);
        assert!(repair.operation.is_none());
    }

    #[test]
    fn reopening_loads_the_matching_report_without_dispatching_repair() {
        let mut repo = repo();
        repo.merge_commit_message = Loadable::Ready(Some("Merge topic".into()));
        repo.head_commit = Some(CommitId("original".into()));
        let mut repair = MergeRepair::pending(&repo);
        let rev = repo.merge_message_rev;
        let original = repo.head_commit.clone();
        assert_eq!(repair.panel_checked_rev, None);
        repair.apply_panel_check(
            &repo,
            rev,
            original.as_ref(),
            None,
            Some("saved report".into()),
        );
        assert_eq!(repair.result(), Some("saved report"));
        assert_eq!(repair.panel_checked_rev, Some(rev));
        assert!(!repair.running());

        // The result from an old background read cannot replace current data.
        repo.merge_message_rev += 1;
        repair.apply_panel_check(
            &repo,
            rev,
            original.as_ref(),
            None,
            Some("late report".into()),
        );
        assert_eq!(repair.result(), Some("saved report"));
        repo.head_commit = Some(CommitId("other".into()));
        repair.apply_panel_check(
            &repo,
            repo.merge_message_rev,
            original.as_ref(),
            None,
            Some("wrong HEAD".into()),
        );
        assert_eq!(repair.result(), Some("saved report"));

        repo.head_commit = original.clone();
        let recreated = SystemTime::now();
        repair.apply_panel_check(
            &repo,
            repo.merge_message_rev,
            original.as_ref(),
            Some(recreated),
            None,
        );
        assert_eq!(repair.result(), None);
        assert_eq!(repair.failed_at, recreated);
    }

    #[test]
    fn another_failed_commit_keeps_the_reply_and_passes_the_new_error() {
        let mut repo = repo();
        repo.merge_commit_message = Loadable::Ready(Some("Merge topic".into()));
        let mut repair = MergeRepair::pending(&repo);
        repair.report = Some("first repair report".into());
        let mut entry = failure(CommandLogKind::Other, "Commit");
        entry.stderr = "new hook failure".into();
        repair.incorporate(MergeRepair::new(&repo, &entry).unwrap(), &repo, true);
        assert_eq!(repair.result(), Some("first repair report"));
        assert!(repair.diagnostic.contains("new hook failure"));
        assert_eq!(repair.failed_at, entry.time);
        let next = failure(CommandLogKind::Merge, "Merge");
        repair.incorporate(MergeRepair::new(&repo, &next).unwrap(), &repo, false);
        assert!(repair.result().is_none());
    }

    #[test]
    fn later_failure_during_a_running_repair_keeps_the_click_guard() {
        let mut repo = repo();
        repo.merge_commit_message = Loadable::Ready(Some("Merge topic".into()));
        let mut repair = MergeRepair::pending(&repo);
        let start = repair.failed_at;
        repair.phase = Phase::Running {
            since: start,
            workdir: repo.spec.workdir.clone(),
        };
        let mut entry = failure(CommandLogKind::Other, "Commit");
        entry.time = start + std::time::Duration::from_secs(1);
        repair.incorporate(MergeRepair::new(&repo, &entry).unwrap(), &repo, true);
        assert!(matches!(repair.phase, Phase::Running { since, .. } if since == start));
        assert_eq!(repair.failed_at, entry.time);
    }

    #[test]
    fn merge_at_same_head_recreated_after_failure_requires_fresh_context() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        std::fs::create_dir(&git).unwrap();
        let marker = git.join("MERGE_HEAD");
        std::fs::write(&marker, "0123456789012345678901234567890123456789").unwrap();
        let modified = marker.metadata().unwrap().modified().unwrap();
        assert!(merge_started_after(
            dir.path(),
            modified - std::time::Duration::from_secs(1)
        ));
        assert!(!merge_started_after(dir.path(), modified));
    }
}
