use super::*;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use gitcomet_core::worktree_finish::{
    AgentDispatchAvailability, AgentSessionState, FinishSnapshot,
};
use gitcomet_state::model::WorktreeFinishRun;
use gitcomet_state::model::{
    CleanupBlocker, CleanupOutcome, DriftKind, DriftResolution, FinishMode, ItemOutcome, ItemPhase,
    Loadable, RunPhase, SkipReason, SquashContentCheck, WorktreeFinishRunId,
};
use gitcomet_state::msg::{Msg, WorktreeFinishMsg};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Eq, PartialEq)]
struct PollTarget {
    run_id: WorktreeFinishRunId,
    item: usize,
    site: PathBuf,
    session: String,
    stop: u32,
    launched_at: SystemTime,
}

pub(super) struct AgentPoll {
    target: PollTarget,
    exhausted: bool,
    _task: gpui::Task<()>,
}

fn poll_target(run: &WorktreeFinishRun) -> Option<(PollTarget, bool)> {
    let RunPhase::Paused { current } = run.phase else {
        return None;
    };
    poll_target_for_phase(run.id, current, &run.sources.get(current)?.phase)
}

fn poll_target_for_phase(
    run_id: WorktreeFinishRunId,
    item: usize,
    phase: &ItemPhase,
) -> Option<(PollTarget, bool)> {
    let ItemPhase::AgentDispatched {
        site,
        stops,
        session_id: Some(session),
        pending_poll_id,
        agent_state,
        timed_out,
        launched_at,
        ..
    } = phase
    else {
        return None;
    };
    if session.is_empty()
        || *timed_out
        || agent_state
            .as_ref()
            .is_some_and(AgentSessionState::triggers_recheck)
    {
        return None;
    }
    Some((
        PollTarget {
            run_id,
            item,
            site: site.clone(),
            session: session.clone(),
            stop: *stops,
            launched_at: *launched_at,
        },
        pending_poll_id.is_none(),
    ))
}

fn sync_agent_poll(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    run: &WorktreeFinishRun,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some((target, _)) = poll_target(run) else {
        this.agent_poll = None;
        return;
    };
    if this
        .agent_poll
        .as_ref()
        .is_some_and(|poll| poll.target == target)
    {
        return;
    }
    let expected = target.clone();
    // Bind the deadline to the launch even if the queue closes and reopens.
    let remaining = Duration::from_secs(15 * 60)
        .saturating_sub(target.launched_at.elapsed().unwrap_or_default());
    let deadline = cx.background_executor().now() + remaining;
    let task = cx.spawn(async move |view, cx| {
        loop {
            let remaining = deadline.saturating_duration_since(cx.background_executor().now());
            if remaining.is_zero() { break; }
            cx.background_executor().timer(remaining.min(Duration::from_secs(5))).await;
            if cx.background_executor().now() >= deadline { break; }
            let keep_polling = view.update(cx, |this, _| {
                if this.state.active_repo != Some(repo_id)
                    || !matches!(&this.route, Some((id, WorktreePopoverKind::FinishQueue { run_id }))
                        if *id == repo_id && *run_id == expected.run_id) {
                    return false;
                }
                let live = this.state.worktree_finish_runs.iter()
                    .find(|run| run.id == expected.run_id).and_then(poll_target);
                let Some((live, ready)) = live else { return false };
                if live != expected { return false; }
                if ready {
                    this.store.dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::PollAgentIfCurrent {
                        run_id: expected.run_id,
                        item: expected.item,
                        site: expected.site.clone(),
                        session_id: expected.session.clone(),
                        stops: expected.stop,
                    }));
                }
                true
            });
            if !keep_polling.unwrap_or(false) { return; }
        }
        let _ = view.update(cx, |this, cx| {
            if let Some(poll) = &mut this.agent_poll && poll.target == expected {
                poll.exhausted = true;
                cx.notify();
            }
        });
    });
    this.agent_poll = Some(AgentPoll {
        target,
        exhausted: false,
        _task: task,
    });
}

pub(super) fn selected_source(
    run: &WorktreeFinishRun,
    selected_path: Option<&Path>,
) -> Option<usize> {
    selected_path
        .and_then(|path| run.sources.iter().position(|source| source.path == path))
        .or_else(|| match run.phase {
            RunPhase::Running { current } | RunPhase::Paused { current }
                if current < run.sources.len() =>
            {
                Some(current)
            }
            _ => (!run.sources.is_empty()).then_some(0),
        })
}

fn item_label(phase: &ItemPhase, language: Language) -> &'static str {
    match phase {
        ItemPhase::Queued => language.text("Queued", "排隊中"),
        ItemPhase::Running(_) => language.text("Running", "執行中"),
        ItemPhase::PausedConflict { .. } => language.text("Conflicts", "發生衝突"),
        ItemPhase::SelectingAiAgent { .. } | ItemPhase::AgentLaunching { .. } => {
            language.text("Starting AI", "啟動 AI 中")
        }
        ItemPhase::AgentDispatched { .. } => language.text("AI dispatched", "已派給 AI"),
        ItemPhase::AwaitingReview { .. } => language.text("Awaiting review", "待檢閱"),
        ItemPhase::AwaitingCredential { .. } => language.text("Credentials needed", "需要憑證"),
        ItemPhase::NeedsDecision { .. } => language.text("Decision needed", "需要決定"),
        ItemPhase::Done(_) => language.text("Completed", "已完成"),
        ItemPhase::Skipped(_) => language.text("Skipped", "已略過"),
        ItemPhase::Failed { .. } => language.text("Failed", "失敗"),
    }
}

