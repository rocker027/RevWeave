//! Merging or rebasing a row's branch onto the base through the worktree
//! finish flow. Finishing works on worktrees, so a branch without one gets a
//! worktree first; the finish setup opens once the worktree list shows it.

use super::WorktreeFinishView;
use super::model::{self, RowLock};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};
use gitcomet_core::domain::Upstream;
use gitcomet_core::path_utils::canonicalize_or_original;
use gitcomet_core::services::WorktreeCheckout;
use gitcomet_state::model::FinishMode;
use std::path::{Path, PathBuf};

/// Under the product's state directory, apart from the finish flow's own
/// temporary target worktrees.
const WORKTREE_DIR: &str = "branch-status-worktrees";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) enum FinishSource {
    /// The worktree already holding the branch.
    Worktree(PathBuf),
    /// A new worktree for `branch`, made by `checkout`.
    Create {
        branch: String,
        checkout: WorktreeCheckout,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct FinishOffer {
    pub source: FinishSource,
    /// The local branch the base stands for. Only a branch that already has
    /// a worktree is offered without one, and then the setup picks a target.
    pub target: Option<String>,
    pub can_rebase: bool,
    /// The target sits at another commit than the measured base, so the
    /// row's state may not describe the actual merge or rebase.
    pub target_differs: bool,
}

/// What the row may do: only branches with commits the base lacks, and never
/// a row locked as the base or a branch a running finish protects. Nothing is
/// offered until the worktree list is loaded, so a checked-out branch is
/// never given a second worktree, nor while Git is unavailable, since the
/// store then drops the request without a trace.
pub(in crate::view) fn finish_offer(
    state: &AppState,
    repo: &RepoState,
    base: &model::BaseOption,
    status: &BranchBaseStatus,
) -> Option<FinishOffer> {
    let diverged = match status.state() {
        BranchBaseState::Ahead => false,
        BranchBaseState::Diverged => true,
        _ => return None,
    };
    repo.worktrees.ready()?;
    if !state.git_runtime.is_available()
        || model::row_lock(state, repo, &base.refname, status) == Some(RowLock::Base)
    {
        return None;
    }
    let remote = model::remote_only(repo, &status.name);
    let branch = remote
        .as_ref()
        .map_or(status.name.as_str(), |remote| remote.branch.as_str());
    let target = base_target(repo, &base.refname);
    if state.worktree_finish_protects_branch(repo.id, branch) || target.as_deref() == Some(branch) {
        return None;
    }
    let source = match (&remote, model::holding_worktree(repo, branch)) {
        (None, Some(path)) => FinishSource::Worktree(path.to_path_buf()),
        (None, None) => FinishSource::Create {
            branch: branch.to_owned(),
            checkout: WorktreeCheckout::Existing {
                reference: branch.to_owned(),
            },
        },
        (Some(remote), _) if target.is_some() => FinishSource::Create {
            branch: branch.to_owned(),
            checkout: WorktreeCheckout::TrackRemote {
                name: branch.to_owned(),
                upstream: Upstream {
                    remote: remote.remote.clone(),
                    branch: remote.branch.clone(),
                },
            },
        },
        (Some(_), _) => return None,
    };
    if target.is_none() && !matches!(source, FinishSource::Worktree(_)) {
        return None;
    }
    let target_differs = target
        .as_deref()
        .and_then(|target| local_tip(repo, target))
        .is_some_and(|tip| *tip != base.tip);
    Some(FinishOffer {
        source,
        can_rebase: diverged && remote.is_none() && target.is_some(),
        target,
        target_differs,
    })
}

fn local_tip<'a>(repo: &'a RepoState, name: &str) -> Option<&'a gitcomet_core::domain::CommitId> {
    repo.branches
        .ready()?
        .iter()
        .find(|branch| branch.name == name)
        .map(|branch| &branch.target)
}

