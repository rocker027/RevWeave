use super::error_notices::RepairNoticeId;
use super::*;
use crate::localization::Language;

fn hook_completion_notice(
    operation: &GitHookOperation,
    language: Language,
) -> (components::ToastKind, String) {
    let failed_hook = operation
        .hooks
        .iter()
        .rev()
        .find(|hook| hook.status == GitHookRunStatus::Failed)
        .map(|hook| hook.name.as_str());
    let chinese = language == Language::TraditionalChinese;
    let label = git_operation_label(&operation.label, language);
    match operation.status {
        GitHookOperationStatus::Succeeded => (
            components::ToastKind::Success,
            match (chinese, operation.has_hooks()) {
                (false, true) => format!("{label}: Git hooks passed"),
                (false, false) => format!("{label} completed"),
                (true, true) => format!("{label}：Git 掛鉤檢查通過"),
                (true, false) => format!("{label}完成"),
            },
        ),
        GitHookOperationStatus::SucceededWithHookFailure => {
            let hook = failed_hook.unwrap_or(language.text("post-operation", "操作後"));
            let message = if chinese {
                format!("{label}完成，但 {hook} 掛鉤執行失敗")
            } else if operation.label == "Commit" && hook == "post-commit" {
                "Commit created, but post-commit hook failed".to_owned()
            } else {
                format!("{label} completed, but {hook} hook failed")
            };
            (components::ToastKind::Warning, message)
        }
        GitHookOperationStatus::Failed => {
            let message = if operation.label == "Commit" && failed_hook == Some("pre-commit") {
                language
                    .text(
                        "Commit blocked by pre-commit hook",
                        "pre-commit 掛鉤阻擋了提交",
                    )
                    .to_owned()
            } else {
                match (chinese, failed_hook) {
                    (false, Some(hook)) => format!("{label} failed in {hook} hook"),
                    (false, None) => format!("{label} failed"),
                    (true, Some(hook)) => format!("{label}在執行 {hook} 掛鉤時失敗"),
                    (true, None) => format!("{label}失敗"),
                }
            };
            (components::ToastKind::Error, message)
        }
        GitHookOperationStatus::Cancelled => (
            components::ToastKind::Warning,
            if chinese {
                format!("{label}已停止，已重新整理儲存庫狀態")
            } else {
                format!("{label} stopped; repository state was refreshed")
            },
        ),
        GitHookOperationStatus::TimedOut => (
            components::ToastKind::Error,
            match (chinese, operation.has_hooks()) {
                (false, true) => format!("{label} timed out while running Git hooks"),
                (false, false) => format!("{label} timed out"),
                (true, true) => format!("{label}在執行 Git 掛鉤時逾時"),
                (true, false) => format!("{label}逾時"),
            },
        ),
        GitHookOperationStatus::Running | GitHookOperationStatus::Cancelling => {
            (components::ToastKind::Success, String::new())
        }
    }
}

fn command_completion_notice(
    entry: &gitcomet_state::model::CommandLogEntry,
    language: Language,
) -> String {
    use gitcomet_state::model::CommandLogKind;

    if language == Language::English {
        return entry.summary.clone();
    }
    let Some((subject, outcome)) = entry.summary.rsplit_once(": ") else {
        return entry.summary.clone();
    };
    let mut command = entry.command.split_ascii_whitespace();
    let command = (command.next(), command.next());
    if (command == (Some("git"), Some("branch")) || entry.command.starts_with("set upstream "))
        && let Some(branch) = subject.strip_prefix("Branch ")
    {
        if let Some(upstream) = outcome.strip_prefix("Upstream set to ") {
            return format!("分支 {branch}：已設定上游為 {upstream}");
        }
        if outcome == "Upstream unlinked" {
            return format!("分支 {branch}：已取消追蹤上游");
        }
    }
    let outcome = match outcome {
        "Already up to date" | "Already up-to-date" | "Everything up-to-date" => "已是最新狀態",
        "Synchronized" => "已同步",
        "Fast-forwarded" => "已快轉",
        "Merged" => "已合併",
        "Rebasing complete" => "已完成變基",
        "Completed" => "已完成",
        "Staged" => "已暫存",
        "Pushed" => "已推送",
        "Paused at a conflict" => "遇到衝突，已暫停",
        "Paused at the next conflict" => "遇到下一個衝突，已暫停",
        "Continued" => "已繼續",
        "Aborted" => "已中止",
        "Pushed, but the upstream was not saved" => "已推送，但未儲存上游設定",
        _ => return entry.summary.clone(),
    };

    // Translate the app's result template. Keep operands and Git output intact.
    let prefixes: &[(&str, &str)] = if entry.kind == CommandLogKind::Pull {
        &[("Pull", "拉取")]
    } else {
        match command {
            (Some("git"), Some("fetch")) => &[("Fetch", "擷取")],
            (Some("git"), Some("merge")) => &[("Merge", "合併"), ("Squash", "壓縮合併")],
            (Some("git"), Some("rebase")) => &[
                ("Interactive rebase onto", "互動式變基至"),
                ("Rebase onto", "變基至"),
                ("Rebase", "變基"),
            ],
            (Some("git"), Some("push")) => &[
                ("Push with annotated tags to", "推送（附帶含註解的標籤）至"),
                ("Push with all tags to", "推送（附帶所有標籤）至"),
                ("Force push with lease", "附租約強制推送"),
                ("Force push", "強制推送"),
                ("Push after commit", "提交後推送"),
                ("Push", "推送"),
                ("Tag", "標籤"),
            ],
            _ => &[],
        }
    };
    for &(prefix, translation) in prefixes {
        if let Some(operand) = subject.strip_prefix(prefix)
            && (operand.is_empty() || operand.starts_with(' '))
        {
            return format!("{translation}{operand}：{outcome}");
        }
    }
    entry.summary.clone()
}