fn conflict_snapshot(phase: &ItemPhase) -> Option<&FinishSnapshot> {
    match phase {
        ItemPhase::PausedConflict { snapshot, .. }
        | ItemPhase::SelectingAiAgent { snapshot, .. }
        | ItemPhase::AgentLaunching { snapshot, .. }
        | ItemPhase::AgentDispatched { snapshot, .. }
        | ItemPhase::AwaitingReview { snapshot, .. } => Some(snapshot),
        ItemPhase::NeedsDecision { drift, .. } => match drift {
            DriftKind::SourceMoved { snapshot, .. }
            | DriftKind::TargetMoved { snapshot, .. }
            | DriftKind::AdoptCommit { snapshot, .. }
            | DriftKind::Aborted { snapshot, .. }
            | DriftKind::Unexpected { snapshot, .. } => Some(snapshot),
        },
        _ => None,
    }
}

fn conflict_paths(snapshot: &FinishSnapshot) -> Vec<&PathBuf> {
    let mut paths: Vec<_> = snapshot
        .unmerged
        .iter()
        .chain(&snapshot.conflict_marker_paths)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

fn close_button(
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::AnyElement {
    components::Button::new(
        "worktree_finish_queue_close",
        language.text("Close", "關閉"),
    )
    .style(components::ButtonStyle::Outlined)
    .on_click(theme, cx, |this, _, _, cx| this.close(cx))
    .debug_selector(|| "worktree_finish_queue_close".to_string())
    .into_any_element()
}

fn short_sha(id: &gitcomet_core::domain::CommitId) -> &str {
    id.as_ref().get(0..8).unwrap_or(id.as_ref())
}

fn blocker_text(blocker: &CleanupBlocker, language: Language) -> String {
    match blocker {
        CleanupBlocker::PrimaryWorktree => language
            .text("Primary worktree cannot be removed", "主工作樹無法移除")
            .to_string(),
        CleanupBlocker::BareWorktree => language
            .text("Bare worktree cannot be removed", "Bare 工作樹無法移除")
            .to_string(),
        CleanupBlocker::WorktreeMissing => language
            .text("Worktree folder no longer exists", "工作樹資料夾已不存在")
            .to_string(),
        CleanupBlocker::HeadChangedAfterFinish => language
            .text("New commits appeared after finish", "完成後又有新的提交")
            .to_string(),
        CleanupBlocker::BranchChangedOrDetached => language
            .text("Branch changed or detached", "分支已切換或分離")
            .to_string(),
        CleanupBlocker::DirtyOrUntracked => language
            .text(
                "Uncommitted or untracked files present",
                "有未提交或未追蹤的檔案",
            )
            .to_string(),
        CleanupBlocker::InProgressOperation => language
            .text("Git operation in progress", "有進行中的 Git 操作")
            .to_string(),
        CleanupBlocker::WorktreeLocked => language
            .text("Worktree is locked", "工作樹已鎖定")
            .to_string(),
        CleanupBlocker::HasSubmodules => language
            .text(
                "Contains submodules (Git refuses non-force removal)",
                "含子模組，Git 不會在不強制的情況下移除",
            )
            .to_string(),
        CleanupBlocker::OpenGitCometTerminal => language
            .text(
                "A built-in terminal is still running here",
                "內建終端仍在使用",
            )
            .to_string(),
        CleanupBlocker::ActiveOrcaAgent => language
            .text(
                "An Orca agent is still active here",
                "仍有 agent 在此工作樹工作",
            )
            .to_string(),
        CleanupBlocker::OrcaSessionUnverifiable => language
            .text(
                "Cannot verify whether known agent left this worktree",
                "無法核實已知 agent 是否已離開此工作樹",
            )
            .to_string(),
        CleanupBlocker::IgnoredFilesChangedOrUnverified => language
            .text(
                "Git-ignored files changed since preview disclosure",
                "被忽略檔案較預覽時有異動或無法核對",
            )
            .to_string(),
        CleanupBlocker::ResolutionUnverified => language
            .text(
                "Conflict resolution could not be verified",
                "無法驗明衝突解法或最終狀態",
            )
            .to_string(),
        CleanupBlocker::DisqualifiedByDrift(msg) => msg.clone(),
        CleanupBlocker::GitRefused(msg) => format!("Git refused: {msg}"),
    }
}

pub(super) fn panel(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    run_id: WorktreeFinishRunId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let state = this.state.clone();
    let Some(run) = state.worktree_finish_runs.iter().find(|r| r.id == run_id) else {
        this.agent_poll = None;
        return div()
            .size_full()
            .p_4()
            .child(language.text(
                "This worktree finish run is no longer available.",
                "這次工作樹收尾的紀錄已清除。",
            ))
            .child(close_button(theme, language, cx));
    };
    sync_agent_poll(this, repo_id, run, cx);
    let mode_label = match run.mode {
        FinishMode::MergeInto => match language {
            Language::English => format!("Merge into {}", run.target.branch),
            Language::TraditionalChinese => format!("合併至 {}", run.target.branch),
        },
        FinishMode::RebaseOnto => match language {
            Language::English => format!("Rebase onto {}", run.target.branch),
            Language::TraditionalChinese => format!("變基至 {}", run.target.branch),
        },
    };
    let phase_label = match run.phase {
        RunPhase::Previewing => language.text("Previewing", "預覽中"),
        RunPhase::AwaitingConfirm { .. } => language.text("Awaiting confirm", "待確認"),
        RunPhase::Running { .. } => language.text("Running", "執行中"),
        RunPhase::Paused { .. } => language.text("Paused", "已暫停"),
        RunPhase::CleanupCheck => language.text("Checking cleanup", "重查清理條件中"),
        RunPhase::CleaningUp => language.text("Cleaning up", "清理工作樹中"),
        RunPhase::Finished => language.text("Finished", "已完成"),
        RunPhase::Aborted => language.text("Aborted", "已中止"),
    };

    let selected = selected_source(run, this.selected_path.as_deref());
    let mut rows = div()
        .id("worktree_finish_queue_rows")
        .debug_selector(|| "worktree_finish_queue_rows".to_string())
        .w(gpui::relative(0.35))
        .max_w(px(420.0))
        .min_w_0()
        .min_h_0()
        .border_r_1()
        .border_color(theme.colors.stroke.subtle)
        .flex()
        .flex_col()
        .overflow_y_scroll();
    let mut detail = div()
        .id("worktree_finish_queue_detail")
        .debug_selector(|| "worktree_finish_queue_detail".to_string())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3();

    for (ix, src) in run.sources.iter().enumerate() {
        let selected = selected == Some(ix);
        let path = src.path.clone();
        rows = rows.child(
            div()
                .id(("worktree_finish_queue_item", ix))
                .debug_selector(move || format!("worktree_finish_queue_item_{ix}"))
                .px_3()
                .py_2()
                .flex_none()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .border_l_2()
                .border_color(if selected {
                    theme.colors.interaction.selected_indicator
                } else {
                    theme.colors.surface.panel
                })
                .control_interaction(
                    controls::InteractionStyle::new(theme),
                    controls::InteractionState::default()
                        .selected(selected, theme.colors.interaction.selected_background),
                )
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{}. {}", ix + 1, src.branch)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(item_label(&src.phase, language)),
                )
                .on_activate(
                    false,
                    controls::ControlActivation::Composite,
                    cx.listener(move |this, _e: &gpui::ClickEvent, _, cx| {
                        this.selected_path = Some(path.clone());
                        cx.notify();
                    }),
                ),
        );
        if !selected {
            continue;
        }
        let status_text = match &src.phase {
            ItemPhase::Queued => {
                if matches!(run.phase, RunPhase::AwaitingConfirm { .. }) && ix >= run.resume_from {
                    let sha_tag = src
                        .locked_head
                        .as_ref()
                        .map(|h| format!(" ({})", short_sha(h)))
                        .unwrap_or_default();
                    match &src.preview {
                        Loadable::Ready(p) => {
                            let conflict_note = if !p.conflict_paths.is_empty() {
                                match language {
                                    Language::English => {
                                        format!(" · {} conflict(s) ⚠", p.conflict_paths.len())
                                    }
                                    Language::TraditionalChinese => {
                                        format!(" · 預判衝突 {} 檔 ⚠", p.conflict_paths.len())
                                    }
                                }
                            } else {
                                String::new()
                            };
                            match language {
                                Language::English => format!(
                                    "Preview ready{sha_tag} · +{}/-{}{conflict_note}",
                                    p.ahead, p.behind
                                ),
                                Language::TraditionalChinese => format!(
                                    "新預覽就緒{sha_tag} · +{}/-{}{conflict_note}",
                                    p.ahead, p.behind
                                ),
                            }
                        }
                        Loadable::Error(err) => format!("⚠ {err}"),
                        _ => language.text("Previewing…", "預覽中…").to_string(),
                    }
                } else {
                    language.text("Queued", "排隊中").to_string()
                }
            }
            ItemPhase::Running(step) => match language {
                Language::English => format!("Running ({step:?})"),
                Language::TraditionalChinese => format!("執行中（{step:?}）"),
            },
            ItemPhase::PausedConflict {
                stops, snapshot, ..
            } => match language {
                Language::English => format!(
                    "Conflict ({} file(s), stop #{stops})",
                    conflict_paths(snapshot).len()
                ),
                Language::TraditionalChinese => format!(
                    "{} 個衝突檔案（第 {stops} 次暫停）",
                    conflict_paths(snapshot).len()
                ),
            },
            ItemPhase::SelectingAiAgent { .. } => language
                .text("Finding default AI agent…", "正在尋找預設 AI 助理…")
                .to_string(),
            ItemPhase::AgentLaunching { agent_id, .. } => match language {
                Language::English => format!("Launching agent {agent_id}…"),
                Language::TraditionalChinese => format!("正在啟動 agent {agent_id}…"),
            },
            ItemPhase::AgentDispatched {
                agent_id,
                session_id,
                agent_state,
                last_polled_at,
                timed_out,
                ..
            } => {
                let state_s = if *timed_out {
                    language.text(
                        "Session status unavailable (timed out)",
                        "查無工作階段狀態（逾時）",
                    )
                } else {
                    match agent_state {
                        Some(AgentSessionState::Working) => language.text("Working", "進行中"),
                        Some(AgentSessionState::Blocked) => language.text("Blocked", "受阻"),
                        Some(AgentSessionState::Waiting) => {
                            language.text("Waiting input", "等待輸入")
                        }
                        Some(AgentSessionState::Done) => {
                            language.text("Ended (rechecking Git)", "已結束（核對 Git 中）")
                        }
                        Some(AgentSessionState::Unknown(_)) => language.text("Unknown", "狀態未知"),
                        None if last_polled_at.is_some() => {
                            language.text("Session status unavailable", "查無工作階段狀態")
                        }
                        None => language.text("Dispatched", "已派工"),
                    }
                };
                match session_id {
                    Some(sid) => format!("Agent {agent_id} ({sid}): {state_s}"),
                    None => format!("Agent {agent_id}: {state_s}"),
                }
            }
            ItemPhase::AwaitingReview { .. } => language
                .text(
                    "Conflicts resolved — review before continuing",
                    "衝突已解，待檢視後繼續",
                )
                .to_string(),
            ItemPhase::AwaitingCredential { .. } => language
                .text(
                    "Waiting for signing passphrase or credentials",
                    "等待簽章密語或認證",
                )
                .to_string(),
            ItemPhase::NeedsDecision { drift, .. } => match drift {
                DriftKind::AdoptCommit {
                    before_head,
                    after_head,
                    ..
                } => match language {
                    Language::English => format!(
                        "Commit detected externally ({} → {}): adopt or rollback?",
                        short_sha(before_head),
                        short_sha(after_head)
                    ),
                    Language::TraditionalChinese => format!(
                        "偵測到外部已提交（{} → {}）：要採納此提交或還原？",
                        short_sha(before_head),
                        short_sha(after_head)
                    ),
                },
                DriftKind::Aborted { .. } => language
                    .text("Operation was aborted externally", "操作已在外部中止")
                    .to_string(),
                DriftKind::SourceMoved {
                    locked_head,
                    current_head,
                    ..
                } => match language {
                    Language::English => format!(
                        "Source moved ({} → {})",
                        short_sha(locked_head),
                        short_sha(current_head)
                    ),
                    Language::TraditionalChinese => format!(
                        "來源分支已移動（{} → {}）",
                        short_sha(locked_head),
                        short_sha(current_head)
                    ),
                },
                DriftKind::TargetMoved {
                    expected_head,
                    current_head,
                    ..
                } => match language {
                    Language::English => format!(
                        "Target moved externally ({} → {})",
                        short_sha(expected_head),
                        short_sha(current_head)
                    ),
                    Language::TraditionalChinese => format!(
                        "目標分支已被外部移動（{} → {}）",
                        short_sha(expected_head),
                        short_sha(current_head)
                    ),
                },
                DriftKind::Unexpected { summary, .. } => summary.clone(),
            },
            ItemPhase::Done(outcome) => match outcome {
                ItemOutcome::FastForwarded { new_head } => match language {
                    Language::English => format!("Fast-forwarded ({})", short_sha(new_head)),
                    Language::TraditionalChinese => format!("已快轉（{}）", short_sha(new_head)),
                },
                ItemOutcome::Merged { commit } => match language {
                    Language::English => format!("Merged ({})", short_sha(commit)),
                    Language::TraditionalChinese => format!("已合併（{}）", short_sha(commit)),
                },
                ItemOutcome::Squashed {
                    commit,
                    content_verified,
                } => {
                    let grade = match content_verified {
                        SquashContentCheck::Verified => language.text("verified", "已驗證"),
                        SquashContentCheck::ReviewedResolution => {
                            language.text("reviewed resolution", "已檢視解法")
                        }
                    };
                    match language {
                        Language::English => format!("Squashed ({}, {grade})", short_sha(commit)),
                        Language::TraditionalChinese => {
                            format!("已 Squash（{}，{grade}）", short_sha(commit))
                        }
                    }
                }
                ItemOutcome::NothingNew => language.text("Nothing new", "沒有新增").to_string(),
                ItemOutcome::Rebased { new_head, commits } => match language {
                    Language::English => format!(
                        "Rebased {commits} commit(s) ({}; target unchanged)",
                        short_sha(new_head)
                    ),
                    Language::TraditionalChinese => {
                        format!("已變基 {commits} 筆（{}；目標未移動）", short_sha(new_head))
                    }
                },
                ItemOutcome::RebasedSquashed { new_head } => match language {
                    Language::English => format!(
                        "Rebased & squashed ({}; target unchanged)",
                        short_sha(new_head)
                    ),
                    Language::TraditionalChinese => {
                        format!("已變基並壓成單筆（{}；目標未移動）", short_sha(new_head))
                    }
                },
            },
            ItemPhase::Skipped(reason) => match reason {
                SkipReason::UserSkipped => language.text("Skipped", "已略過").to_string(),
                SkipReason::AbortedByUser => language.text("Aborted", "已中止").to_string(),
                SkipReason::SourceMovedSkipped => language
                    .text("Skipped (source moved)", "已略過（來源移動）")
                    .to_string(),
            },
            ItemPhase::Failed { message, .. } => format!("✕ {message}"),
        };

        let cleanup_line: Option<String> = match &src.cleanup {
            CleanupOutcome::NotRequested => None,
            CleanupOutcome::Pending => Some(
                language
                    .text("Cleanup: pending batch-end check", "清理：待整批結束重查")
                    .to_string(),
            ),
            CleanupOutcome::Removed => Some(if run.mode == FinishMode::RebaseOnto {
                match language {
                    Language::English => format!(
                        "Folder removed. Local branch '{}' is preserved and NOT merged into '{}'.",
                        src.branch, run.target.branch
                    ),
                    Language::TraditionalChinese => format!(
                        "資料夾已移除，本機分支「{}」保留，尚未併入「{}」。",
                        src.branch, run.target.branch
                    ),
                }
            } else {
                match language {
                    Language::English => format!(
                        "Folder removed. Local branch '{}' is preserved.",
                        src.branch
                    ),
                    Language::TraditionalChinese => {
                        format!("資料夾已移除，本機分支「{}」已保留。", src.branch)
                    }
                }
            }),
            CleanupOutcome::Kept(reason) => Some(match language {
                Language::English => format!("Kept: {}", blocker_text(reason, language)),
                Language::TraditionalChinese => {
                    format!("未清理：{}", blocker_text(reason, language))
                }
            }),
        };

        let mut card = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(theme.ui_text(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(src.branch.clone()),
            )
            .child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(src.path.display().to_string()),
            )
            .child(div().text_size(theme.ui_text(13.0)).child(status_text));
        if let Some(site) = src.phase.conflict_site()
            && site != src.path
        {
            let label = match language {
                Language::English => format!("Execution worktree: {}", site.display()),
                Language::TraditionalChinese => format!("執行工作樹：{}", site.display()),
            };
            card = card.child(div().text_size(theme.ui_text(12.0)).child(label));
        }
        if src.squash {
            card = card.child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .child(language.text("Squash into one commit", "壓成單筆提交")),
            );
        }
        if src.remove_after
            && matches!(src.cleanup, CleanupOutcome::NotRequested)
            && !src.phase.is_terminal()
        {
            card = card.child(div().text_size(theme.ui_text(12.0)).child(language.text(
                "Remove the folder after the batch if cleanup checks pass.",
                "整批結束時，通過清理檢查後會移除資料夾。",
            )));
        }
        if let Some(snapshot) = conflict_snapshot(&src.phase) {
            let paths = conflict_paths(snapshot);
            if !paths.is_empty() {
                let mut files = div()
                    .debug_selector(|| "worktree_finish_actual_conflicts".to_string())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(language.text("Conflicted files", "衝突檔案")),
                    );
                for (file_index, path) in paths.into_iter().enumerate() {
                    let label = path.display().to_string();
                    if run.phase == (RunPhase::Paused { current: ix })
                        && let ItemPhase::PausedConflict { stops, .. } = &src.phase
                    {
                        let file = super::conflict_file::ConflictFile {
                            run: run.id,
                            item: ix,
                            stop: *stops,
                            path: path.clone(),
                        };
                        let id = format!("worktree_finish_conflict_file_{file_index}");
                        let tooltip = if snapshot.unmerged.contains(path) {
                            language.text("Open three-way conflict view", "開啟三方衝突檢視")
                        } else {
                            language
                                .text("Open file with conflict markers", "開啟仍含衝突標記的檔案")
                        };
                        files = files.child(
                            components::Button::new(id.clone(), label)
                                .style(components::ButtonStyle::Outlined)
                                .truncate_label()
                                .on_click(theme, cx, move |_, _, _, cx| cx.emit(file.clone()))
                                .debug_selector(|| id)
                                .gitcomet_tooltip(theme, tooltip.into()),
                        );
                    } else {
                        files = files.child(div().text_size(theme.ui_text(12.0)).child(label));
                    }
                }
                card = card.child(files);
            }
        }
        if let Some(cleanup_str) = cleanup_line {
            card = card.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(cleanup_str),
            );
        }

        if run.phase == (RunPhase::Paused { current: ix }) {
            card = render_paused_item_actions(card, run, ix, theme, language, cx);
            if this.agent_poll.as_ref().is_some_and(|poll| poll.exhausted) {
                card = card.child(div().text_size(theme.ui_text(12.0)).child(language.text(
                    "Automatic checks have ended. Use Poll agent for an update.",
                    "自動查詢已結束，可點選「更新 agent 狀態」繼續追蹤。",
                )));
            }
        }

        for note in &src.cleanup_notes {
            card = card.child(div().text_size(theme.ui_text(11.0)).child(note.clone()));
        }
        detail = detail.child(card);
    }

    let mut notes = div().px_2().py_1().flex().flex_col().gap_1();
    if let Some(error) = &run.last_error {
        notes = notes.child(
            div()
                .text_color(theme.colors.status.danger.foreground)
                .child(error.clone()),
        );
    }
    if let Some(note) = &run.temp_worktree_kept_note {
        notes = notes.child(
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.status.warning.foreground)
                .child(note.clone()),
        );
    }
    if run.cleanup_agent_check_unverified {
        notes = notes.child(
            div()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "Orca CLI was unavailable during cleanup; external agent occupancy was not checked.",
                    "清理時 Orca CLI 不可用，未檢查外部 agent 佔用情形（已依 Git 與內建終端狀態核對）。",
                )),
        );
    }

    // F8: after RefreshPreview, display refreshed preview blockers/warnings and require
    // an explicit second Confirm with the new fingerprint.
    if matches!(
        run.phase,
        RunPhase::Previewing | RunPhase::AwaitingConfirm { .. }
    ) {
        if run.phase == RunPhase::Previewing {
            notes = notes.child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(language.text(
                        "Refreshing preview for updated branch state…",
                        "正在重新預覽更新後的分支狀態…",
                    )),
            );
        }
        for blocker in &run.preview_blockers {
            notes = notes.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.status.danger.foreground)
                    .child(format!("✕ {blocker}")),
            );
        }
        for warning in &run.preview_warnings {
            notes = notes.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.status.warning.foreground)
                    .child(format!("⚠ {warning}")),
            );
        }
    }

    let reconfirm_ready = match run.phase {
        RunPhase::AwaitingConfirm { fingerprint } if run.can_confirm() => Some(fingerprint),
        _ => None,
    };
    let can_abort_refreshed = matches!(
        run.phase,
        RunPhase::Previewing | RunPhase::AwaitingConfirm { .. }
    ) && !run.is_initial_draft();
    let is_finished = !run.is_active();

    let can_abort_paused = matches!(run.phase, RunPhase::Paused { current }
        if run.sources.get(current).is_some_and(|src| !matches!(src.phase, ItemPhase::SelectingAiAgent {..} | ItemPhase::AgentLaunching {..})));
    div()
        .size_full()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(theme.colors.surface.panel)
        .child(
            div()
                .px_4()
                .py_2()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme.colors.stroke.subtle)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(theme.ui_text(15.0))
                        .child(mode_label),
                )
                .child(
                    div()
                        .text_size(theme.ui_text(12.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(phase_label),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .child(rows)
                .child(detail.child(notes)),
        )
        .child(
            div()
                .border_t_1()
                .border_color(theme.colors.stroke.subtle)
                .px_3()
                .py_2()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .when(can_abort_paused, |d| {
                    d.child(
                        components::Button::new(
                            "worktree_finish_abort_remaining",
                            language.text("Abort remaining", "中止剩餘"),
                        )
                        .style(components::ButtonStyle::Danger)
                        .on_click(theme, cx, move |this, _, _, _| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::AbortRemaining {
                                    run_id,
                                    keep_conflict_state: true,
                                },
                            ));
                        })
                        .debug_selector(|| "worktree_finish_abort_remaining".to_string()),
                    )
                })
                .when(can_abort_refreshed, |d| {
                    d.child(
                        components::Button::new(
                            "worktree_finish_reconfirm_abort",
                            language.text("Abort remaining", "中止剩餘"),
                        )
                        .style(components::ButtonStyle::Danger)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::AbortRemaining {
                                    run_id,
                                    keep_conflict_state: true,
                                },
                            ));
                        })
                        .debug_selector(|| "worktree_finish_reconfirm_abort".to_string()),
                    )
                })
                .when_some(reconfirm_ready, |d, fingerprint| {
                    d.child(
                        components::Button::new(
                            "worktree_finish_reconfirm_go",
                            language.text("Confirm refreshed preview", "確認新預覽並繼續"),
                        )
                        .style(components::ButtonStyle::Filled)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            let terminals = this.store.running_terminal_paths();
                            this.store
                                .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Confirm {
                                    run_id,
                                    fingerprint,
                                    running_terminal_paths: terminals,
                                }));
                        })
                        .debug_selector(|| "worktree_finish_reconfirm_go".to_string()),
                    )
                })
                .when(is_finished, |d| {
                    d.child(
                        components::Button::new(
                            "worktree_finish_dismiss_run",
                            language.text("Dismiss", "清除紀錄"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, move |this, _e, _w, cx| {
                            this.store
                                .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Dismiss {
                                    run_id,
                                }));
                            this.close(cx);
                        })
                        .debug_selector(|| "worktree_finish_dismiss_run".to_string()),
                    )
                })
                .child(close_button(theme, language, cx)),
        )
}

