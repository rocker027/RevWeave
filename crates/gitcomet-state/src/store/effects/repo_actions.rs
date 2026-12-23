use crate::model::{BranchExistsPromptOperation, BranchExistsPromptState};
use crate::msg::{InternalMsg, Msg, RepoActionKind, RepoPathList};
use crate::store::repository_runtime::RepositoryRuntimes;
use gitcomet_core::auth::StagedGitAuth;
use gitcomet_core::domain::DiscardTarget;
use gitcomet_core::error::{Error, ErrorKind, GitFailureId};
use gitcomet_core::services::{
    CheckoutRemoteBranchMode, GitBackend, GitHooks, GitRepository, GraphRemoteCheckoutOutcome,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod branch_status;
pub(super) use branch_status::{
    schedule_delete_branches_contained_in, schedule_load_branch_commits,
    schedule_load_branch_status,
};

use super::super::{RepoId, executor::TaskExecutor, worker_channel::StoreWorkerSender};
use super::util::{
    GitOperationTask, SKIPPING_HOOKS_CONTEXT, message_subject, missing_repo_error, path_context,
    paths_context, run_with_git_auth, send_or_log, short_commit_id, single_line_context,
    spawn_with_repo, spawn_with_repo_or_else,
};

/// Runs a repo action against the repo's handle, or finishes it at once when
/// the worker holds none (the tab is still opening, or its open failed).
///
/// The reducer counted the action in flight when it dispatched the effect, and
/// only the completion releases that count, so a silently dropped action would
/// leave the stage, unstage and discard controls disabled for good.
fn spawn_repo_action(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    repo_id: RepoId,
    msg_tx: StoreWorkerSender,
    action: RepoActionKind,
    task: impl FnOnce(Arc<dyn GitRepository>, StoreWorkerSender) + Send + 'static,
) {
    spawn_with_repo_or_else(
        executor,
        repos,
        repo_id,
        msg_tx,
        move |repo, msg_tx| {
            let gate = super::super::mutation_gate::for_repo(repo.as_ref());
            let _mutation = gate.read().unwrap_or_else(|error| error.into_inner());
            let admission = super::super::repository_requirement::check(
                repo.as_ref(),
                action.repository_requirement(),
            )
            .and_then(|()| super::super::repair_gate::git(&repo.spec().workdir));
            let _worktree = match admission {
                Ok(lease) => lease,
                Err(error) => {
                    send_or_log(
                        &msg_tx,
                        Msg::Internal(InternalMsg::repo_action_not_started(
                            repo_id, action, None, error,
                        )),
                    );
                    return;
                }
            };
            let tracking_repo = action.changes_tracking().then(|| Arc::clone(&repo));
            let tracking_sender = msg_tx.clone();
            task(repo, msg_tx);
            if let Some(repo) = tracking_repo {
                tracking_sender.refresh_other_tracking(repo_id, repo.as_ref());
            }
        },
        move |msg_tx| {
            send_or_log(
                &msg_tx,
                Msg::Internal(InternalMsg::repo_action_not_started(
                    repo_id,
                    action,
                    None,
                    missing_repo_error(repo_id),
                )),
            );
        },
    );
}

fn schedule_repo_action_with_hook<F, H, M>(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    action: RepoActionKind,
    context: Option<String>,
    run: F,
    hook: H,
    finish: M,
) where
    F: FnOnce(Arc<dyn GitRepository>) -> Result<(), Error> + Send + 'static,
    H: FnOnce(&StoreWorkerSender, RepoId, &Result<(), Error>) + Send + 'static,
    M: FnOnce(RepoId, Result<(), Error>) -> InternalMsg + Send + 'static,
{
    spawn_repo_action(
        executor,
        repos,
        repo_id,
        msg_tx,
        action,
        move |repo, msg_tx| {
            let operation =
                GitOperationTask::start(repo_id, action.hook_activity_label(), context, &msg_tx);
            let result = {
                let _scope = operation.attach();
                run(repo)
            };
            hook(&msg_tx, repo_id, &result);
            let outcome = GitOperationTask::outcome(&result);
            let message = finish(repo_id, result);
            operation.finish(outcome, message);
        },
    );
}

fn schedule_repo_action_with_result<T, F, M>(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    label: &'static str,
    context: Option<String>,
    run: F,
    finish: M,
) where
    T: Send + 'static,
    F: FnOnce(Arc<dyn GitRepository>) -> Result<T, Error> + Send + 'static,
    M: FnOnce(RepoId, Result<T, Error>) -> InternalMsg + Send + 'static,
{
    // See `spawn_repo_action`: a missing handle must still complete the action.
    if !repos.has_repository(&repo_id) {
        if !msg_tx.is_cancelled() {
            send_or_log(
                &msg_tx,
                Msg::Internal(finish(repo_id, Err(missing_repo_error(repo_id)))),
            );
        }
        return;
    }
    spawn_with_repo(executor, repos, repo_id, msg_tx, move |repo, msg_tx| {
        let gate = super::super::mutation_gate::for_repo(repo.as_ref());
        let _mutation = gate.read().unwrap_or_else(|error| error.into_inner());
        let operation = GitOperationTask::start(repo_id, label, context, &msg_tx);
        let result = {
            let _scope = operation.attach();
            super::super::repository_requirement::check(
                repo.as_ref(),
                gitcomet_core::domain::RepositoryRequirement::WorkingTree,
            )
            .and_then(|()| super::super::repair_gate::git(&repo.spec().workdir))
            .and_then(|_worktree| run(Arc::clone(&repo)))
        };
        msg_tx.refresh_other_tracking(repo_id, repo.as_ref());
        let outcome = GitOperationTask::outcome(&result);
        let message = finish(repo_id, result);
        operation.finish(outcome, message);
    });
}

fn repo_action_finished(
    action: RepoActionKind,
) -> impl FnOnce(RepoId, Result<(), Error>) -> InternalMsg + Send + 'static {
    move |repo_id, result| InternalMsg::RepoActionFinished {
        repo_id,
        action,
        result,
    }
}