/// A local base is its own target. A remote base targets the local branch of
/// its name tracking it, then any local branch tracking it, then an
/// untracked local branch of its name; without one there is nothing local to
/// merge into.
fn base_target(repo: &RepoState, base_refname: &str) -> Option<String> {
    let locals = repo.branches.ready()?;
    if let Some(name) = base_refname.strip_prefix("refs/heads/") {
        return locals
            .iter()
            .any(|branch| branch.name == name)
            .then(|| name.to_owned());
    }
    let label = base_refname.strip_prefix("refs/remotes/")?;
    let remote = repo
        .remote_branches
        .ready()?
        .iter()
        .find(|branch| format!("{}/{}", branch.remote, branch.name) == label)?;
    let tracks = |branch: &&gitcomet_core::domain::Branch| {
        branch.upstream.as_ref().is_some_and(|upstream| {
            upstream.remote == remote.remote && upstream.branch == remote.name
        })
    };
    let same_name = |branch: &&gitcomet_core::domain::Branch| branch.name == remote.name;
    locals
        .iter()
        .find(|branch| same_name(branch) && tracks(branch))
        .or_else(|| locals.iter().find(tracks))
        .or_else(|| {
            locals
                .iter()
                .find(|branch| same_name(branch) && branch.upstream.is_none())
        })
        .map(|branch| branch.name.clone())
}

/// A finish waiting for the worktree it asked for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct PendingFinish {
    /// The row that asked, so its button can show the wait.
    pub row: String,
    /// The local branch the new worktree checks out.
    pub branch: String,
    pub path: PathBuf,
    pub target: String,
    pub mode: FinishMode,
    /// The base it was asked against; another base makes the target stale.
    pub base_ref: String,
    /// The repository's command log count when it was asked: a command
    /// finishing since then shows the request was taken up even when the
    /// running count was never seen.
    pub log_seq: u64,
    /// Set once the request was seen taken up, so a failure is not assumed
    /// before that.
    pub started: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) enum PendingStep {
    Wait {
        started: bool,
    },
    /// Open the setup on this worktree; `remove_after` when this view made
    /// it.
    Open {
        path: PathBuf,
        remove_after: bool,
    },
    Abandon,
}

/// The worktree is found by branch, not path: Git lists the resolved path.
/// `checked_out` says whether the requested folder holds a worktree (`.git`).
/// The setup needs the branch list too, so a reloading list waits.
/// `base_ref` is the current base, `None` while the lists naming it reload.
pub(in crate::view) fn advance_pending(
    pending: &PendingFinish,
    repo: &RepoState,
    base_ref: Option<&str>,
    checked_out: bool,
    root: &Path,
) -> PendingStep {
    if base_ref.is_some_and(|base_ref| base_ref != pending.base_ref) {
        return PendingStep::Abandon;
    }
    if let Some(path) = model::holding_worktree(repo, &pending.branch)
        && repo.branches.ready().is_some()
    {
        return PendingStep::Open {
            path: path.to_path_buf(),
            remove_after: made_here(path, root),
        };
    }
    let running = repo.worktrees_in_flight > 0;
    let started = pending.started || running || repo.feedback.command_log_seq != pending.log_seq;
    if started && !running && !checked_out {
        PendingStep::Abandon
    } else {
        PendingStep::Wait { started }
    }
}

/// Whether the worktree lives where this view makes worktrees, including one
/// left by an earlier wait that was stopped or a setup that was closed.
pub(in crate::view) fn made_here(path: &Path, root: &Path) -> bool {
    canonicalize_or_original(path.to_path_buf())
        .starts_with(canonicalize_or_original(root.to_path_buf()))
}

/// The first free folder for `branch` under `root`.
pub(in crate::view) fn new_worktree_path(
    root: &Path,
    branch: &str,
    taken: impl Fn(&Path) -> bool,
) -> PathBuf {
    let name: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let mut path = root.join(&name);
    let mut suffix = 2;
    while taken(&path) {
        path = root.join(format!("{name}-{suffix}"));
        suffix += 1;
    }
    path
}

fn worktree_root() -> PathBuf {
    gitcomet_core::platform::dirs::state_dir()
        .unwrap_or_else(|| {
            std::env::temp_dir().join(gitcomet_core::identity::current().directory_name())
        })
        .join(WORKTREE_DIR)
}

