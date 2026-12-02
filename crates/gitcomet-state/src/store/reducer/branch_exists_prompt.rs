//! The prompt shown when a branch to create or check out already exists.

use super::{actions_emit_effects, begin_head_changing_local_action};
use crate::model::{AppState, BranchExistsPromptOperation, BranchExistsPromptState};
use crate::msg::{BranchExistsChoice, Effect};
use gitcomet_core::services::CheckoutRemoteBranchMode;

pub(super) fn resolve(
    state: &mut AppState,
    prompt: BranchExistsPromptState,
    choice: BranchExistsChoice,
) -> Vec<Effect> {
    if state.branch_exists_prompt.as_ref() != Some(&prompt) {
        return Vec::new();
    }
    // A reviewed checkout can still be refused or run in another worktree.
    // Its HEAD reload clears the detached tip only if this worktree attached.
    let clears_origin_head = prompt.operation.reviewed_workdir().is_none();
    let effects = match choice {
        BranchExistsChoice::Cancel => {
            state.branch_exists_prompt = None;
            return Vec::new();
        }
        BranchExistsChoice::CheckoutExisting => {
            let approved_workdir = match prompt.operation {
                BranchExistsPromptOperation::GraphRemoteBranch(_)
                | BranchExistsPromptOperation::GraphRemoteNameConflict { .. } => return Vec::new(),
                BranchExistsPromptOperation::RetryRemoteOverwrite(context) => {
                    Some(context.workdir.clone())
                }
                _ => None,
            };
            actions_emit_effects::checkout_branch(prompt.repo_id, prompt.name, approved_workdir)
        }
        BranchExistsChoice::CreateTracking(name) => {
            let (remote, workdir, remote_tip) = match prompt.operation {
                BranchExistsPromptOperation::GraphRemoteBranch(context) => (
                    context.remote.clone(),
                    context.workdir.clone(),
                    context.remote_tip.clone(),
                ),
                BranchExistsPromptOperation::GraphRemoteNameConflict {
                    remote,
                    workdir,
                    remote_tip,
                } => (remote, workdir, remote_tip),
                _ => return Vec::new(),
            };
            let name = name.trim();
            if !gitcomet_core::branch_name::is_valid_branch_name(name) || name == prompt.name {
                return Vec::new();
            }
            actions_emit_effects::checkout_remote_branch(
                prompt.repo_id,
                remote,
                prompt.name,
                name.to_owned(),
                CheckoutRemoteBranchMode::CreateInWorktree {
                    workdir,
                    remote_tip,
                },
            )
        }
        BranchExistsChoice::OverwriteAndCheckout => match prompt.operation {
            BranchExistsPromptOperation::GraphRemoteNameConflict { .. } => return Vec::new(),
            BranchExistsPromptOperation::CreateBranch => {
                actions_emit_effects::create_branch_and_checkout(
                    prompt.repo_id,
                    prompt.name,
                    prompt.target,
                    true,
                )
            }
            BranchExistsPromptOperation::CheckoutRemoteBranch { remote, branch } => {
                actions_emit_effects::checkout_remote_branch(
                    prompt.repo_id,
                    remote,
                    branch,
                    prompt.name,
                    CheckoutRemoteBranchMode::Overwrite,
                )
            }
            BranchExistsPromptOperation::RetryRemoteOverwrite(context)
            | BranchExistsPromptOperation::GraphRemoteBranch(context) => {
                actions_emit_effects::checkout_remote_branch(
                    prompt.repo_id,
                    context.remote.clone(),
                    context.branch.clone(),
                    context.local_branch.clone(),
                    CheckoutRemoteBranchMode::OverwriteIfUnchanged(context),
                )
            }
            BranchExistsPromptOperation::RenameBranch { old_name } => {
                actions_emit_effects::rename_branch(prompt.repo_id, old_name, prompt.name, true)
            }
        },
    };
    state.branch_exists_prompt = None;
    if clears_origin_head
        && let Some(repo) = state
            .repos
            .iter_mut()
            .find(|repo| repo.id == prompt.repo_id)
    {
        repo.set_detached_head_commit(None);
    }
    begin_head_changing_local_action(state, prompt.repo_id);
    effects
}

pub(super) fn show(state: &mut AppState, prompt: BranchExistsPromptState) -> Vec<Effect> {
    if state.repos.iter().any(|repo| repo.id == prompt.repo_id) {
        state.branch_exists_prompt = Some(prompt);
    }
    Vec::new()
}