fn schedule_repo_action<F>(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    action: RepoActionKind,
    context: Option<String>,
    run: F,
) where
    F: FnOnce(Arc<dyn GitRepository>) -> Result<(), Error> + Send + 'static,
{
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        action,
        context,
        run,
        |_msg_tx, _repo_id, _result| {},
        repo_action_finished(action),
    );
}

fn send_refresh_branches_on_success(
    msg_tx: &StoreWorkerSender,
    repo_id: RepoId,
    result: &Result<(), Error>,
) {
    if result.is_ok() {
        send_or_log(msg_tx, Msg::RefreshBranches { repo_id });
    }
}

fn dedup_paths(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    paths
}

/// Where an action on a branch runs: here, or in the other worktree that has
/// the branch checked out (git refuses to check a branch out twice).
enum BranchActionHost {
    Here,
    OtherWorktree(PathBuf),
}

enum BranchActionOutcome {
    Completed,
    AlreadyCheckedOut,
    NeedsChoice(BranchExistsPromptState),
}

/// What to do when the branch lives in another worktree.
enum WorktreeRedirect {
    /// Run nothing; just report the worktree so it gets opened.
    OpenOnly { approved_workdir: Option<PathBuf> },
    /// Run the action through a handle opened at that worktree, then open it.
    RunThere { approved_workdir: Option<PathBuf> },
}

impl WorktreeRedirect {
    fn approved_workdir(&self) -> Option<&Path> {
        match self {
            Self::OpenOnly { approved_workdir } | Self::RunThere { approved_workdir } => {
                approved_workdir.as_deref()
            }
        }
    }
}

fn changed_graph_worktree() -> Error {
    Error::new(ErrorKind::Backend(
        "The branch's worktree changed. Double-click the remote branch again.".into(),
    ))
}

fn branch_action_host(
    repo: &dyn GitRepository,
    branch: &str,
    redirect: &WorktreeRedirect,
) -> Result<BranchActionHost, Error> {
    let linked = repo.branch_checked_out_in_other_worktree(branch)?;
    if let Some(approved) = redirect.approved_workdir()
        && linked.as_deref().unwrap_or(&repo.spec().workdir) != approved
    {
        return Err(changed_graph_worktree());
    }
    Ok(match linked {
        Some(path) => BranchActionHost::OtherWorktree(path),
        None => BranchActionHost::Here,
    })
}

/// Opens `path` and checks it is a different worktree that still has `branch`
/// checked out, so the action never lands somewhere unexpected.
fn open_worktree_holding_branch(
    backend: &dyn GitBackend,
    origin: &dyn GitRepository,
    path: &Path,
    branch: &str,
) -> Result<Arc<dyn GitRepository>, Error> {
    let handle = backend.open(path)?;
    if handle.spec().workdir == origin.spec().workdir {
        return Err(Error::new(ErrorKind::Backend(format!(
            "worktree at '{}' is this repository's own working directory",
            path.display()
        ))));
    }
    let current = handle.current_branch(&gitcomet_core::services::CancellationToken::new())?;
    if current != branch {
        return Err(Error::new(ErrorKind::Backend(format!(
            "the worktree at '{}' no longer has branch '{branch}' checked out",
            path.display()
        ))));
    }
    Ok(handle)
}

fn is_branch_not_fully_merged(result: &Result<(), Error>) -> bool {
    matches!(
        result,
        Err(error) if matches!(
            error.kind(),
            ErrorKind::Git(failure) if failure.id() == GitFailureId::BranchNotFullyMerged
        )
    )
}

fn is_branch_already_exists(result: &Result<(), Error>) -> bool {
    matches!(
        result,
        Err(error) if matches!(
            error.kind(),
            ErrorKind::Git(failure) if failure.id() == GitFailureId::BranchAlreadyExists
        )
    )
}

/// Finish an action that hit an existing branch: refresh the possibly stale
/// branch list and let shared state open the collision prompt.
fn finish_branch_collision(
    operation: GitOperationTask,
    msg_tx: &StoreWorkerSender,
    action: RepoActionKind,
    prompt: BranchExistsPromptState,
    result: &Result<(), Error>,
) {
    send_or_log(
        msg_tx,
        Msg::RefreshBranches {
            repo_id: prompt.repo_id,
        },
    );
    let outcome = GitOperationTask::outcome(result);
    operation.finish(outcome, InternalMsg::BranchAlreadyExists { action, prompt });
}