fn outer_failure_after_hooks(operation: &GitHookOperation) -> bool {
    operation.status == GitHookOperationStatus::Failed
        && !operation
            .hooks
            .iter()
            .any(|hook| hook.status == GitHookRunStatus::Failed)
}

impl GitCometView {
    pub(super) fn sync_workspace_and_registry(&mut self, cx: &mut gpui::Context<Self>) {
        let session_repos = session::snapshot_repos_from_state(self.state.as_ref());
        let session_repo_paths = session_repos
            .open_repos
            .iter()
            .map(|path| session::path_from_storage_key(path))
            .collect::<Vec<_>>();
        let session_active_repository = session_repos
            .active_repo_index
            .and_then(|index| session_repo_paths.get(index).cloned());
        let mut live_repo_paths: Vec<_> = self
            .state
            .repos
            .iter()
            .map(|repo| repo.spec.workdir.clone())
            .collect();

        // Reservations read the latest store snapshot; the view can still be
        // behind it when a failed open is retried.
        self.pending_repo_open_reservations.retain(|path, pending| {
            !live_repo_paths.contains(path)
                && self
                    .state
                    .repo_open_failures
                    .get(path)
                    .copied()
                    .unwrap_or_default()
                    <= pending.failure_revision
        });
        if !self.state.repo_open_failures.is_empty() {
            self.store.dispatch(Msg::AcknowledgeRepoOpenFailures {
                through_revision: self.state.repo_open_failure_revision,
            });
        }
        if self
            .pending_repo_open_active
            .as_ref()
            .is_some_and(|path| !self.pending_repo_open_reservations.contains_key(path))
        {
            self.pending_repo_open_active = self
                .pending_repo_open_reservations
                .iter()
                .find(|(_, pending)| pending.persist_in_workspace)
                .map(|(path, _)| path.clone());
        }

        // Use the same filtered snapshot as session persistence so provisional
        // external drops never become durable workspace members. A restored
        // repository may still be loading (or temporarily unavailable), so
        // retain its saved membership until bootstrap resolves.
        if !session_repo_paths.is_empty() || !self.startup_repo_bootstrap_pending {
            if session_repo_paths.is_empty() && !self.persisted_workspace_repo_paths.is_empty() {
                // Entering Home: the store records these as recent in the
                // background, so promote them here rather than race that write.
                let closed = self.persisted_workspace_repo_paths.clone();
                self.home.update(cx, |home, cx| {
                    home.enter(&closed);
                    home.defer_search_focus(true, cx);
                });
            } else if !session_repo_paths.is_empty()
                && self.persisted_workspace_repo_paths.is_empty()
            {
                // Leaving Home: gpui keeps focus on an unmounted element, which
                // would then be a stale restore target for the palette.
                self.home
                    .update(cx, |home, cx| home.defer_search_focus(false, cx));
            }
            self.persisted_workspace_repo_paths = session_repo_paths;
            self.persisted_workspace_active_repository = session_active_repository;
        }

        let mut workspace_repo_paths = self.persisted_workspace_repo_paths.clone();
        for (path, pending) in &self.pending_repo_open_reservations {
            if pending.persist_in_workspace && !workspace_repo_paths.contains(path) {
                workspace_repo_paths.push(path.clone());
            }
            if !live_repo_paths.contains(path) {
                live_repo_paths.push(path.clone());
            }
        }
        let synchronized_active_repository = self
            .pending_repo_open_active
            .clone()
            .or_else(|| self.persisted_workspace_active_repository.clone());

        // Saved bootstrap paths own their window before their tabs load too.
        for path in &workspace_repo_paths {
            if !live_repo_paths.contains(path) {
                live_repo_paths.push(path.clone());
            }
        }
        let workspace_id = if self.view_mode == GitCometViewMode::Normal {
            crate::workspaces::sync_window(
                cx,
                self.window_handle.window_id(),
                self.workspace_id,
                workspace_repo_paths,
                synchronized_active_repository,
            )
        } else {
            None
        };
        self.set_workspace_id(workspace_id, cx);
        // Live routing includes provisional tabs; durable membership above does not.
        if self.synced_repo_paths.as_ref() != live_repo_paths.as_slice() {
            self.synced_repo_paths = live_repo_paths.into();
        }
        crate::app::sync_gitcomet_window_registry(
            cx,
            self.window_handle,
            cx.weak_entity(),
            self.diff_renderer.downgrade(),
            self.documents.downgrade(),
            self.view_mode,
            self.workspace_id,
            Arc::clone(&self.synced_repo_paths),
        );
        self.sync_workspace_theme_override(cx);
        if let Some(placement) = self.window_placement.clone() {
            crate::workspaces::record_window_placement(
                cx,
                self.window_handle.window_id(),
                placement,
            );
        }

        self.sync_native_window_title(cx);
    }