/// Moves a waiting finish along; called on every model change.
pub(in crate::view) fn sync_pending(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(pending) = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.pending_finish.clone())
    else {
        return;
    };
    let Some(repo) = model::repo_by_id(&this.state, repo_id) else {
        return;
    };
    // A base missing from loaded lists is gone; from reloading ones, unknown.
    let base_ref = match super::current_base(this, repo_id) {
        Some(model::BaseChoice::Ready(base)) => Some(base.refname),
        _ if repo.branches.ready().is_some() && repo.remote_branches.ready().is_some() => {
            Some(String::new())
        }
        _ => None,
    };
    let checked_out = pending.path.join(".git").is_file();
    match advance_pending(
        &pending,
        repo,
        base_ref.as_deref(),
        checked_out,
        &worktree_root(),
    ) {
        PendingStep::Wait { started } => {
            if let Some(draft) = this.branch_status.as_mut()
                && let Some(waiting) = draft.pending_finish.as_mut()
            {
                waiting.started = started;
            }
        }
        PendingStep::Abandon => {
            if let Some(draft) = this.branch_status.as_mut() {
                draft.pending_finish = None;
            }
        }
        PendingStep::Open { path, remove_after } => {
            this.show_in_place(repo_id, setup_route(path.clone(), &pending), cx);
            if remove_after {
                super::super::setup::remove_source_after(this, &path);
            }
        }
    }
}

fn setup_route(path: PathBuf, pending: &PendingFinish) -> WorktreePopoverKind {
    WorktreePopoverKind::FinishSetup {
        preselected: vec![path],
        target: Some(pending.target.clone()),
        mode: Some(pending.mode),
    }
}

fn start(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    row: &str,
    offer: &FinishOffer,
    mode: FinishMode,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let (branch, checkout, target) = match (&offer.source, &offer.target) {
        (FinishSource::Worktree(path), target) => {
            let kind = WorktreePopoverKind::FinishSetup {
                preselected: vec![path.clone()],
                target: target.clone(),
                mode: target.is_some().then_some(mode),
            };
            this.open(repo_id, kind, None, window, cx);
            if made_here(path, &worktree_root()) {
                super::super::setup::remove_source_after(this, path);
            }
            return;
        }
        (FinishSource::Create { branch, checkout }, Some(target)) => {
            (branch.clone(), checkout.clone(), target.clone())
        }
        (FinishSource::Create { .. }, None) => return,
    };
    let Some(model::BaseChoice::Ready(base)) = super::current_base(this, repo_id) else {
        return;
    };
    let Some(repo) = model::repo_by_id(&this.state, repo_id) else {
        return;
    };
    let listed = repo.worktrees.ready().cloned().unwrap_or_default();
    let log_seq = repo.feedback.command_log_seq;
    let path = new_worktree_path(&worktree_root(), &branch, |path| {
        path.exists() || listed.iter().any(|tree| tree.path == path)
    });
    let Some(draft) = this.branch_status.as_mut() else {
        return;
    };
    draft.pending_finish = Some(PendingFinish {
        row: row.to_owned(),
        branch,
        path: path.clone(),
        target,
        mode,
        base_ref: base.refname,
        log_seq,
        started: false,
    });
    this.store.dispatch(Msg::AddWorktree {
        repo_id,
        path,
        checkout,
        open_after: false,
    });
    cx.notify();
}