/// Runs `run` on `branch` where git allows it, redirecting to the worktree
/// that has the branch checked out.
#[allow(clippy::too_many_arguments)]
fn schedule_branch_action(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    backend: Arc<dyn GitBackend>,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    action: RepoActionKind,
    context: Option<String>,
    branch: String,
    redirect: WorktreeRedirect,
    run: impl FnOnce(&dyn GitRepository) -> Result<BranchActionOutcome, Error> + Send + 'static,
) {
    spawn_repo_action(
        executor,
        repos,
        repo_id,
        msg_tx,
        action,
        move |repo, msg_tx| {
            let operation =
                GitOperationTask::start(repo_id, action.hook_activity_label(), context, &msg_tx);
            let mut ran = false;
            let (host, result) = {
                let _scope = operation.attach();
                let run = |handle: &dyn GitRepository| {
                    ran = true;
                    run(handle)
                };
                match branch_action_host(&*repo, &branch, &redirect) {
                    Err(err) => (BranchActionHost::Here, Err(err)),
                    Ok(BranchActionHost::Here) => (BranchActionHost::Here, run(&*repo)),
                    Ok(BranchActionHost::OtherWorktree(path)) => {
                        let result = match redirect {
                            WorktreeRedirect::OpenOnly { .. } => {
                                Ok(BranchActionOutcome::AlreadyCheckedOut)
                            }
                            WorktreeRedirect::RunThere {
                                ref approved_workdir,
                            } => super::super::repair_gate::git(&path).and_then(|_target| {
                                let handle = open_worktree_holding_branch(
                                    &*backend, &*repo, &path, &branch,
                                )?;
                                if approved_workdir
                                    .as_ref()
                                    .is_some_and(|approved| &handle.spec().workdir != approved)
                                {
                                    return Err(changed_graph_worktree());
                                }
                                run(&*handle)
                            }),
                        };
                        (BranchActionHost::OtherWorktree(path), result)
                    }
                }
            };
            let worktree_path = match host {
                BranchActionHost::Here => None,
                BranchActionHost::OtherWorktree(path) => Some(path),
            };
            let result = match result {
                Ok(BranchActionOutcome::NeedsChoice(prompt)) => {
                    finish_branch_collision(operation, &msg_tx, action, prompt, &Ok(()));
                    return;
                }
                Ok(BranchActionOutcome::AlreadyCheckedOut) => {
                    operation.finish(
                        crate::model::GitOperationOuterOutcome::Succeeded,
                        InternalMsg::CheckoutUnchanged {
                            repo_id,
                            action,
                            result: Ok(worktree_path),
                        },
                    );
                    return;
                }
                Ok(BranchActionOutcome::Completed) => Ok(()),
                Err(error) => Err(error),
            };
            if ran {
                send_refresh_branches_on_success(&msg_tx, repo_id, &result);
            }
            let outcome = GitOperationTask::outcome(&result);
            let message = match (worktree_path, result) {
                (path, Err(error)) if !ran => {
                    InternalMsg::repo_action_not_started(repo_id, action, path, error)
                }
                (None, result) => InternalMsg::RepoActionFinished {
                    repo_id,
                    action,
                    result,
                },
                (Some(worktree_path), result) => InternalMsg::RepoActionFinishedInWorktree {
                    repo_id,
                    action,
                    worktree_path,
                    result,
                },
            };
            operation.finish(outcome, message);
        },
    );
}

pub(super) fn schedule_checkout_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    backend: Arc<dyn GitBackend>,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    name: String,
    approved_workdir: Option<PathBuf>,
) {
    let context = single_line_context(&name);
    let branch = name.clone();
    schedule_branch_action(
        executor,
        repos,
        backend,
        msg_tx,
        repo_id,
        RepoActionKind::CheckoutBranch,
        context,
        branch,
        WorktreeRedirect::OpenOnly { approved_workdir },
        move |repo| {
            repo.checkout_branch(&name)
                .map(|()| BranchActionOutcome::Completed)
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_checkout_remote_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    backend: Arc<dyn GitBackend>,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    remote: String,
    branch: String,
    local_branch: String,
    mode: CheckoutRemoteBranchMode,
) {
    let context = single_line_context(format!("{remote}/{branch} → {local_branch}"));
    if mode == CheckoutRemoteBranchMode::Create {
        schedule_repo_action_with_hook(
            executor,
            repos,
            msg_tx,
            repo_id,
            RepoActionKind::CheckoutRemoteBranch,
            context,
            move |repo| repo.checkout_remote_branch(&remote, &branch, &local_branch, mode),
            send_refresh_branches_on_success,
            repo_action_finished(RepoActionKind::CheckoutRemoteBranch),
        );
        return;
    }
    let host_branch = match mode {
        CheckoutRemoteBranchMode::ActivateGraph { .. }
        | CheckoutRemoteBranchMode::CreateInWorktree { .. } => branch.clone(),
        _ => local_branch.clone(),
    };
    schedule_branch_action(
        executor,
        repos,
        backend,
        msg_tx,
        repo_id,
        RepoActionKind::CheckoutRemoteBranch,
        context,
        host_branch,
        WorktreeRedirect::RunThere {
            approved_workdir: match &mode {
                CheckoutRemoteBranchMode::ActivateGraph { approved_workdir } => {
                    Some(approved_workdir.clone())
                }
                CheckoutRemoteBranchMode::CreateInWorktree { workdir, .. } => Some(workdir.clone()),
                CheckoutRemoteBranchMode::OverwriteIfUnchanged(context) => {
                    Some(context.workdir.clone())
                }
                _ => None,
            },
        },
        move |repo| {
            if matches!(mode, CheckoutRemoteBranchMode::ActivateGraph { .. }) {
                return match repo.checkout_graph_remote_branch(&remote, &branch)? {
                    GraphRemoteCheckoutOutcome::CheckedOut => Ok(BranchActionOutcome::Completed),
                    GraphRemoteCheckoutOutcome::AlreadyCheckedOut => {
                        Ok(BranchActionOutcome::AlreadyCheckedOut)
                    }
                    GraphRemoteCheckoutOutcome::NeedsChoice(context) => {
                        Ok(BranchActionOutcome::NeedsChoice(BranchExistsPromptState {
                            repo_id,
                            name: context.local_branch.clone(),
                            target: format!("{remote}/{branch}"),
                            operation: BranchExistsPromptOperation::GraphRemoteBranch(context),
                        }))
                    }
                    GraphRemoteCheckoutOutcome::NeedsTrackingName { remote_tip } => {
                        Ok(BranchActionOutcome::NeedsChoice(BranchExistsPromptState {
                            repo_id,
                            target: format!("{remote}/{branch}"),
                            name: branch,
                            operation: BranchExistsPromptOperation::GraphRemoteNameConflict {
                                remote,
                                workdir: repo.spec().workdir.clone(),
                                remote_tip,
                            },
                        }))
                    }
                };
            }
            repo.checkout_remote_branch(&remote, &branch, &local_branch, mode)?;
            Ok(BranchActionOutcome::Completed)
        },
    );
}

pub(super) fn schedule_checkout_commit(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    commit_id: gitcomet_core::domain::CommitId,
) {
    let context = Some(short_commit_id(commit_id.as_ref()));
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::CheckoutCommit,
        context,
        move |repo| repo.checkout_commit(&commit_id),
        |_msg_tx, _repo_id, _result| {},
        repo_action_finished(RepoActionKind::CheckoutCommit),
    );
}

pub(super) fn schedule_bisect(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    step: crate::msg::BisectStep,
) {
    let context = match &step {
        crate::msg::BisectStep::Mark { verdict, commit_id } => Some(format!(
            "{} {}",
            verdict.git_term(),
            short_commit_id(commit_id.as_ref())
        )),
        crate::msg::BisectStep::MarkCheckedOut { verdict } => {
            Some(format!("{} HEAD", verdict.git_term()))
        }
        crate::msg::BisectStep::Reset => Some("reset".to_string()),
    };
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::Bisect,
        context,
        move |repo| {
            match step {
                crate::msg::BisectStep::Mark { verdict, commit_id } => {
                    repo.bisect_mark_with_output(verdict, Some(&commit_id))
                }
                crate::msg::BisectStep::MarkCheckedOut { verdict } => {
                    repo.bisect_mark_with_output(verdict, None)
                }
                crate::msg::BisectStep::Reset => repo.bisect_reset_with_output(),
            }
            .map(|_| ())
        },
        |_msg_tx, _repo_id, _result| {},
        repo_action_finished(RepoActionKind::Bisect),
    );
}