    pub(super) fn sync_native_window_title(&mut self, cx: &mut gpui::Context<Self>) {
        if self.view_mode != GitCometViewMode::Normal {
            return;
        }
        let title = crate::workspaces::with_workspace_for_window(
            cx,
            self.window_handle.window_id(),
            |workspace| {
                format!(
                    "{} — {}",
                    workspace.display_name(),
                    crate::view::product_name()
                )
            },
        )
        .unwrap_or_else(|| crate::view::product_name().to_string());
        if self.native_window_title != title {
            self.native_window_title.clone_from(&title);
            let window_handle = self.window_handle;
            cx.defer(move |cx| {
                let _ = window_handle.update(cx, |_root, window, _cx| {
                    window.set_window_title(&title);
                });
            });
        }
    }

    /// Store workers may finish before the window attaches. Report only the
    /// feedback still retained for this window, then acknowledge it just as a
    /// live update would; the populated repository/runtime state stays intact.
    pub(super) fn consume_initial_store_feedback(&mut self, cx: &mut gpui::Context<Self>) {
        let initial = Arc::clone(&self.state);
        let mut follow_up_msgs = Vec::new();
        self.consume_store_feedback(None, &initial, &mut follow_up_msgs, cx);
        for msg in follow_up_msgs {
            self.store.dispatch(msg);
        }
    }

    fn consume_store_feedback(
        &mut self,
        previous: Option<&AppState>,
        next: &AppState,
        follow_up_msgs: &mut Vec<Msg>,
        cx: &mut gpui::Context<Self>,
    ) {
        let language = Language::current(cx);
        let hook_activity_workflow_repo = self
            .hook_activity_workflow_repo_id(cx)
            .or_else(|| self.pending_hook_activity_open.map(|(repo_id, _)| repo_id));

        let mut error_reports: Vec<ErrorReport> = Vec::new();
        let mut global_errors = Vec::new();
        let mut diagnostic_messages = FxHashSet::default();
        let new_notifications = next
            .notifications_after(previous.map_or(0, |state| state.notifications_seq))
            .to_vec();
        if !new_notifications.is_empty() {
            follow_up_msgs.push(Msg::AcknowledgeNotifications {
                through_seq: next.notifications_seq,
            });
        }
        for notification in new_notifications {
            let kind = match notification.kind {
                AppNotificationKind::Warning => components::ToastKind::Warning,
                AppNotificationKind::Info | AppNotificationKind::Success => {
                    components::ToastKind::Success
                }
                AppNotificationKind::Error => {
                    global_errors.push(notification.message);
                    continue;
                }
            };
            self.push_toast(kind, notification.message, cx);
        }

        if previous.is_some_and(|prev| prev.repos.len() != next.repos.len()) {
            self.popover_host
                .update(cx, |host, _| host.retain_open_merge_repairs(next));
        }
        for next_repo in &next.repos {
            let feedback = &next_repo.feedback;
            // The numbering restarts with each lifetime of the repository.
            let (old_diagnostics_seq, old_command_log_seq) = previous
                .into_iter()
                .flat_map(|state| state.repos.iter())
                .find(|r| r.id == next_repo.id && r.lifetime() == next_repo.lifetime())
                .map_or((0, 0), |r| {
                    (r.feedback.diagnostics_seq, r.feedback.command_log_seq)
                });
            let new_diagnostics = feedback.diagnostics_after(old_diagnostics_seq);
            let new_command_entries = feedback.command_log_after(old_command_log_seq);
            if !new_diagnostics.is_empty() || !new_command_entries.is_empty() {
                follow_up_msgs.push(Msg::AcknowledgeRepoFeedback {
                    repo_id: next_repo.id,
                    lifetime: next_repo.lifetime(),
                    diagnostics_through_seq: feedback.diagnostics_seq,
                    command_log_through_seq: feedback.command_log_seq,
                });
            }

            let repo_reports_start = error_reports.len();
            let before_entries = feedback
                .command_log_seq
                .wrapping_sub(new_command_entries.len() as u64);
            for (index, entry) in new_command_entries.iter().enumerate() {
                cx.emit(CommandResultShown {
                    repo_id: next_repo.id,
                    entry: entry.clone(),
                });
                if entry.source == gitcomet_state::model::CommandSource::Background
                    || entry.command.starts_with("telemetry.")
                    || entry.handled_by_prompt
                {
                    continue;
                }

                let id = RepairNoticeId {
                    lifetime: next_repo.lifetime(),
                    sequence: before_entries.wrapping_add(index as u64 + 1),
                };
                let repairable = !entry.ok
                    && self.popover_host.update(cx, |host, cx| {
                        host.record_merge_failure(next_repo, entry, id, cx)
                    });
                if let Some(operation_id) = entry.hook_operation_id {
                    let outer_failure_after_hooks = !entry.ok
                        && next_repo
                            .feedback
                            .hook_activity
                            .iter()
                            .find(|operation| operation.id == operation_id)
                            .is_some_and(outer_failure_after_hooks);
                    if !outer_failure_after_hooks {
                        continue;
                    }
                }

                if entry.ok {
                    if entry.announce_success {
                        self.push_toast(
                            components::ToastKind::Success,
                            command_completion_notice(entry, language),
                            cx,
                        );
                    }
                } else {
                    let mut report = ErrorReport::command_failure(next_repo.id, entry, language);
                    report.repair_id = repairable.then_some(id);
                    error_reports.push(report);
                }
            }
            // Command results retain the operation and actions when the same
            // failure is also reported as an unstructured repo diagnostic.
            let command_messages: FxHashSet<_> = error_reports[repo_reports_start..]
                .iter()
                .map(|report| report.message.clone())
                .collect();
            for diagnostic in new_diagnostics
                .iter()
                .filter(|d| d.kind == DiagnosticKind::Error)
            {
                diagnostic_messages.insert(diagnostic.message.as_str());
                if !command_messages.contains(&diagnostic.message) {
                    error_reports.push(ErrorReport::message(
                        Some(next_repo.id),
                        diagnostic.message.clone(),
                    ));
                }
            }

            let previous_repo = previous
                .into_iter()
                .flat_map(|state| state.repos.iter())
                .find(|repo| repo.id == next_repo.id);
            for operation in next_repo.feedback.hook_activity.iter().filter(|operation| {
                // Hook activity is retained history, not an unacknowledged
                // feedback buffer. Attachment must not replay old completions.
                previous.is_some()
                    && operation.is_reportable()
                    && !operation.status.is_active()
                    && !operation.handled_by_prompt
            }) {
                let was_completed = previous_repo
                    .and_then(|repo| {
                        repo.feedback
                            .hook_activity
                            .iter()
                            .find(|previous| previous.id == operation.id)
                    })
                    .is_some_and(|previous| !previous.status.is_active());
                if was_completed {
                    continue;
                }
                if outer_failure_after_hooks(operation) {
                    // Git can fail after every hook passed (for example while
                    // signing the commit). The ordinary command log owns that
                    // error because it retains the real Git error detail.
                    continue;
                }
                if hook_activity_workflow_repo == Some(next_repo.id) {
                    // The final state and output are already visible in the
                    // Activity workflow; a second hook notification would
                    // duplicate the same result behind the dialog.
                    continue;
                }
                let (kind, message) = hook_completion_notice(operation, language);
                self.toast_host.update(cx, |host, cx| {
                    host.push_hook_activity_toast(kind, message, next_repo.id, operation.id, cx);
                });
            }

            if self.pending_pull_reconcile_prompt.is_none()
                && next.active_repo == Some(next_repo.id)
                && new_command_entries.iter().any(|entry| {
                    if entry.ok
                        || entry.handled_by_prompt
                        || entry.kind != gitcomet_state::model::CommandLogKind::Pull
                        || entry.failure_id == Some(gitcomet_core::error::GitFailureId::Timeout)
                    {
                        return false;
                    }

                    let stderr: &str = &entry.stderr;
                    stderr.contains("Need to specify how to reconcile divergent branches")
                        || stderr.contains(
                            "divergent branches and need to specify how to reconcile them",
                        )
                        || stderr.contains("Not possible to fast-forward")
                })
            {
                self.pending_pull_reconcile_prompt = Some(next_repo.id);
            }
        }
        // A session persistence failure can also be emitted as a global notification.
        error_reports.extend(
            global_errors
                .into_iter()
                .filter(|message| !diagnostic_messages.contains(message.as_str()))
                .map(|message| ErrorReport::message(None, message)),
        );
        let mut reported = FxHashSet::default();
        for report in error_reports {
            if reported.insert((
                report.repo_id,
                report.repair_id,
                report.repair_guard_workdir.clone(),
                report.message.clone(),
            )) {
                self.report_error(report, cx);
            }
        }
    }

