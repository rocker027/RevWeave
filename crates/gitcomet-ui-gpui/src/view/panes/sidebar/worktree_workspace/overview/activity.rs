//! Short-lived, read-only Orca observations scoped to one displayed checkout.
//! Queue reports and the mandatory checks before removal remain independent.
use super::*;
use gitcomet_state::store::orca_activity::AgentActivity;
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Observation {
    token: CancellationToken,
    result: Option<(Instant, AgentActivity)>,
}

impl Drop for Observation {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

pub(super) struct Label {
    pub kind: &'static str,
    pub text: String,
}

impl Observation {
    pub(super) fn label(&self, now: Instant, lang: Language) -> Label {
        let (kind, message) = match &self.result {
            None => ("checking", lang.text("Checking Orca…", "正在查詢 Orca…")),
            Some((at, _)) if now.saturating_duration_since(*at) >= TTL => (
                "expired",
                lang.text("Orca status expired · recheck", "Orca 狀態已過期，請重查"),
            ),
            Some((_, AgentActivity::NoneObserved)) => (
                "none",
                lang.text(
                    "No active Orca sessions found",
                    "未發現進行中的 Orca 工作階段",
                ),
            ),
            Some((_, AgentActivity::Unknown)) => (
                "unknown",
                lang.text("Orca activity unknown", "無法確認 Orca 占用狀態"),
            ),
            Some((_, AgentActivity::NotInstalled)) => (
                "missing",
                lang.text(
                    "Orca not found · activity unknown",
                    "找不到 Orca，無法確認占用狀態",
                ),
            ),
            Some((_, AgentActivity::Active(agents))) => {
                let mut names = Vec::new();
                for (name, state) in agents.iter().take(8) {
                    let status = match state {
                        AgentSessionState::Working => lang.text("working", "處理中"),
                        AgentSessionState::Waiting => lang.text("waiting", "等待中"),
                        AgentSessionState::Blocked => lang.text("blocked", "受阻"),
                        _ => continue,
                    };
                    names.push(format!("{name} · {status}"));
                }
                if agents.len() > names.len() {
                    names.push(format!("+{}", agents.len() - names.len()));
                }
                return Label {
                    kind: "active",
                    text: format!("Orca ({})  {}", agents.len(), names.join("   ")),
                };
            }
        };
        Label {
            kind,
            text: message.to_owned(),
        }
    }
}

impl SidebarPaneView {
    pub(super) fn check_overview_agents(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(data) = self
            .worktree_overview
            .as_mut()
            .and_then(|o| o.data.as_mut())
        else {
            return;
        };
        let mut jobs = Vec::new();
        for row in &mut data.rows {
            row.activity = Observation::default();
            if row.status.available && !row.tree.bare && row.source.valid(&self.state) {
                jobs.push((
                    row.source.clone(),
                    row.tree.clone(),
                    row.activity.token.clone(),
                ));
            } else {
                row.activity.result =
                    Some((cx.background_executor().now(), AgentActivity::Unknown));
            }
        }
        let store = self.store.clone();
        cx.spawn(async move |pane, cx| {
            // A single query at a time bounds local CLI fan-out. Git status
            // and navigation are already usable while this loop runs.
            for (source, tree, token) in jobs {
                if token.is_cancelled() {
                    continue;
                }
                let request = token.clone();
                let store = store.clone();
                let worktree = tree.clone();
                let value = cx
                    .background_spawn(async move {
                        store.worktree_agent_activity(
                            source.id,
                            source.lifetime,
                            &worktree,
                            &request,
                        )
                    })
                    .await;
                if token.is_cancelled() {
                    continue;
                }
                let _ = pane.update(cx, |this, cx| {
                    if token.is_cancelled() || !source.valid(&this.state) {
                        return;
                    }
                    let Some(row) = this
                        .worktree_overview
                        .as_mut()
                        .and_then(|o| o.data.as_mut())
                        .and_then(|data| {
                            data.rows
                                .iter_mut()
                                .find(|r| r.source.id == source.id && r.tree == tree)
                        })
                    else {
                        return;
                    };
                    row.activity.result = Some((cx.background_executor().now(), value));
                    cx.notify();
                    cx.spawn(async move |pane, cx| {
                        cx.background_executor().timer(TTL).await;
                        if !token.is_cancelled() {
                            let _ = pane.update(cx, |_, cx| cx.notify());
                        }
                    })
                    .detach();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