pub(super) fn schedule_create_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    name: String,
    target: String,
) {
    let context = single_line_context(format!("{name} at {target}"));
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::CreateBranch,
        context,
        move |repo| {
            let target = gitcomet_core::domain::CommitId(target.into());
            repo.create_branch(&name, &target)
        },
        send_refresh_branches_on_success,
        repo_action_finished(RepoActionKind::CreateBranch),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_create_branch_and_checkout(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    backend: Arc<dyn GitBackend>,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    name: String,
    target: String,
    force: bool,
) {
    let context = single_line_context(format!("{name} at {target}"));
    if force {
        let branch = name.clone();
        schedule_branch_action(
            executor,
            repos,
            backend,
            msg_tx,
            repo_id,
            RepoActionKind::CreateBranchAndCheckout,
            context,
            branch,
            WorktreeRedirect::RunThere {
                approved_workdir: None,
            },
            move |repo| {
                let target_id = gitcomet_core::domain::CommitId(target.into());
                repo.create_branch_force_and_checkout(&name, &target_id)
                    .map(|()| BranchActionOutcome::Completed)
            },
        );
        return;
    }

    spawn_repo_action(
        executor,
        repos,
        repo_id,
        msg_tx,
        RepoActionKind::CreateBranchAndCheckout,
        move |repo, msg_tx| {
            let operation = GitOperationTask::start(
                repo_id,
                RepoActionKind::CreateBranchAndCheckout.hook_activity_label(),
                context,
                &msg_tx,
            );
            let created = {
                let _scope = operation.attach();
                let target_id = gitcomet_core::domain::CommitId(target.clone().into());
                repo.create_branch(&name, &target_id)
            };
            if is_branch_already_exists(&created) {
                finish_branch_collision(
                    operation,
                    &msg_tx,
                    RepoActionKind::CreateBranchAndCheckout,
                    BranchExistsPromptState {
                        repo_id,
                        name,
                        target,
                        operation: BranchExistsPromptOperation::CreateBranch,
                    },
                    &created,
                );
                return;
            }

            let refresh = created.is_ok();
            let result = {
                let _scope = operation.attach();
                created.and_then(|()| repo.checkout_branch(&name))
            };
            if refresh {
                send_or_log(&msg_tx, Msg::RefreshBranches { repo_id });
            }
            let outcome = GitOperationTask::outcome(&result);
            operation.finish(
                outcome,
                InternalMsg::RepoActionFinished {
                    repo_id,
                    action: RepoActionKind::CreateBranchAndCheckout,
                    result,
                },
            );
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_rename_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    backend: Arc<dyn GitBackend>,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    old_name: String,
    new_name: String,
    force: bool,
) {
    let context = single_line_context(format!("{old_name} → {new_name}"));
    if force {
        let branch = new_name.clone();
        schedule_branch_action(
            executor,
            repos,
            backend,
            msg_tx,
            repo_id,
            RepoActionKind::RenameBranch,
            context,
            branch,
            WorktreeRedirect::RunThere {
                approved_workdir: None,
            },
            move |repo| {
                repo.rename_branch_force(&old_name, &new_name)
                    .map(|()| BranchActionOutcome::Completed)
            },
        );
        return;
    }

    spawn_repo_action(
        executor,
        repos,
        repo_id,
        msg_tx,
        RepoActionKind::RenameBranch,
        move |repo, msg_tx| {
            let operation = GitOperationTask::start(
                repo_id,
                RepoActionKind::RenameBranch.hook_activity_label(),
                context,
                &msg_tx,
            );
            let result = {
                let _scope = operation.attach();
                repo.rename_branch(&old_name, &new_name)
            };
            if is_branch_already_exists(&result) {
                finish_branch_collision(
                    operation,
                    &msg_tx,
                    RepoActionKind::RenameBranch,
                    BranchExistsPromptState {
                        repo_id,
                        name: new_name,
                        target: old_name.clone(),
                        operation: BranchExistsPromptOperation::RenameBranch { old_name },
                    },
                    &result,
                );
                return;
            }
            send_refresh_branches_on_success(&msg_tx, repo_id, &result);
            let outcome = GitOperationTask::outcome(&result);
            operation.finish(
                outcome,
                InternalMsg::RepoActionFinished {
                    repo_id,
                    action: RepoActionKind::RenameBranch,
                    result,
                },
            );
        },
    );
}

/// Tells the Undo journal the value `reference` holds right before the
/// pending operation of `kind` moves it: the state that planned the entry
/// may lag behind the repository. Sent before the operation's completion,
/// on the same channel, so it always arrives first.
pub(super) fn report_git_undo_ref(
    msg_tx: &StoreWorkerSender,
    repo_id: RepoId,
    kind: crate::model::PendingGitUndoKind,
    reference: String,
    value: Option<gitcomet_core::domain::CommitId>,
) {
    send_or_log(
        msg_tx,
        Msg::Internal(InternalMsg::GitUndoRefObserved {
            repo_id,
            kind,
            reference,
            value,
        }),
    );
}

/// The tip of local branch `name` as the repository has it now.
fn local_branch_tip(
    repo: &dyn GitRepository,
    name: &str,
) -> Option<gitcomet_core::domain::CommitId> {
    repo.list_branches(&gitcomet_core::services::CancellationToken::new())
        .ok()?
        .into_iter()
        .find(|branch| branch.name == name)
        .map(|branch| branch.target)
}

/// Deletes `name`, first reporting its tip to the Undo journal.
fn delete_branch_reporting_tip(
    repo: &dyn GitRepository,
    msg_tx: &StoreWorkerSender,
    repo_id: RepoId,
    name: &str,
    force: bool,
) -> Result<(), Error> {
    let kind = if force {
        crate::model::PendingGitUndoKind::ForceDeleteBranch
    } else {
        crate::model::PendingGitUndoKind::DeleteBranch
    };
    let tip = local_branch_tip(repo, name);
    report_git_undo_ref(msg_tx, repo_id, kind, format!("refs/heads/{name}"), tip);
    if force {
        repo.delete_branch_force(name)
    } else {
        repo.delete_branch(name)
    }
}

pub(super) fn schedule_delete_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    name: String,
) {
    let context = single_line_context(&name);
    let refused_name = name.clone();
    let observer = msg_tx.clone();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DeleteBranch,
        context,
        move |repo| delete_branch_reporting_tip(repo.as_ref(), &observer, repo_id, &name, false),
        send_refresh_branches_on_success,
        move |repo_id, result| {
            if is_branch_not_fully_merged(&result) {
                InternalMsg::BranchNotFullyMerged {
                    repo_id,
                    name: refused_name,
                }
            } else {
                InternalMsg::RepoActionFinished {
                    repo_id,
                    action: RepoActionKind::DeleteBranch,
                    result,
                }
            }
        },
    );
}

/// Delete a batch of local branches in one action.
///
/// Loops the existing single-branch backend calls rather than adding a batch
/// trait method: local deletes touch only refs, so there is no round trip to
/// save, and looping keeps every backend working unchanged.
///
/// A partial failure is the normal case, not an exception — some branches in a
/// group are merged and some are not — so every name is attempted and the
/// failures are summarised into one error rather than aborting on the first.
pub(super) fn schedule_delete_branches(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    names: Vec<String>,
    force: bool,
) {
    let context = single_line_context(format!(
        "{} branches: {}",
        names.len(),
        crate::name_summary::elide_names(&names, ", ")
    ));
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DeleteBranches,
        context,
        move |repo| {
            let total = names.len();
            let mut failed: Vec<String> = Vec::new();
            let mut first_error: Option<String> = None;
            for name in &names {
                let result = if force {
                    repo.delete_branch_force(name)
                } else {
                    repo.delete_branch(name)
                };
                if let Err(err) = result {
                    if matches!(err.kind(), gitcomet_core::error::ErrorKind::Cancelled) {
                        return Err(err);
                    }
                    failed.push(name.clone());
                    first_error.get_or_insert_with(|| err.to_string());
                }
            }

            if failed.is_empty() {
                return Ok(());
            }
            Err(Error::new(gitcomet_core::error::ErrorKind::Backend(
                delete_branches_failure_message(total, &failed, force, first_error.as_deref()),
            )))
        },
        // Refresh even on a partial failure: the branches that did get deleted
        // are gone, and leaving them in the sidebar would be a lie.
        |msg_tx, repo_id, _result| send_or_log(msg_tx, Msg::RefreshBranches { repo_id }),
        repo_action_finished(RepoActionKind::DeleteBranches),
    );
}

