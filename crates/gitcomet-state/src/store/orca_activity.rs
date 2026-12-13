//! Read-only activity for the all-repositories overview. No launch, message
//! contents or cleanup decisions cross this boundary.
use super::{AppStore, RepoId};
use gitcomet_core::domain::Worktree;
use gitcomet_core::services::CancellationToken;
use gitcomet_core::worktree_finish::{AgentDispatchAvailability, AgentSessionState};
use gitcomet_core::worktree_identity::registered_git_dir;

#[derive(Debug, Eq, PartialEq)]
pub enum AgentActivity {
    Active(Vec<(String, AgentSessionState)>),
    NoneObserved,
    NotInstalled,
    Unknown,
}

impl AppStore {
    /// Runs on a worker, using only the registered path and this repo lifetime.
    pub fn worktree_agent_activity(
        &self,
        id: RepoId,
        lifetime: u64,
        tree: &Worktree,
        cancel: &CancellationToken,
    ) -> AgentActivity {
        let common_dir = || {
            self.snapshot()
                .repos
                .iter()
                .find(|r| r.id == id && r.lifetime() == lifetime && r.open.ready().is_some())
                .and_then(|r| r.common_dir.clone())
        };
        let Some(common) = common_dir() else {
            return AgentActivity::Unknown;
        };
        if tree.bare || tree.path.to_str().is_none() || cancel.is_cancelled() {
            return AgentActivity::Unknown;
        }
        let Some(before) = registered_git_dir(&common, tree) else {
            return AgentActivity::Unknown;
        };
        let dispatcher = &self.msg_tx.agent_dispatcher;
        match dispatcher.availability() {
            AgentDispatchAvailability::NotFound => return AgentActivity::NotInstalled,
            AgentDispatchAvailability::Failed(_) => return AgentActivity::Unknown,
            AgentDispatchAvailability::Available { .. } => {}
        }
        let Ok(sessions) = dispatcher.sessions_for_overview(&tree.path, cancel) else {
            return AgentActivity::Unknown;
        };
        if cancel.is_cancelled()
            || common_dir().as_ref() != Some(&common)
            || registered_git_dir(&common, tree).as_ref() != Some(&before)
            || sessions.iter().any(|s| {
                s.session_id.trim().is_empty() || matches!(s.state, AgentSessionState::Unknown(_))
            })
        {
            return AgentActivity::Unknown;
        }
        let active: Vec<_> = sessions
            .into_iter()
            .filter(|s| s.state.is_active())
            .map(|s| {
                let name: String = s
                    .agent_id
                    .trim()
                    .chars()
                    .filter(|ch| {
                        !ch.is_control()
                            && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
                    .take(48)
                    .collect();
                (if name.is_empty() { "?".into() } else { name }, s.state)
            })
            .collect();
        if active.is_empty() {
            AgentActivity::NoneObserved
        } else {
            AgentActivity::Active(active)
        }
    }
}