/// The merge and rebase buttons of the inspector's action bar. While a
/// worktree is being made every row shows that wait instead, which a click
/// cancels: one wait at a time, since a second request would leave the first
/// worktree with nothing to finish it.
pub(in crate::view) fn buttons(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    base: &model::BaseOption,
    status: &BranchBaseStatus,
    repo: &RepoState,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Vec<AnyElement> {
    let theme = this.theme;
    let language = Language::current(cx);
    if let Some(pending) = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.pending_finish.as_ref())
    {
        let label = match language {
            Language::English => format!(
                "Creating a worktree for {}… (click to stop waiting)",
                pending.branch
            ),
            Language::TraditionalChinese => {
                format!("正在為 {} 建立工作樹…（按此停止等待）", pending.branch)
            }
        };
        let cancel = components::Button::new("branch_status_finish_wait", label)
            .style(components::ButtonStyle::Subtle)
            .on_click(theme, cx, |this, _, _, cx| {
                if let Some(draft) = this.branch_status.as_mut() {
                    draft.pending_finish = None;
                }
                cx.notify();
            })
            .debug_selector(|| "branch_status_finish_wait".to_string());
        return vec![cancel.into_any_element()];
    }
    let Some(offer) = finish_offer(&this.state, repo, base, status) else {
        return Vec::new();
    };
    let mut items = vec![mode_button(
        this,
        repo_id,
        status,
        &offer,
        FinishMode::MergeInto,
        cx,
    )];
    if offer.can_rebase {
        items.push(mode_button(
            this,
            repo_id,
            status,
            &offer,
            FinishMode::RebaseOnto,
            cx,
        ));
    }
    for hint in hints(language, status, base, &offer) {
        items.push(
            div()
                .w_full()
                .text_size(theme.ui_text(11.5))
                .text_color(theme.colors.foreground.secondary)
                .child(hint)
                .into_any_element(),
        );
    }
    items
}

fn mode_button(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    status: &BranchBaseStatus,
    offer: &FinishOffer,
    mode: FinishMode,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    let language = Language::current(cx);
    let label = match &offer.target {
        Some(target) => format!("{} {target}…", verb(language, mode)),
        None => language
            .text("Finish worktree…", "前往工作樹收尾…")
            .to_owned(),
    };
    let id = match mode {
        FinishMode::MergeInto => "branch_status_merge",
        FinishMode::RebaseOnto => "branch_status_rebase",
    };
    let row = status.name.clone();
    let offer = offer.clone();
    let tooltip: SharedString = label.clone().into();
    components::Button::new(id, label)
        .style(components::ButtonStyle::Outlined)
        // 目標分支名可能很長，截斷後以提示顯示完整文字。
        .truncate_label()
        .on_click(this.theme, cx, move |this, _, window, cx| {
            start(this, repo_id, &row, &offer, mode, window, cx);
        })
        .gitcomet_tooltip(this.theme, tooltip)
        .debug_selector(move || id.to_string())
        .into_any_element()
}

fn verb(language: Language, mode: FinishMode) -> &'static str {
    match mode {
        FinishMode::MergeInto => language.text("Merge into", "合併進"),
        FinishMode::RebaseOnto => language.text("Rebase onto", "Rebase 到"),
    }
}

fn hints(
    language: Language,
    status: &BranchBaseStatus,
    base: &model::BaseOption,
    offer: &FinishOffer,
) -> Vec<String> {
    let mut hints = Vec::new();
    if offer.target_differs
        && let Some(target) = &offer.target
    {
        hints.push(match language {
            Language::English => format!(
                "Local {target} is at another commit than {}; the finish preview shows the actual result.",
                base.label
            ),
            Language::TraditionalChinese => format!(
                "本機 {target} 與基準 {} 指向不同提交；實際結果以收尾預覽為準。",
                base.label
            ),
        });
    }
    hints.extend(create_hint(language, status, offer));
    hints
}

fn create_hint(
    language: Language,
    status: &BranchBaseStatus,
    offer: &FinishOffer,
) -> Option<String> {
    let FinishSource::Create { branch, checkout } = &offer.source else {
        return None;
    };
    Some(match checkout {
        WorktreeCheckout::TrackRemote { .. } => match language {
            Language::English => format!(
                "Creates local branch {branch} tracking {} and a worktree for it first; the local branch stays after the finish or a cancel.",
                status.name
            ),
            Language::TraditionalChinese => format!(
                "會先建立追蹤 {} 的本機分支 {branch} 與工作樹；完成或取消後本機分支都會保留。",
                status.name
            ),
        },
        _ => language
            .text(
                "Checks this branch out in a new worktree first; the finish removes its folder by default.",
                "會先為此分支建立工作樹；收尾預設完成後移除該資料夾。",
            )
            .to_owned(),
    })
}

#[cfg(test)]
mod tests;