/// Summarises which branches survived a batch delete, and why.
///
/// Carries git's own first error: "not fully merged" is the common cause but
/// not the only one — a branch checked out in a linked worktree fails too, and
/// pointing that user at Force delete would send them round the same loop.
///
/// The name list is elided through [`crate::name_summary`], so this toast stops
/// at the same count and in the same words as the confirm dialog that produced
/// the delete.
fn delete_branches_failure_message(
    total: usize,
    failed: &[String],
    force: bool,
    first_error: Option<&str>,
) -> String {
    let deleted = total - failed.len();
    let noun = crate::name_summary::branch_noun(total);
    let names = crate::name_summary::elide_names(failed, ", ");
    let mut message = format!("Deleted {deleted} of {total} {noun}. Failed: {names}");
    if let Some(error) = first_error.map(str::trim).filter(|error| !error.is_empty()) {
        message.push_str(&format!(". {error}"));
    }
    if !force {
        message.push_str(". Branches that are not fully merged need Force delete.");
    }
    message
}

pub(super) fn schedule_force_delete_branch(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    name: String,
) {
    let context = single_line_context(&name);
    let observer = msg_tx.clone();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::ForceDeleteBranch,
        context,
        move |repo| delete_branch_reporting_tip(repo.as_ref(), &observer, repo_id, &name, true),
        send_refresh_branches_on_success,
        repo_action_finished(RepoActionKind::ForceDeleteBranch),
    );
}