    pub(super) fn apply_state_snapshot(
        &mut self,
        next: Arc<AppState>,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        note_opened_repos_for_activation(
            &self.state,
            &next,
            &mut self.last_repo_activation_dispatch_at,
            Instant::now(),
        );
        let workspace_membership_changed = self.state.active_repo != next.active_repo
            || !Arc::ptr_eq(&self.state.repo_open_failures, &next.repo_open_failures)
            || !self
                .state
                .repos
                .iter()
                .map(|repo| {
                    (
                        repo.id,
                        &repo.spec.workdir,
                        repo.is_provisional_external_drop_open(),
                    )
                })
                .eq(next.repos.iter().map(|repo| {
                    (
                        repo.id,
                        &repo.spec.workdir,
                        repo.is_provisional_external_drop_open(),
                    )
                }));
        let repo_open_failed =
            next.repo_open_failure_revision > self.state.repo_open_failure_revision;
        let git_runtime_changed = self.state.git_runtime != next.git_runtime;
        let prev_git_runtime_available = self.state.git_runtime.is_available();
        let prev_had_repos = !self.state.repos.is_empty();
        let prev_annex_rail = CollapsedSidebarSection::Annex.is_available(self.active_repo());
        let prev_auth_prompt = self.state.auth_prompt.clone();
        let prev_branch_exists_prompt = self.state.branch_exists_prompt.clone();
        let prev_force_delete_branch_prompt = self.state.force_delete_branch_prompt.clone();
        let prev_rejected_push_prompt = self.state.rejected_push_prompt.clone();
        let prev_force_remove_worktree_prompt = self.state.force_remove_worktree_prompt.clone();
        let prev_submodule_trust_prompt = self.state.submodule_trust_prompt.clone();
        let prev_submodule_trust_check = self.state.submodule_trust_check_pending;
        let merge_view_active = active_merge_view_target(next.as_ref()).is_some();
        let mut follow_up_msgs = Vec::new();
        let previous = Arc::clone(&self.state);
        self.consume_store_feedback(Some(previous.as_ref()), &next, &mut follow_up_msgs, cx);

        let next_submodule_add_progress = next
            .repos
            .iter()
            .filter_map(|repo| repo.submodule_add_in_flight.clone())
            .collect::<Vec<_>>();
        let next_hook_progress = next
            .repos
            .iter()
            .flat_map(|repo| {
                repo.feedback
                    .hook_activity
                    .iter()
                    .filter(|operation| operation.is_reportable() && operation.status.is_active())
                    .cloned()
                    .map(move |operation| (repo.id, operation))
            })
            .collect::<Vec<_>>();

        let next_operation_progress = next
            .repos
            .iter()
            .flat_map(|repo| {
                let name = repo.spec.workdir.file_name().map_or_else(
                    || repo.spec.workdir.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                repo.feedback
                    .hook_activity
                    .iter()
                    .filter(|operation| {
                        operation.progress_lane
                            && (!operation.is_reportable() || operation.command.is_some())
                            && operation.status.is_active()
                    })
                    .map(move |operation| {
                        super::operation_progress::OperationProgress::from_operation(
                            repo.id, &name, operation,
                        )
                    })
            })
            .collect::<Vec<_>>();

        let next_maintenance_recommendations = next
            .repos
            .iter()
            .filter(|repo| repo.maintenance.recommended)
            .map(
                |repo| super::operation_progress::MaintenanceRecommendation {
                    repo_id: repo.id,
                    repo_name: repo.spec.workdir.file_name().map_or_else(
                        || repo.spec.workdir.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    ),
                },
            )
            .collect::<Vec<_>>();

        let active_hook_chains = next_hook_progress
            .iter()
            .map(|(repo_id, operation)| (*repo_id, operation.id))
            .collect::<FxHashSet<_>>();
        self.minimized_hook_activity_chains
            .retain(|chain| active_hook_chains.contains(chain));
        self.minimized_hook_activity_repos
            .retain(|repo_id| next.repos.iter().any(|repo| repo.id == *repo_id));
        self.sync_minimized_hook_activity_indicator(cx);

        // Hook runs and plain commands report through the progress card and
        // the completion notice; only transfers open Activity on their own.
        let newly_started_hook_chains = next_hook_progress
            .iter()
            .filter(|(_, operation)| operation.transfer.is_some())
            .filter(|(repo_id, operation)| {
                !self
                    .state
                    .repos
                    .iter()
                    .find(|repo| repo.id == *repo_id)
                    .and_then(|repo| {
                        repo.feedback
                            .hook_activity
                            .iter()
                            .find(|previous| previous.id == operation.id)
                    })
                    .is_some_and(|previous| previous.is_reportable() && previous.status.is_active())
            })
            .map(|(repo_id, operation)| (*repo_id, operation.id, operation.time))
            .collect::<Vec<_>>();

        if !newly_started_hook_chains.is_empty() && !self.hook_activity_workflow_is_open(cx) {
            let another_overlay_is_open = self.is_overlay_open(cx) || self.command_palette_open;
            if another_overlay_is_open {
                self.minimized_hook_activity_chains.extend(
                    newly_started_hook_chains
                        .iter()
                        .map(|(repo_id, operation_id, _)| (*repo_id, *operation_id)),
                );
            } else if let Some((repo_id, operation_id, _)) = newly_started_hook_chains
                .into_iter()
                .filter(|(repo_id, operation_id, _)| {
                    !self.minimized_hook_activity_repos.contains(repo_id)
                        && !self
                            .minimized_hook_activity_chains
                            .contains(&(*repo_id, *operation_id))
                })
                .max_by_key(|(_, _, time)| *time)
            {
                self.pending_hook_activity_open = Some((repo_id, operation_id));
            }
        }

        let hook_activity_workflow_repo = self
            .hook_activity_workflow_repo_id(cx)
            .or_else(|| self.pending_hook_activity_open.map(|(repo_id, _)| repo_id));
        self.toast_host.update(cx, |host, cx| {
            host.sync_clone_progress(next.clone.as_ref(), cx);
            host.sync_submodule_add_progress(&next_submodule_add_progress, cx);
            host.sync_hook_progress(next_hook_progress, cx);
            host.sync_operation_progress(next_operation_progress, cx);
            host.sync_maintenance_recommendations(next_maintenance_recommendations, cx);
            host.set_hook_activity_dialog_repo(hook_activity_workflow_repo, cx);
        });

        #[cfg(target_os = "macos")]
        if self.view_mode == GitCometViewMode::Normal {
            let next_mode = next
                .repos
                .iter()
                .find(|repo| Some(repo.id) == next.active_repo)
                .and_then(|repo| repo.repository_mode);
            if self.state.active_repo != next.active_repo
                || self.active_repo().and_then(|repo| repo.repository_mode) != next_mode
            {
                cx.defer(crate::app::refresh_macos_app_menus);
            }
            for path in newly_opened_repo_paths(&self.state, next.as_ref()) {
                cx.add_recent_document(&path);
            }
            // Every publication lands here; re-read the session file (a read
            // and JSON parse on the UI thread) only after it was written.
            if let Some(loaded) = session::load_if_changed(&mut self.recent_repos_session_stamp)
                && self.recent_repos_menu_fingerprint != loaded.recent_repos
            {
                self.recent_repos_menu_fingerprint = loaded.recent_repos;
                cx.defer(crate::app::refresh_macos_app_menus);
            }
        }

        let repos_closed = self
            .state
            .repos
            .iter()
            .any(|repo| !next.repos.iter().any(|next_repo| next_repo.id == repo.id));
        // Asking for the repository's canvas, as opening a file or commit
        // does, takes the main slot back from the document viewer or an overlay.
        let had_worktree_page = self.worktree_page_selected();
        let uncover = (self.documents_active || self.canvas_overlay_shown() || had_worktree_page)
            && canvas_requested(&self.state, next.as_ref());
        let commit_selected = newly_selected_commit(&self.state, next.as_ref());
        self.state = next;
        self.discard_stale_review_preview(cx);
        self.sync_review_notes(cx);
        if self.worktree_page_selected() {
            self.worktree_page_repo = self.active_repo_id();
        } else if repos_closed
            && self
                .worktree_page_repo
                .is_some_and(|id| !self.state.repos.iter().any(|repo| repo.id == id))
        {
            self.worktree_page_repo = None;
        }
        self.observe_worktree_sync_handoff(cx);
        if uncover {
            self.worktree_action = None;
            self.worktree_switch_task = None;
        } else if self.worktree_action.is_some() {
            cx.notify();
        }
        self.observe_finish_file(cx);
        if commit_selected {
            // The details pane shows the highlighted commit: a selection
            // opens it, as closing it drops the selection.
            self.set_details_collapsed(false, cx);
        }
        if uncover {
            self.worktree_page_repo = None;
            if self.documents_active {
                self.show_repository_canvas(cx);
            }
            self.hide_active_canvas_overlay(cx);
        }
        if let Some(extension_window) = self.extension_window.as_ref() {
            extension_window.set_state(&self.state, cx);
        }
        self.retain_open_repository_views();
        self.retain_open_canvas_overlays(cx);
        if workspace_membership_changed
            || had_worktree_page != self.worktree_page_selected()
            || self.repository_views.is_some()
            || self.canvas_overlays_registered()
        {
            self.sync_extension_navigation(cx);
        }
        if self.sidebar_tabs.is_some() {
            self.sync_sidebar_tabs(cx);
        }
        if !self.document_routing.pending.is_empty() {
            self.finish_document_routing(cx);
        }
        if repos_closed {
            // A closed repo's errors name what no longer exists.
            let repos = Arc::clone(&self.state);
            self.toast_host.update(cx, |host, cx| {
                host.retain_errors_of_open_repos(
                    |repo_id| repos.repos.iter().any(|repo| repo.id == repo_id),
                    cx,
                )
            });
        }
        if self.state.git_log_settings.verify_commit_signatures
            && matches!(
                self.state.signing_tools.gpg.availability,
                gitcomet_core::signing_tools::SigningToolAvailability::NotChecked
            )
            && !self.signing_tools_probe_in_flight
        {
            self.refresh_signing_tools(false, cx);
        }
        self.reconcile_large_file_tools_runtime();
        self.refresh_large_file_tools(cx);
        // Only an open palette shows enablement; `open` takes a fresh context.
        if self.command_palette_open {
            let context = self.command_palette_context(cx);
            self.command_palette.update(cx, |palette, cx| {
                palette.set_context(context, cx);
            });
        }
        let active_repo_id = self.state.active_repo;
        // The lookup only feeds the dialog's result row, and the dialog clears
        // its query when it opens — so copying it on every snapshot while the
        // dialog is closed would buy nothing.
        let commit_lookup = self
            .reveal_commit_open
            .then(|| {
                self.active_repo()
                    .map(|repo| repo.history_state.commit_lookup.clone())
            })
            .flatten();
        self.reveal_commit_dialog.update(cx, |dialog, cx| {
            dialog.sync_from_state(active_repo_id, commit_lookup.as_ref(), cx);
        });
        match (self.sidebar_collapsed_before_merge_view, merge_view_active) {
            (None, true) => {
                self.sidebar_collapsed_before_merge_view = Some(self.sidebar_collapsed);
                self.set_sidebar_collapsed(true, cx);
            }
            (Some(collapsed_before_merge_view), false) => {
                self.sidebar_collapsed_before_merge_view = None;
                self.set_sidebar_collapsed(collapsed_before_merge_view, cx);
            }
            _ => {}
        }
        self.sync_terminal_sessions_with_state(cx);
        self.sync_reflog_panels_with_state();
        let bootstrap_adopted_runtime = git_runtime_changed
            && self
                .startup_repo_runtime_adoption
                .take()
                .is_some_and(|runtime| runtime == self.state.git_runtime);
        if !prev_git_runtime_available
            && self.state.git_runtime.is_available()
            && !bootstrap_adopted_runtime
        {
            self.resume_after_git_runtime_recovery();
        }
        if git_runtime_changed {
            self.maybe_warn_outdated_git(cx);
        }
        for msg in follow_up_msgs {
            self.store.dispatch(msg);
        }
        if !self.state.repos.is_empty() || repo_open_failed {
            self.startup_repo_bootstrap_pending = false;
        }
        if prev_auth_prompt != self.state.auth_prompt {
            let generation_changed = prev_auth_prompt.as_ref().map(|prompt| prompt.generation)
                != self
                    .state
                    .auth_prompt
                    .as_ref()
                    .map(|prompt| prompt.generation);
            let validating = self
                .state
                .auth_prompt
                .as_ref()
                .is_some_and(|prompt| prompt.status == AuthPromptStatus::Validating);
            self.auth_prompt_input_error = None;
            if !validating || generation_changed {
                self.auth_prompt_submitted_generation = None;
            }
            if generation_changed || !validating {
                self.auth_prompt_key = None;
                self.auth_prompt_secret_input
                    .update(cx, |input, cx| input.set_text("", cx));
            }
        }
        if prev_branch_exists_prompt != self.state.branch_exists_prompt {
            self.pending_branch_exists_prompt = self.state.branch_exists_prompt.clone();
            // A Worktree Finish guard can refuse a choice and leave the same
            // prompt pending. Keep the dialog and its input until resolution.
            if let Some(previous_prompt) = prev_branch_exists_prompt.as_ref() {
                self.popover_host.update(cx, |host, cx| {
                    if host.open_branch_exists_prompt_state().as_ref() == Some(previous_prompt) {
                        host.close_resolved_popover(cx);
                    }
                });
            }
        }
        if prev_rejected_push_prompt != self.state.rejected_push_prompt
            || previous.active_repo != self.state.active_repo
        {
            self.pending_rejected_push_prompt = self.state.rejected_push_prompt.clone();
            self.popover_host.update(cx, |host, cx| {
                host.close_stale_rejected_push_prompt(&self.state, cx);
            });
        }
        if prev_force_delete_branch_prompt != self.state.force_delete_branch_prompt {
            self.pending_force_delete_branch_prompt = self.state.force_delete_branch_prompt.clone();
        }
        if prev_force_remove_worktree_prompt != self.state.force_remove_worktree_prompt {
            self.pending_force_remove_worktree_prompt =
                self.state.force_remove_worktree_prompt.clone();
        }
        if prev_submodule_trust_prompt != self.state.submodule_trust_prompt {
            self.pending_submodule_trust_prompt = self.state.submodule_trust_prompt.clone();
        }
        if prev_submodule_trust_check != self.state.submodule_trust_check_pending {
            // A newly-started check opens the spinner popover on the next render.
            if self.state.submodule_trust_check_pending.is_some() {
                self.pending_submodule_trust_check = self.state.submodule_trust_check_pending;
            } else if let Some(prev) = prev_submodule_trust_check.as_ref()
                && self.state.submodule_trust_prompt.is_none()
            {
                // The check resolved without a prompt (silent proceed or error),
                // so dismiss the spinner popover if it is still the one showing.
                self.close_submodule_trust_spinner(prev.repo_id, cx);
            }
        }
        if prev_had_repos && self.state.repos.is_empty() {
            self.popover_host
                .update(cx, |host, cx| host.close_popover(cx));
            self.open_repo_panel = false;
        }
        // The rail's git-annex icon comes and goes with the active repository.
        let annex_rail = CollapsedSidebarSection::Annex.is_available(self.active_repo());
        if !annex_rail && self.sidebar_collapsed_popover == Some(CollapsedSidebarSection::Annex) {
            self.close_sidebar_collapsed_popover(cx);
        }
        self.sync_title_bar_repo_tab_actions(cx);
        self.drive_focused_mergetool_bootstrap();
        self.drive_submodule_diff_bootstrap();

        if workspace_membership_changed {
            gpui::AppContext::notify(cx, self.title_bar.entity_id());
            self.sync_workspace_and_registry(cx);
        }

        git_runtime_changed
            || prev_annex_rail != annex_rail
            || prev_auth_prompt != self.state.auth_prompt
            || prev_branch_exists_prompt != self.state.branch_exists_prompt
            || prev_force_delete_branch_prompt != self.state.force_delete_branch_prompt
            || prev_rejected_push_prompt != self.state.rejected_push_prompt
            || prev_force_remove_worktree_prompt != self.state.force_remove_worktree_prompt
    }
}

#[cfg(target_os = "macos")]
fn newly_opened_repo_paths(prev: &AppState, next: &AppState) -> Vec<std::path::PathBuf> {
    next.repos
        .iter()
        .filter_map(|next_repo| {
            if !matches!(next_repo.open, Loadable::Ready(())) {
                return None;
            }
            let was_ready = prev
                .repos
                .iter()
                .find(|repo| repo.id == next_repo.id)
                .is_some_and(|repo| matches!(repo.open, Loadable::Ready(())));
            (!was_ready).then(|| next_repo.spec.workdir.clone())
        })
        .collect()
}

/// Whether the user asked for the active repository's canvas between two
/// snapshots, the view already shown included; background changes never do.
fn canvas_requested(prev: &AppState, next: &AppState) -> bool {
    let Some(repo_id) = next.active_repo.filter(|id| prev.active_repo == Some(*id)) else {
        return false;
    };
    let requests = |state: &AppState| {
        state
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .map(|repo| repo.navigation.canvas_requests)
    };
    matches!((requests(prev), requests(next)), (Some(prev), Some(next)) if prev != next)
}

/// Whether `next` selects a commit in the active repository that `prev` did
/// not: a new commit, the same one selected again, or another repository's
/// selection after switching to it.
fn newly_selected_commit(prev: &AppState, next: &AppState) -> bool {
    let selection = |state: &AppState| {
        let repo_id = state.active_repo?;
        let repo = state.repos.iter().find(|repo| repo.id == repo_id)?;
        repo.history_state.selected_commit.as_ref()?;
        Some((repo_id, repo.history_state.selected_commit_rev))
    };
    let next_selection = selection(next);
    next_selection.is_some() && next_selection != selection(prev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitcomet_core::git_operation::{GitOperationId, HookExecutionId};
    #[cfg(target_os = "macos")]
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    fn completed_hook_operation(
        status: GitHookOperationStatus,
        hook_name: &str,
    ) -> GitHookOperation {
        GitHookOperation {
            id: GitOperationId(1),
            label: "Commit".to_string(),
            context: Some("Exercise hook reporting".to_string()),
            time: SystemTime::UNIX_EPOCH,
            duration: Some(Duration::from_millis(50)),
            status,
            handled_by_prompt: false,
            hooks: vec![gitcomet_state::model::GitHookRun {
                id: HookExecutionId {
                    sid: Arc::from("test-session"),
                    child_id: 1,
                },
                name: hook_name.to_string(),
                status: GitHookRunStatus::Failed,
                exit_code: Some(7),
                duration: Some(Duration::from_millis(20)),
            }],
            output: Default::default(),
            output_bytes: 0,
            output_truncated: false,
            latest_line: String::new(),
            command: None,
            command_started: false,
            transfer: None,
            progress_lane: false,
            progress: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn repo_with_open_state(repo_id: RepoId, path: &str, ready: bool) -> RepoState {
        let mut repo = RepoState::new_opening(
            repo_id,
            gitcomet_core::domain::RepoSpec {
                workdir: PathBuf::from(path),
            },
        );
        if ready {
            repo.open = Loadable::Ready(());
            repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
        }
        repo
    }

    #[test]
    fn hook_completion_notice_distinguishes_blocking_and_ignored_failures() {
        let (kind, message) = hook_completion_notice(
            &completed_hook_operation(GitHookOperationStatus::Failed, "pre-commit"),
            Language::English,
        );
        assert!(matches!(kind, components::ToastKind::Error));
        assert_eq!(message, "Commit blocked by pre-commit hook");

        let (kind, message) = hook_completion_notice(
            &completed_hook_operation(
                GitHookOperationStatus::SucceededWithHookFailure,
                "post-commit",
            ),
            Language::English,
        );
        assert!(matches!(kind, components::ToastKind::Warning));
        assert_eq!(message, "Commit created, but post-commit hook failed");
    }

    #[test]
    fn failed_annex_command_without_hooks_has_a_command_failure_notice() {
        let mut operation = completed_hook_operation(GitHookOperationStatus::Failed, "pre-commit");
        operation.hooks.clear();
        operation.command_started = true;
        operation.label = "annex sync".into();
        let (kind, message) = hook_completion_notice(&operation, Language::English);
        assert!(matches!(kind, components::ToastKind::Error));
        assert_eq!(message, "annex sync failed");
    }

    #[test]
    fn git_operation_hook_warning_keeps_the_hook_name_and_warning_kind_in_traditional_chinese() {
        let operation = completed_hook_operation(
            GitHookOperationStatus::SucceededWithHookFailure,
            "post-commit",
        );
        let (kind, message) = hook_completion_notice(&operation, Language::TraditionalChinese);
        assert!(matches!(kind, components::ToastKind::Warning));
        assert_eq!(message, "提交完成，但 post-commit 掛鉤執行失敗");
    }

    #[test]
    fn outer_failure_after_passed_hooks_keeps_the_original_git_error_path() {
        let mut operation = completed_hook_operation(GitHookOperationStatus::Failed, "pre-commit");
        operation.hooks[0].status = GitHookRunStatus::Succeeded;
        operation.hooks[0].exit_code = Some(0);

        assert!(outer_failure_after_hooks(&operation));

        operation.hooks[0].status = GitHookRunStatus::Failed;
        operation.hooks[0].exit_code = Some(1);
        assert!(!outer_failure_after_hooks(&operation));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn newly_opened_repo_paths_returns_only_repos_that_become_ready() {
        let prev = AppState {
            repos: vec![
                repo_with_open_state(RepoId(1), "/tmp/repo-a", false),
                repo_with_open_state(RepoId(2), "/tmp/repo-b", true),
            ],
            ..AppState::test_default()
        };
        let next = AppState {
            repos: vec![
                repo_with_open_state(RepoId(1), "/tmp/repo-a", true),
                repo_with_open_state(RepoId(2), "/tmp/repo-b", true),
                repo_with_open_state(RepoId(3), "/tmp/repo-c", false),
            ],
            ..AppState::test_default()
        };

        assert_eq!(
            newly_opened_repo_paths(&prev, &next),
            vec![PathBuf::from("/tmp/repo-a")]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn newly_opened_repo_paths_includes_brand_new_ready_repos_and_ignores_loading_ones() {
        let prev = AppState::test_default();
        let next = AppState {
            repos: vec![
                repo_with_open_state(RepoId(10), "/tmp/repo-new", true),
                repo_with_open_state(RepoId(11), "/tmp/repo-loading", false),
            ],
            ..AppState::test_default()
        };

        assert_eq!(
            newly_opened_repo_paths(&prev, &next),
            vec![PathBuf::from("/tmp/repo-new")]
        );
    }
}