fn render_paused_item_actions(
    mut card: gpui::Div,
    run: &WorktreeFinishRun,
    item: usize,
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let run_id = run.id;
    let src = &run.sources[item];
    match &src.phase {
        ItemPhase::PausedConflict {
            site,
            stops,
            before_head,
            snapshot,
        } => {
            if run.mode == FinishMode::MergeInto && src.squash {
                card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.status.warning.foreground)
                        .child(language.text(
                            "This is a Squash merge conflict (no MERGE_HEAD). Resolve conflicts, then use Recheck & Continue or Skip here.",
                            "這是 Squash 合併的衝突（無 MERGE_HEAD）。解完衝突後請在此面板按重新檢查並繼續，或略過此筆。",
                        )),
                );
            }
            let site_open = site.clone();
            let ai_site = site.clone();
            let ai_head = before_head.clone();
            let ai_stops = *stops;
            let has_conflicts =
                !snapshot.unmerged.is_empty() || !snapshot.conflict_marker_paths.is_empty();
            if let Some(error) = &run.agent_dispatch.last_error {
                card = card.child(
                    div()
                        .text_color(theme.colors.status.danger.foreground)
                        .child(error.clone()),
                );
            }
            let mut action_row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    components::Button::new(
                        "worktree_finish_resolve_with_ai",
                        language.text("Resolve with AI", "讓 AI 解決衝突"),
                    )
                    .style(components::ButtonStyle::Filled)
                    .disabled(src.agent_receipt_unknown || !has_conflicts)
                    .on_click(theme, cx, move |this, _, _, _| {
                        this.store.dispatch(Msg::WorktreeFinish(
                            WorktreeFinishMsg::ResolveWithAi {
                                run_id,
                                item,
                                site: ai_site.clone(),
                                stops: ai_stops,
                                before_head: ai_head.clone(),
                            },
                        ));
                    })
                    .debug_selector(|| "worktree_finish_resolve_with_ai".to_string()),
                )
                .child(
                    components::Button::new(
                        "worktree_finish_open_site",
                        language.text("Open conflict worktree", "開啟衝突工作樹"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _e, _w, cx| {
                        this.store.dispatch(Msg::OpenRepo(site_open.clone()));
                        this.close(cx);
                    })
                    .debug_selector(|| "worktree_finish_open_site".to_string()),
                )
                .child(
                    components::Button::new(
                        "worktree_finish_recheck",
                        language.text("Recheck", "重新檢查"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _e, _w, _cx| {
                        this.store
                            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck { run_id }));
                    })
                    .debug_selector(|| "worktree_finish_recheck".to_string()),
                )
                .child(
                    components::Button::new(
                        "worktree_finish_load_agents",
                        language.text("Orca agents…", "派給 Orca agent…"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _e, _w, _cx| {
                        this.store
                            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::LoadAgents {
                                run_id,
                            }));
                    })
                    .debug_selector(|| "worktree_finish_load_agents".to_string()),
                )
                .child(
                    components::Button::new(
                        "worktree_finish_skip",
                        language.text("Skip item", "略過此筆"),
                    )
                    .style(components::ButtonStyle::Danger)
                    .on_click(theme, cx, move |this, _e, _w, _cx| {
                        this.store
                            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::SkipItem { run_id }));
                    })
                    .debug_selector(|| "worktree_finish_skip".to_string()),
                );

            if src.agent_receipt_unknown {
                card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.status.warning.foreground)
                        .child(language.text(
                            "A previous agent launch receipt is uncertain or still active; fresh dispatch is disabled to prevent duplicate agents.",
                            "先前派工收據不明或代理可能仍在執行，已停用重複派工；請先檢查工作區或重新檢查 Git。",
                        )),
                );
            }
            match &run.agent_dispatch.installed {
                Loadable::Ready(agents) if !agents.is_empty() => {
                    for (ix, agent) in agents.iter().enumerate() {
                        let agent_id = agent.id.clone();
                        let label = format!("▶ {}", agent.name);
                        action_row = action_row.child(
                            components::Button::new(
                                format!("worktree_finish_dispatch_agent_{ix}"),
                                label,
                            )
                            .style(components::ButtonStyle::Filled)
                            .disabled(src.agent_receipt_unknown)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::DispatchAgent {
                                        run_id,
                                        agent_id: agent_id.clone(),
                                    },
                                ));
                            })
                            .debug_selector(move || format!("worktree_finish_dispatch_agent_{ix}")),
                        );
                    }
                }
                Loadable::Loading => {
                    action_row = action_row.child(
                        div()
                            .text_size(theme.ui_text(11.0))
                            .text_color(theme.colors.foreground.secondary)
                            .child(language.text("Querying Orca…", "查詢 Orca agent 中…")),
                    );
                }
                Loadable::Error(_) | Loadable::Ready(_) => {
                    if matches!(
                        run.agent_dispatch.availability,
                        Some(AgentDispatchAvailability::NotFound)
                    ) {
                        card = card.child(
                            div()
                                .text_size(theme.ui_text(11.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(language.text(
                                    "Orca CLI not found — resolve conflicts manually in tab.",
                                    "找不到 Orca CLI，請在分頁手動解決衝突。",
                                )),
                        );
                    }
                }
                Loadable::NotLoaded => {}
            }

            card = card.child(action_row);
        }
        ItemPhase::AgentLaunching { agent_id, .. } => {
            card = card.child(
                div()
                    .debug_selector(|| "worktree_finish_agent_launching".to_string())
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(match language {
                        Language::English => {
                            format!("Launching {agent_id}… duplicate launch disabled until receipt returns.")
                        }
                        Language::TraditionalChinese => {
                            format!("正在啟動 {agent_id}… 收到啟動收據前禁止重複派工。")
                        }
                    }),
            );
        }
        ItemPhase::AgentDispatched {
            pending_poll_id,
            session_id,
            last_assistant_message,
            ..
        } => {
            if let Some(msg) = last_assistant_message {
                card = card.child(
                    div()
                        .debug_selector(|| "worktree_finish_agent_message".to_string())
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(msg.clone()),
                );
            }
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        components::Button::new(
                            "worktree_finish_poll_agent",
                            language.text("Poll agent", "更新 agent 狀態"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .disabled(
                            pending_poll_id.is_some()
                                || session_id.as_deref().is_none_or(str::is_empty),
                        )
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::PollAgent { run_id },
                            ));
                        })
                        .debug_selector(|| "worktree_finish_poll_agent".to_string()),
                    )
                    .child(
                        components::Button::new(
                            "worktree_finish_recheck",
                            language.text("Recheck Git", "重新檢查 Git"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store
                                .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck {
                                    run_id,
                                }));
                        })
                        .debug_selector(|| "worktree_finish_recheck".to_string()),
                    )
                    .child(
                        components::Button::new(
                            "worktree_finish_switch_manual",
                            language.text("Switch to manual", "改為手動"),
                        )
                        .style(components::ButtonStyle::Subtle)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::SwitchToManual { run_id },
                            ));
                        })
                        .debug_selector(|| "worktree_finish_switch_manual".to_string()),
                    ),
            );
        }
        ItemPhase::AwaitingReview { site, .. } => {
            let site_open = site.clone();
            card =
                card.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            components::Button::new(
                                "worktree_finish_open_site",
                                language.text("Review in tab", "在分頁檢視差異"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                this.store.dispatch(Msg::OpenRepo(site_open.clone()));
                                this.close(cx);
                            })
                            .debug_selector(|| "worktree_finish_open_site".to_string()),
                        )
                        .child(
                            components::Button::new(
                                "worktree_finish_continue",
                                language.text("Continue", "繼續"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::Continue { run_id },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_continue".to_string()),
                        )
                        .child(
                            components::Button::new(
                                "worktree_finish_skip",
                                language.text("Skip item", "略過此筆"),
                            )
                            .style(components::ButtonStyle::Danger)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::SkipItem { run_id },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_skip".to_string()),
                        ),
                );
        }
        ItemPhase::AwaitingCredential { .. } => {
            card = card.child(
                components::Button::new(
                    "worktree_finish_retry_cred",
                    language.text("Retry step", "重試此步驟"),
                )
                .style(components::ButtonStyle::Filled)
                .on_click(theme, cx, move |this, _e, _w, _cx| {
                    this.store
                        .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::RetryCredential {
                            run_id,
                        }));
                })
                .debug_selector(|| "worktree_finish_retry_cred".to_string()),
            );
        }
        ItemPhase::NeedsDecision { drift, .. } => {
            let mut row = div().flex().flex_wrap().items_center().gap_1();
            match drift {
                DriftKind::AdoptCommit { .. } => {
                    row = row
                        .child(
                            components::Button::new(
                                "worktree_finish_adopt_commit",
                                language.text("Adopt commit", "採納這個提交"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::ResolveDrift {
                                        run_id,
                                        choice: DriftResolution::AdoptCommit,
                                    },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_adopt_commit".to_string()),
                        )
                        .child(
                            components::Button::new(
                                "worktree_finish_rollback_commit",
                                language.text("Rollback to previous HEAD", "還原到原 HEAD"),
                            )
                            .style(components::ButtonStyle::Danger)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::ResolveDrift {
                                        run_id,
                                        choice: DriftResolution::RollbackToBeforeHead,
                                    },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_rollback_commit".to_string()),
                        );
                }
                DriftKind::Aborted { .. } => {
                    row = row
                        .child(
                            components::Button::new(
                                "worktree_finish_requeue",
                                language.text("Retry item", "重試此筆"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::ResolveDrift {
                                        run_id,
                                        choice: DriftResolution::RequeueItem,
                                    },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_requeue".to_string()),
                        )
                        .child(
                            components::Button::new(
                                "worktree_finish_skip",
                                language.text("Skip item", "略過此筆"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, _cx| {
                                    this.store.dispatch(Msg::WorktreeFinish(
                                        WorktreeFinishMsg::ResolveDrift {
                                            run_id,
                                            choice: DriftResolution::SkipItem,
                                        },
                                    ));
                                },
                            ),
                        );
                }
                DriftKind::SourceMoved { .. } => {
                    row = row.child(
                        components::Button::new(
                            "worktree_finish_refresh_source",
                            language.text("Re-preview latest", "重新預覽最新狀態"),
                        )
                        .style(components::ButtonStyle::Filled)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::ResolveDrift {
                                    run_id,
                                    choice: DriftResolution::RefreshPreview,
                                },
                            ));
                        })
                        .debug_selector(|| "worktree_finish_refresh_source".to_string()),
                    );
                    if run.mode == FinishMode::MergeInto {
                        row = row.child(
                            components::Button::new(
                                "worktree_finish_keep_locked",
                                language.text(
                                    "Keep locked commit (cancels cleanup)",
                                    "維持鎖定提交（取消清理）",
                                ),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(theme, cx, move |this, _e, _w, _cx| {
                                this.store.dispatch(Msg::WorktreeFinish(
                                    WorktreeFinishMsg::ResolveDrift {
                                        run_id,
                                        choice: DriftResolution::KeepLockedHead,
                                    },
                                ));
                            })
                            .debug_selector(|| "worktree_finish_keep_locked".to_string()),
                        );
                    }
                    row = row.child(
                        components::Button::new(
                            "worktree_finish_skip",
                            language.text("Skip item", "略過此筆"),
                        )
                        .style(components::ButtonStyle::Subtle)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::ResolveDrift {
                                    run_id,
                                    choice: DriftResolution::SkipItem,
                                },
                            ));
                        }),
                    );
                }
                DriftKind::TargetMoved { .. } => {
                    row = row.child(
                        components::Button::new(
                            "worktree_finish_accept_target",
                            language.text("Re-preview with new target", "以新目標重新預覽"),
                        )
                        .style(components::ButtonStyle::Filled)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::ResolveDrift {
                                    run_id,
                                    choice: DriftResolution::RefreshPreview,
                                },
                            ));
                        }),
                    );
                }
                DriftKind::Unexpected { .. } => {
                    row = row
                        .child(
                            components::Button::new(
                                "worktree_finish_recheck",
                                language.text("Recheck", "重新檢查"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, _cx| {
                                    this.store.dispatch(Msg::WorktreeFinish(
                                        WorktreeFinishMsg::Recheck { run_id },
                                    ));
                                },
                            ),
                        )
                        .child(
                            components::Button::new(
                                "worktree_finish_skip",
                                language.text("Skip item", "略過此筆"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, _cx| {
                                    this.store.dispatch(Msg::WorktreeFinish(
                                        WorktreeFinishMsg::ResolveDrift {
                                            run_id,
                                            choice: DriftResolution::SkipItem,
                                        },
                                    ));
                                },
                            ),
                        );
                }
            }
            card = card.child(row);
        }
        ItemPhase::Failed { output, .. } => {
            if let Some(out) = output {
                card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(out.chars().take(240).collect::<String>()),
                );
            }
            card = card.child(
                div().flex().items_center().gap_1().child(
                    components::Button::new(
                        "worktree_finish_skip",
                        language.text("Skip item", "略過此筆"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _e, _w, _cx| {
                        this.store
                            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::SkipItem { run_id }));
                    }),
                ),
            );
        }
        _ => {}
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_reports_each_actual_conflict_once_across_index_and_marker_results() {
        let snapshot = FinishSnapshot {
            unmerged: vec!["a".into(), "b".into()],
            conflict_marker_paths: vec!["c".into(), "b".into()],
            ..Default::default()
        };
        let paths: Vec<_> = conflict_paths(&snapshot)
            .into_iter()
            .map(PathBuf::as_path)
            .collect();
        assert_eq!(paths, [Path::new("a"), Path::new("b"), Path::new("c")]);
    }

    #[test]
    fn queue_auto_poll_requires_an_exact_live_session_and_waits_for_pending_replies() {
        let run_id = WorktreeFinishRunId(1);
        let mut phase = ItemPhase::AgentDispatched {
            site: "target".into(),
            stops: 2,
            before_head: CommitId("abc".into()),
            agent_id: "agent".into(),
            session_id: None,
            operation_id: None,
            launched_at: std::time::SystemTime::UNIX_EPOCH,
            last_polled_at: None,
            pending_poll_id: None,
            agent_state: None,
            last_assistant_message: None,
            timed_out: false,
            snapshot: FinishSnapshot::default(),
        };
        assert!(poll_target_for_phase(run_id, 3, &phase).is_none());
        if let ItemPhase::AgentDispatched {
            session_id,
            pending_poll_id,
            ..
        } = &mut phase
        {
            *session_id = Some("session".into());
            *pending_poll_id = Some(4);
        }
        let (key, ready) = poll_target_for_phase(run_id, 3, &phase).unwrap();
        assert!(!ready);
        assert_eq!(
            (key.item, key.site.as_path(), key.session.as_str(), key.stop),
            (3, Path::new("target"), "session", 2)
        );
        if let ItemPhase::AgentDispatched {
            pending_poll_id, ..
        } = &mut phase
        {
            *pending_poll_id = None;
        }
        assert!(poll_target_for_phase(run_id, 3, &phase).unwrap().1);
        if let ItemPhase::AgentDispatched { agent_state, .. } = &mut phase {
            *agent_state = Some(AgentSessionState::Done);
        }
        assert!(poll_target_for_phase(run_id, 3, &phase).is_none());
    }
}