pub(super) fn schedule_stage_path(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    path: PathBuf,
) {
    let context = path_context(&path);
    let completed_paths = vec![path.clone()].into();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::StagePath,
        context,
        move |repo| {
            let path_ref: &Path = &path;
            repo.stage(&[path_ref])
        },
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::StagePath,
            paths: completed_paths,
            result,
        },
    );
}

pub(super) fn schedule_stage_paths(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    paths: RepoPathList,
) {
    let context = paths_context(paths.as_slice(), "files");
    let completed_paths = paths.clone();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::StagePaths,
        context,
        move |repo| {
            let unique = dedup_paths(paths.as_slice().to_vec());
            let refs = unique.iter().map(|p| p.as_path()).collect::<Vec<_>>();
            repo.stage(&refs)
        },
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::StagePaths,
            paths: completed_paths,
            result,
        },
    );
}

pub(super) fn schedule_unstage_path(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    path: PathBuf,
) {
    let context = path_context(&path);
    let completed_paths = vec![path.clone()].into();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::UnstagePath,
        context,
        move |repo| {
            let path_ref: &Path = &path;
            repo.unstage(&[path_ref])
        },
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::UnstagePath,
            paths: completed_paths,
            result,
        },
    );
}

pub(super) fn schedule_unstage_paths(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    paths: RepoPathList,
) {
    let context = paths_context(paths.as_slice(), "files");
    let completed_paths = paths.clone();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::UnstagePaths,
        context,
        move |repo| {
            let unique = dedup_paths(paths.as_slice().to_vec());
            let refs = unique.iter().map(|p| p.as_path()).collect::<Vec<_>>();
            repo.unstage(&refs)
        },
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::UnstagePaths,
            paths: completed_paths,
            result,
        },
    );
}

pub(super) fn schedule_discard_worktree_changes_path(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    path: PathBuf,
) {
    let context = path_context(&path);
    let completed_paths = vec![path.clone()].into();
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DiscardWorktreeChangesPath,
        context,
        move |repo| {
            let path_ref: &Path = &path;
            repo.discard_worktree_changes(&[path_ref])
        },
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::DiscardWorktreeChangesPath,
            paths: completed_paths,
            result,
        },
    );
}

pub(super) fn schedule_discard_worktree_changes_paths(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    paths: Vec<PathBuf>,
    unstaged_only: bool,
) {
    let completed_paths = paths.clone().into();
    schedule_discard_paths(
        executor,
        repos,
        msg_tx,
        repo_id,
        completed_paths,
        move |repo| {
            let unique = dedup_paths(paths);
            let refs = unique.iter().map(|p| p.as_path()).collect::<Vec<_>>();
            if unstaged_only {
                repo.discard_unstaged_changes(&refs)
            } else {
                repo.discard_worktree_changes(&refs)
            }
        },
    );
}

pub(super) fn schedule_discard_reviewed(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    targets: Arc<[DiscardTarget]>,
) {
    let paths = targets
        .iter()
        .map(|target| target.entry.path.clone())
        .collect();
    schedule_discard_paths(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoPathList::new(paths),
        move |repo| repo.discard_reviewed_changes(&targets),
    );
}

fn schedule_discard_paths(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    completed_paths: RepoPathList,
    run: impl FnOnce(Arc<dyn GitRepository>) -> Result<(), Error> + Send + 'static,
) {
    let context = paths_context(completed_paths.as_slice(), "files");
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DiscardWorktreeChangesPaths,
        context,
        run,
        |_msg_tx, _repo_id, _result| {},
        move |repo_id, result| InternalMsg::RepoPathsActionFinished {
            repo_id,
            action: RepoActionKind::DiscardWorktreeChangesPaths,
            paths: completed_paths,
            result,
        },
    );
}

fn commit_context(message: &str, hooks: GitHooks) -> Option<String> {
    let subject = message_subject(message).unwrap_or_else(|| "No commit message".to_string());
    Some(if hooks.skipped() {
        format!("{subject} · {SKIPPING_HOOKS_CONTEXT}")
    } else {
        subject
    })
}

pub(super) fn schedule_commit(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    request: crate::model::CommitRequest,
    auth: Option<StagedGitAuth>,
) {
    let context = commit_context(&request.message, request.hooks);
    let (message, amend, hooks) = (request.message.clone(), request.amend, request.hooks);
    let stage_paths = request.stage_paths.clone();
    let fixup_target = request.fixup_target.clone();
    let identity = request.identity.clone();
    schedule_repo_action_with_result(
        executor,
        repos,
        msg_tx,
        repo_id,
        if amend { "Amend commit" } else { "Commit" },
        context,
        move |repo| {
            if let Some(expected) = &fixup_target {
                fixup_commit_preflight(repo.as_ref(), expected)?;
            }
            // An amend rewrites HEAD: under a bisect (say, one started from a
            // terminal while an auth prompt waited) that is the commit under
            // test.
            if amend {
                amend_preflight(repo.as_ref())?;
            }
            run_with_git_auth(auth, || {
                // Staged in the same run, so the commit never starts before
                // the stage is done. Other actions on the repository can
                // still run alongside, as they can with any commit.
                if !stage_paths.is_empty() {
                    let paths: Vec<&std::path::Path> =
                        stage_paths.iter().map(|path| path.as_path()).collect();
                    repo.stage(&paths)?;
                }
                if amend {
                    repo.commit_amend_with_hooks(&message, identity.as_ref(), hooks)
                } else {
                    repo.commit_with_hooks(&message, identity.as_ref(), hooks)
                }
            })
        },
        move |repo_id, result| InternalMsg::CommitFinished {
            repo_id,
            request,
            result,
        },
    );
}

