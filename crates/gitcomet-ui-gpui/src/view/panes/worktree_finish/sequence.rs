//! Advisory projections belong to a particular setup. No execution or cleanup
//! message can be produced from these results.
use super::pins::{self, Tip};
use super::{WorktreeFinishView, setup};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::services::{CancellationToken, GitRepository};
use gitcomet_core::worktree_finish::MergePrediction;
use gitcomet_state::model::{
    FinishMode, RunPhase, TargetHost, WorktreeFinishRun, WorktreeFinishRunId,
};

#[derive(PartialEq, Eq)]
struct Order {
    repo: RepoId,
    lifetime: u64,
    run: WorktreeFinishRunId,
    fingerprint: u64,
    target: (String, CommitId),
    host: TargetHost,
    tips: Vec<Tip>,
}

impl Order {
    fn capture(run: &WorktreeFinishRun, draft: &setup::SetupDraft) -> Option<Self> {
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            return None;
        };
        if run.sources.len() < 2
            || run.mode != FinishMode::MergeInto
            || run.sources.iter().any(|s| s.squash)
            || !run.can_confirm()
        {
            return None;
        }
        Some(Self {
            repo: run.origin_repo_id,
            lifetime: draft.lifetime,
            run: run.id,
            fingerprint,
            target: (run.target.branch.clone(), run.target.locked_head.clone()?),
            host: run.target.host.clone(),
            tips: run
                .sources
                .iter()
                .map(Tip::capture)
                .collect::<Option<_>>()?,
        })
    }

    fn current(&self, view: &WorktreeFinishView) -> bool {
        let Some(draft) = &view.worktree_finish_setup else {
            return false;
        };
        matches!(view.route, Some((id, WorktreePopoverKind::FinishSetup { .. })) if id == self.repo)
            && draft.belongs_to(&view.state)
            && !view.state.has_active_worktree_finish_run(self.repo)
            && draft
                .matching_preview(&view.state)
                .and_then(|run| Self::capture(run, draft))
                .as_ref()
                == Some(self)
    }

    fn read(&self, repo: &dyn GitRepository, token: &CancellationToken) -> Body {
        let verify = || pins::verify(repo, &self.target, Some(&self.host), &self.tips, token);
        if !verify() {
            return Body::Stale;
        }
        let sources: Vec<_> = self.tips.iter().map(|t| t.commit.clone()).collect();
        let result = repo.merge_sequence_preview(&self.target.1, &sources, token);
        if !verify() {
            return Body::Stale;
        }
        match result {
            Ok(steps) if steps.len() == sources.len() => Body::Steps(steps.into()),
            Ok(_) => Body::Stale,
            Err(err) => Body::Failed(err.to_string()),
        }
    }
}

enum Body {
    Running,
    Steps(Arc<[MergePrediction]>),
    Stale,
    Failed(String),
}

pub(super) struct Simulation {
    order: Arc<Order>,
    token: CancellationToken,
    body: Body,
}

