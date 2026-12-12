//! Updating one linked checkout from a locally available primary branch or upstream.
use crate::domain::CommitId;
use crate::services::CommandOutput;
use crate::worktree_finish::FinishOperation;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WorktreeSyncBase {
    #[default]
    Primary,
    Upstream,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorktreeSyncStrategy {
    FastForward,
    Merge,
    Rebase,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeSyncPreview {
    pub base: WorktreeSyncBase,
    pub worktree: PathBuf,
    pub branch: String,
    pub head: CommitId,
    pub base_ref: String,
    pub base_head: CommitId,
    pub primary_branch: String,
    pub upstream_ref: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub dirty: bool,
    pub operation: FinishOperation,
    pub available: Vec<WorktreeSyncStrategy>,
    pub recommended: Option<WorktreeSyncStrategy>,
    pub blocked_reason: Option<String>,
    /// Rechecked at execution along with the paths, tips and strategy preconditions.
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub primary_head: CommitId,
    pub status_fingerprint: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorktreeSyncOutcome {
    UpToDate,
    Applied(CommandOutput),
    Conflicted {
        output: CommandOutput,
        first_unmerged_path: PathBuf,
    },
}