/// Refuses an amend under a bisect: HEAD is then the commit under test.
fn amend_preflight(repo: &dyn GitRepository) -> Result<(), Error> {
    let cancellation = gitcomet_core::services::CancellationToken::new();
    if repo.bisect_state(&cancellation)?.is_some() {
        return Err(Error::new(gitcomet_core::error::ErrorKind::Backend(
            "Amend is unavailable during a bisect; end the bisect first".to_string(),
        )));
    }
    Ok(())
}

/// Refuses a fixup commit when the repository is no longer where the menu
/// saw it: a plain commit would conclude a pending merge or sequencer step
/// under a `fixup!` message, move a bisect off its commit under test, or
/// land on a branch or tip other than the one the target was judged on.
fn fixup_commit_preflight(
    repo: &dyn GitRepository,
    expected: &crate::model::FixupTarget,
) -> Result<(), Error> {
    let refuse = |why: &str| {
        Err(Error::new(gitcomet_core::error::ErrorKind::Backend(
            format!("Create fixup commit: {why}"),
        )))
    };
    let cancellation = gitcomet_core::services::CancellationToken::new();
    let busy = repo.sequencer_state(&cancellation)?
        != gitcomet_core::services::SequencerState::None
        || repo.merge_in_progress(&cancellation)?
        || repo.bisect_state(&cancellation)?.is_some();
    if busy {
        return refuse("a Git operation is in progress; finish it first");
    }
    if repo.current_branch(&cancellation)? != expected.branch
        || repo.head_commit_id()?.as_ref() != Some(&expected.head)
    {
        return refuse("HEAD moved since the menu was opened; open it again");
    }
    Ok(())
}

pub(super) fn schedule_stash(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    message: String,
    include_untracked: bool,
    selected_paths: Option<Arc<[PathBuf]>>,
) {
    let selected = selected_paths.is_some();
    let subject = message_subject(&message).unwrap_or_else(|| "Working tree changes".to_string());
    let context = single_line_context(if let Some(paths) = &selected_paths {
        format!("{subject} · {} selected files", paths.len())
    } else if include_untracked {
        format!("{subject} · including untracked files")
    } else {
        subject
    });
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::Stash,
        context,
        move |repo| match selected_paths {
            Some(paths) => repo.stash_create_selected(&message, &paths),
            None => repo.stash_create(&message, include_untracked),
        },
        move |msg_tx, repo_id, result| {
            if result.is_ok() || selected {
                send_or_log(msg_tx, Msg::LoadStashes { repo_id });
            }
        },
        repo_action_finished(RepoActionKind::Stash),
    );
}

pub(super) fn schedule_apply_stash(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    index: usize,
) {
    schedule_repo_action(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::ApplyStash,
        Some(format!("stash@{{{index}}}")),
        move |repo| repo.stash_apply(index),
    );
}

pub(super) fn schedule_pop_stash(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    index: usize,
) {
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::PopStash,
        Some(format!("stash@{{{index}}}")),
        move |repo| repo.stash_pop(index),
        |msg_tx, repo_id, _result| {
            send_or_log(msg_tx, Msg::LoadStashes { repo_id });
        },
        repo_action_finished(RepoActionKind::PopStash),
    );
}

/// Undo or redo: one ref transaction that fails as a whole when any ref no
/// longer holds the value it is expected to.
/// Confirms against the repository itself what the undo was planned from:
/// the state can lag behind a checkout or another worktree.
fn confirm_git_undo_checks(
    repo: &dyn GitRepository,
    checks: &[crate::model::GitUndoCheck],
) -> Result<(), Error> {
    if checks.is_empty() {
        return Ok(());
    }
    let refused = |reason: String| Err(Error::new(ErrorKind::Backend(reason)));
    let head = repo.current_branch(&gitcomet_core::services::CancellationToken::new())?;
    for check in checks {
        let branch = check.branch.as_str();
        if check.must_be_head && head != branch {
            return refused(format!(
                "{branch} is no longer checked out; check it out first"
            ));
        }
        if check.deletes && head == branch {
            return refused(format!("{branch} is checked out"));
        }
        if repo.branch_checked_out_in_other_worktree(branch)?.is_some() {
            return refused(format!("{branch} is checked out in another worktree"));
        }
    }
    Ok(())
}

pub(super) fn schedule_git_undo(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    direction: crate::model::GitUndoDirection,
    updates: Vec<gitcomet_core::services::RefUpdate>,
    checks: Vec<crate::model::GitUndoCheck>,
) {
    let action = crate::model::GitUndoDirection::action_kind(direction);
    let context = single_line_context(
        updates
            .iter()
            .map(|update| update.reference.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    );
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        action,
        context,
        move |repo| {
            confirm_git_undo_checks(repo.as_ref(), &checks)?;
            repo.update_refs_with_output(&updates).map(|_| ())
        },
        send_refresh_branches_on_success,
        repo_action_finished(action),
    );
}

pub(super) fn schedule_drop_stash(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    index: usize,
) {
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DropStash,
        Some(format!("stash@{{{index}}}")),
        move |repo| repo.stash_drop(index),
        |msg_tx, repo_id, _result| {
            send_or_log(msg_tx, Msg::LoadStashes { repo_id });
        },
        repo_action_finished(RepoActionKind::DropStash),
    );
}

#[cfg(test)]
mod delete_branches_tests {
    use super::delete_branches_failure_message;