impl Drop for Simulation {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

pub(super) fn discard_outdated(view: &mut WorktreeFinishView) {
    if view
        .simulation
        .as_ref()
        .is_some_and(|s| !s.order.current(view))
    {
        view.simulation = None;
    }
}

fn start(
    view: &mut WorktreeFinishView,
    order: Arc<Order>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    if !order.current(view)
        || view
            .simulation
            .as_ref()
            .is_some_and(|s| matches!(s.body, Body::Running))
    {
        return;
    }
    let token = CancellationToken::new();
    let store = view.store.clone();
    view.simulation = Some(Simulation {
        order: order.clone(),
        token: token.clone(),
        body: Body::Running,
    });
    let cancel = token.clone();
    let read = cx.background_spawn(async move {
        let Some(repo) = store.repository(order.repo, order.lifetime) else {
            return Body::Stale;
        };
        order.read(repo.as_ref(), &token)
    });
    cx.spawn(async move |view, cx| {
        let result = read.await;
        let _ = view.update(cx, |this, cx| {
            if cancel.is_cancelled() {
                return;
            }
            discard_outdated(this);
            if let Some(simulation) = &mut this.simulation {
                simulation.body = result;
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}

pub(super) fn section(
    view: &WorktreeFinishView,
    run: &WorktreeFinishRun,
    draft: &setup::SetupDraft,
    lang: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Option<gpui::Div> {
    if run.sources.len() < 2 || !matches!(run.phase, RunPhase::AwaitingConfirm { .. }) {
        return None;
    }
    let theme = view.theme;
    let mut panel = div()
        .flex_none()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(theme.ui_text(12.))
        .text_color(theme.colors.foreground.secondary);
    if run.mode == FinishMode::RebaseOnto || run.sources.iter().any(|s| s.squash) {
        return Some(
            panel
                .debug_selector(|| "finish_sequence_unsupported".into())
                .child(lang.text(
                    "Order simulation requires Merge with Squash off for every source.",
                    "要模擬合併順序，請選擇「合併」並取消所有來源的「壓縮」。",
                )),
        );
    }
    let order = Arc::new(Order::capture(run, draft)?);
    let simulation = view.simulation.as_ref().filter(|s| s.order == order);
    let (id, title) = match simulation.map(|s| &s.body) {
        None => (
            "finish_sequence_start",
            lang.text("Simulate merge order", "模擬合併順序"),
        ),
        Some(Body::Running) => (
            "finish_sequence_cancel",
            lang.text("Cancel simulation", "取消模擬"),
        ),
        Some(Body::Stale) => (
            "finish_sequence_refresh",
            lang.text("Refresh preview", "重新預覽"),
        ),
        _ => (
            "finish_sequence_again",
            lang.text("Simulate again", "重新模擬"),
        ),
    };
    let was_running = simulation.is_some_and(|s| matches!(s.body, Body::Running));
    let previous = simulation.map(|s| s.token.clone());
    let selected = order.clone();
    panel = panel.child(
        components::Button::new(id, title)
            .style(components::ButtonStyle::Outlined)
            .on_click(theme, cx, move |this, _, window, cx| {
                if previous.is_some() != this.simulation.is_some()
                    || was_running
                        != this
                            .simulation
                            .as_ref()
                            .is_some_and(|s| matches!(s.body, Body::Running))
                    || previous
                        .as_ref()
                        .is_some_and(CancellationToken::is_cancelled)
                    || !selected.current(this)
                {
                    return;
                }
                window.focus(&this.focus, cx);
                match this.simulation.as_ref().map(|s| &s.body) {
                    Some(Body::Running) => this.simulation = None,
                    Some(Body::Stale) => {
                        if let Some(draft) = &mut this.worktree_finish_setup {
                            draft.refresh_after_comparison();
                        }
                        setup::trigger_preview_if_needed(this);
                    }
                    _ => start(this, selected.clone(), cx),
                }
                cx.notify();
            })
            .debug_selector(move || id.into()),
    );
    let Some(simulation) = simulation else {
        return Some(panel);
    };
    let warning = |text: String| {
        div()
            .text_color(theme.colors.status.danger.foreground)
            .child(text)
    };
    Some(match &simulation.body {
        Body::Running => {
            panel.child(lang.text("Checking the selected order…", "正在依選定順序檢查…"))
        }
        Body::Stale => panel.child(
            warning(
                lang.text(
                    "Cannot verify the current worktrees or commits. Refresh the preview.",
                    "無法確認工作樹或提交仍符合預覽，請重新預覽。",
                )
                .into(),
            )
            .debug_selector(|| "finish_sequence_stale".into()),
        ),
        Body::Failed(error) => panel.child(warning(format!(
            "{} · {error}",
            lang.text("Could not simulate", "無法模擬")
        ))),
        Body::Steps(steps) => {
            let target = format!("{} {}", order.target.0, order.target.1.short());
            let note = match lang {
                Language::English => format!(
                    "Starting at {target}. Predictions only. Reorder sources to try another sequence."
                ),
                Language::TraditionalChinese => {
                    format!("從 {target} 依序推算。結果僅供參考，可調整來源順序再試。")
                }
            };
            panel
                .child(note)
                .child(rows(order, steps.clone(), theme, lang, cx))
        }
    })
}

fn rows(
    order: Arc<Order>,
    steps: Arc<[MergePrediction]>,
    theme: AppTheme,
    lang: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    let (insert_at, path_count) = steps
        .iter()
        .enumerate()
        .find_map(|(i, step)| match step {
            MergePrediction::Conflict(paths) => Some((i + 1, paths.len())),
            _ => None,
        })
        .unwrap_or((steps.len(), 0));
    let count = steps.len() + path_count;
    let height = theme.ui_text(25.);
    gpui::uniform_list(
        "finish_sequence_list",
        count,
        cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
            range
                .filter_map(|i| {
                    let (id, text, warn) = if (insert_at..insert_at + path_count).contains(&i) {
                        let MergePrediction::Conflict(paths) = &steps[insert_at - 1] else {
                            return None;
                        };
                        let index = i - insert_at;
                        (
                            format!("finish_sequence_path_{index}"),
                            format!("    {:?}", paths.get(index)?),
                            true,
                        )
                    } else {
                        let i = if i < insert_at { i } else { i - path_count };
                        let step = steps.get(i)?;
                        let tip = &order.tips[i];
                        let (key, label, warn) = match step {
                            MergePrediction::AlreadyIncluded => (
                                "included",
                                lang.text("Already included", "已包含").into(),
                                false,
                            ),
                            MergePrediction::FastForward => {
                                ("ff", lang.text("Fast-forward", "快轉").into(), false)
                            }
                            MergePrediction::MergeCommit => {
                                ("merge", lang.text("Merge commit", "合併提交").into(), false)
                            }
                            MergePrediction::NotRun => (
                                "skipped",
                                lang.text("Not simulated", "未模擬").into(),
                                false,
                            ),
                            MergePrediction::Conflict(paths) => (
                                "conflict",
                                format!(
                                    "{} ({})",
                                    lang.text("Predicted conflict", "預測衝突"),
                                    paths.len()
                                ),
                                true,
                            ),
                            MergePrediction::Unknown(reason) => (
                                "unknown",
                                format!("{} · {reason}", lang.text("Unknown", "無法判定")),
                                true,
                            ),
                        };
                        (
                            format!("finish_sequence_{key}_{i}"),
                            format!("{}. {label} · {} {}", i + 1, tip.branch, tip.commit.short()),
                            warn,
                        )
                    };
                    Some(
                        div()
                            .id(("finish_sequence_row", i))
                            .h(height)
                            .truncate()
                            .min_w_0()
                            .text_color(if warn {
                                theme.colors.status.danger.foreground
                            } else {
                                theme.colors.foreground.primary
                            })
                            .child(text.clone())
                            .gitcomet_tooltip(theme, text.into())
                            .debug_selector(move || id)
                            .into_any_element(),
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .h(height * count.min(7) as f32)
    .min_w_0()
}