    #[test]
    fn failure_message_reports_how_many_survived_and_names_them() {
        let failed = vec!["feat/a".to_string(), "feat/b".to_string()];
        let message = delete_branches_failure_message(5, &failed, false, None);

        assert!(message.starts_with("Deleted 3 of 5 branches. Failed: feat/a, feat/b"));
        // The unforced attempt has to point at the remedy, since a group of
        // finished feature branches fails exactly this way.
        assert!(message.contains("need Force delete"));
    }

    /// Force already failed, so repeating the Force hint would send the user
    /// round the same loop.
    #[test]
    fn failure_message_omits_the_force_hint_when_force_was_already_used() {
        let failed = vec!["feat/a".to_string()];
        let message = delete_branches_failure_message(2, &failed, true, None);

        assert!(!message.contains("Force delete"));
    }

    /// "Not fully merged" is the common cause but not the only one — a branch
    /// checked out in a linked worktree fails too, and the hint alone would
    /// point at the wrong remedy.
    #[test]
    fn failure_message_carries_gits_own_first_error() {
        let failed = vec!["feat/a".to_string()];
        let message = delete_branches_failure_message(
            1,
            &failed,
            true,
            Some("branch is checked out at /tmp/wt"),
        );

        assert!(message.contains("branch is checked out at /tmp/wt"));
    }

    /// Elided through `name_summary`, so the toast stops where the confirm
    /// dialog's own list stopped rather than at a second, private cap.
    #[test]
    fn failure_message_truncates_a_long_failure_list() {
        let failed: Vec<String> = (0..12).map(|ix| format!("feat/{ix}")).collect();
        let message = delete_branches_failure_message(12, &failed, true, None);

        assert!(message.contains("feat/7"), "the first eight are named");
        assert!(!message.contains("feat/8"), "the rest are summarised");
        assert!(message.contains("…and 4 more"), "got {message}");
    }

    /// Every other count message in this flow pluralises; a one-branch group
    /// that fails must not report "Deleted 0 of 1 branches".
    #[test]
    fn failure_message_is_singular_for_a_single_branch() {
        let failed = vec!["feat/a".to_string()];
        let message = delete_branches_failure_message(1, &failed, true, None);

        assert!(
            message.starts_with("Deleted 0 of 1 branch. Failed: feat/a"),
            "got {message}"
        );
    }

    /// A blank error string must not leave a dangling ". ." in the message.
    #[test]
    fn failure_message_ignores_a_blank_error() {
        let failed = vec!["feat/a".to_string()];
        let message = delete_branches_failure_message(1, &failed, true, Some("   "));

        assert!(!message.contains(". ."));
        assert!(message.ends_with("feat/a"));
    }
}

#[cfg(test)]
mod fixup_preflight_tests {
    use super::fixup_commit_preflight;
    use crate::model::FixupTarget;
    use gitcomet_core::domain::CommitId;
    use gitcomet_core::services::GitBackend;
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn repo_with_a_side_branch() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q", "-b", "main"]);
        std::fs::write(path.join("a.txt"), "a\n").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-qm", "base"]);
        git(path, &["switch", "-qc", "side"]);
        std::fs::write(path.join("b.txt"), "b\n").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-qm", "side"]);
        git(path, &["switch", "-q", "main"]);
        dir
    }

    /// What the menu saw: `main` at its current tip.
    fn on_main(dir: &Path) -> FixupTarget {
        let head = CommitId(git(dir, &["rev-parse", "HEAD"]).into());
        FixupTarget {
            target: head.clone(),
            branch: "main".to_string(),
            head,
        }
    }

    fn preflight(dir: &Path, expected: &FixupTarget) -> bool {
        let repo = gitcomet_git_gix::GixBackend.open(dir).unwrap();
        fixup_commit_preflight(repo.as_ref(), expected).is_ok()
    }

    #[test]
    fn a_clean_repository_takes_a_fixup() {
        let dir = repo_with_a_side_branch();
        let expected = on_main(dir.path());
        assert!(preflight(dir.path(), &expected));
    }

    /// A merge that waits for its commit would be concluded by the fixup.
    #[test]
    fn a_pending_merge_refuses_a_fixup() {
        let dir = repo_with_a_side_branch();
        let expected = on_main(dir.path());
        git(dir.path(), &["merge", "--no-ff", "--no-commit", "side"]);
        assert!(!preflight(dir.path(), &expected));
    }

    /// Without MERGE_MSG the merge still waits on MERGE_HEAD.
    #[test]
    fn a_pending_merge_without_its_message_refuses_a_fixup() {
        let dir = repo_with_a_side_branch();
        let expected = on_main(dir.path());
        git(dir.path(), &["merge", "--no-ff", "--no-commit", "side"]);
        std::fs::remove_file(dir.path().join(".git/MERGE_MSG")).unwrap();
        assert!(!preflight(dir.path(), &expected));
    }

    #[test]
    fn a_bisect_session_refuses_a_fixup() {
        let dir = repo_with_a_side_branch();
        let expected = on_main(dir.path());
        git(dir.path(), &["bisect", "start"]);
        assert!(!preflight(dir.path(), &expected));
    }

    /// Switched away (say, while an auth prompt waited): the fixup would land
    /// on a branch its target is not in.
    #[test]
    fn a_bisect_session_refuses_an_amend() {
        let dir = repo_with_a_side_branch();
        let repo = gitcomet_git_gix::GixBackend.open(dir.path()).unwrap();
        assert!(super::amend_preflight(repo.as_ref()).is_ok());
        git(dir.path(), &["bisect", "start"]);
        assert!(super::amend_preflight(repo.as_ref()).is_err());
    }

    #[test]
    fn a_moved_head_refuses_a_fixup() {
        let dir = repo_with_a_side_branch();
        let expected = on_main(dir.path());
        git(dir.path(), &["switch", "-q", "side"]);
        assert!(!preflight(dir.path(), &expected));
    }
}
