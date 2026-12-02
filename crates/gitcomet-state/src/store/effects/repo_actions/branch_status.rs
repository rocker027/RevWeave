//! Branch status: measuring local branches against a base, and deleting the
//! branches the user confirmed from that measurement.

use super::*;
use gitcomet_core::branch_status::{BranchDeletionOutcome, MeasuredBranchDeletion};
use gitcomet_core::domain::CommitId;
use gitcomet_core::services::CancellationToken;

/// Runs the measurement off the store thread. A cancelled request sends
/// nothing: the reducer already moved on to a newer generation.
#[allow(clippy::too_many_arguments)] // Mirrors the effect's fields one to one.
pub(in crate::store::effects) fn schedule_load_branch_status(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    base_tip: CommitId,
    branches: Vec<(String, CommitId)>,
    generation: u64,
    cancellation: CancellationToken,
) {
    spawn_with_repo(executor, repos, repo_id, msg_tx, move |repo, tx| {
        if cancellation.is_cancelled() {
            return;
        }
        let result = repo.branch_base_statuses(&base_tip, &branches, &cancellation);
        if !cancellation.is_cancelled() {
            send_or_log(
                &tx,
                Msg::Internal(InternalMsg::BranchStatusLoaded {
                    repo_id,
                    generation,
                    result,
                }),
            );
        }
    });
}

/// Lists one branch's own commits off the store thread. A cancelled request
/// sends nothing: the reducer already moved on to a newer generation.
pub(in crate::store::effects) fn schedule_load_branch_commits(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    (base_tip, tip): (CommitId, CommitId),
    generation: u64,
    cancellation: CancellationToken,
) {
    spawn_with_repo(executor, repos, repo_id, msg_tx, move |repo, tx| {
        if cancellation.is_cancelled() {
            return;
        }
        let result = repo.branch_unique_commits(
            &base_tip,
            &tip,
            gitcomet_core::branch_status::BRANCH_UNIQUE_COMMITS_LIMIT,
            &cancellation,
        );
        if !cancellation.is_cancelled() {
            send_or_log(
                &tx,
                Msg::Internal(InternalMsg::BranchCommitsLoaded {
                    repo_id,
                    generation,
                    result,
                }),
            );
        }
    });
}

/// Attempts every branch: one that changed since it was measured is skipped
/// with its reason, never allowed to stop the others. The branch list is
/// refreshed even after skips, because the deleted ones are gone.
pub(in crate::store::effects) fn schedule_delete_branches_contained_in(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    base_ref: String,
    branches: Vec<MeasuredBranchDeletion>,
) {
    let labels: Vec<String> = branches
        .iter()
        .map(|branch| format!("{}@{}", branch.name, short_commit_id(branch.tip.as_ref())))
        .collect();
    let context = single_line_context(format!(
        "{} measured against {base_ref}: {}",
        crate::name_summary::branch_noun(branches.len()),
        crate::name_summary::elide_names(&labels, ", ")
    ));
    schedule_repo_action_with_hook(
        executor,
        repos,
        msg_tx,
        repo_id,
        RepoActionKind::DeleteBranches,
        context,
        move |repo| {
            let mut calls = repository_calls(repo.as_ref());
            delete_each_measured(
                |branch, base| delete_measured(&mut calls, branch, base),
                &base_ref,
                &branches,
            )
        },
        |msg_tx, repo_id, _result| {
            send_or_log(msg_tx, Msg::RefreshBranches { repo_id });
            send_or_log(msg_tx, Msg::LoadWorktrees { repo_id });
        },
        repo_action_finished(RepoActionKind::DeleteBranches),
    );
}

type DeleteWithWorktree<'a> = dyn FnMut(&str, &CommitId, Option<&str>, &std::path::Path) -> Result<BranchDeletionOutcome, Error>
    + 'a;
type DeleteAtTip<'a> = dyn FnMut(&str, &CommitId) -> Result<BranchDeletionOutcome, Error> + 'a;
type DeleteContained<'a> =
    dyn FnMut(&str, &CommitId, &str) -> Result<BranchDeletionOutcome, Error> + 'a;

/// The repository calls one measured deletion may make, so the routing can
/// be tested without a repository.
struct DeletionCalls<'a> {
    delete_with_worktree: Box<DeleteWithWorktree<'a>>,
    delete_at_tip: Box<DeleteAtTip<'a>>,
    delete_contained: Box<DeleteContained<'a>>,
}

fn repository_calls(repo: &dyn gitcomet_core::services::GitRepository) -> DeletionCalls<'_> {
    DeletionCalls {
        delete_with_worktree: Box::new(move |name, tip, base, path| {
            repo.delete_branch_with_worktree(name, tip, base, path)
        }),
        delete_at_tip: Box::new(move |name, tip| repo.delete_branch_at_tip(name, tip)),
        delete_contained: Box::new(move |name, tip, base| {
            repo.delete_branch_contained_in(name, tip, base)
        }),
    }
}

/// Deletes the branch with the guard its state allows. A branch held by a
/// worktree goes through one backend call that checks the branch, removes the
/// worktree only if it is clean and still at the measured tip, then deletes.
fn delete_measured(
    calls: &mut DeletionCalls<'_>,
    branch: &MeasuredBranchDeletion,
    base_ref: &str,
) -> Result<BranchDeletionOutcome, Error> {
    let base = (!branch.allow_unmerged).then_some(base_ref);
    match (&branch.worktree, base) {
        (Some(path), base) => (calls.delete_with_worktree)(&branch.name, &branch.tip, base, path),
        (None, None) => (calls.delete_at_tip)(&branch.name, &branch.tip),
        (None, Some(base)) => (calls.delete_contained)(&branch.name, &branch.tip, base),
    }
}

fn delete_each_measured(
    mut delete: impl FnMut(&MeasuredBranchDeletion, &str) -> Result<BranchDeletionOutcome, Error>,
    base_ref: &str,
    branches: &[MeasuredBranchDeletion],
) -> Result<(), Error> {
    let mut skipped: Vec<(String, String)> = Vec::new();
    let mut warnings = Vec::new();
    for branch in branches {
        let name = &branch.name;
        match delete(branch, base_ref) {
            Ok(BranchDeletionOutcome::Deleted) => {}
            Ok(BranchDeletionOutcome::ConfigurationCleanupFailed(reason)) => {
                warnings.push(format!("{name}: {reason}"));
            }
            Err(error) if matches!(error.kind(), ErrorKind::Cancelled) => return Err(error),
            Err(error) => skipped.push((name.clone(), error.to_string())),
        }
    }
    match contained_deletion_failure(branches.len(), &skipped, &warnings) {
        Some(message) => Err(Error::new(ErrorKind::Backend(message))),
        None => Ok(()),
    }
}

/// One line per skipped branch with its own reason: the reasons differ
/// (moved, in use, no longer contained), and each needs a different fix.
fn contained_deletion_failure(
    total: usize,
    skipped: &[(String, String)],
    warnings: &[String],
) -> Option<String> {
    if skipped.is_empty() && warnings.is_empty() {
        return None;
    }
    let deleted = total - skipped.len();
    let noun = crate::name_summary::branch_noun(total);
    let reasons: Vec<String> = skipped
        .iter()
        .map(|(name, reason)| format!("{name}: {}", reason.trim()))
        .collect();
    let mut message = format!("Deleted {deleted} of {total} {noun}.");
    if !skipped.is_empty() {
        message.push_str(&format!(" Skipped {}", reasons.join("; ")));
    }
    if !warnings.is_empty() {
        message.push_str(&format!(
            " Configuration cleanup failed for {}",
            warnings.join("; ")
        ));
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_skips_means_success() {
        assert_eq!(contained_deletion_failure(3, &[], &[]), None);
    }

    #[test]
    fn each_skipped_branch_keeps_its_own_reason() {
        let skipped = vec![
            (
                "a".to_owned(),
                "'a' changed since its status was measured.".to_owned(),
            ),
            ("b".to_owned(), "'b' is used by worktree '/w'.\n".to_owned()),
        ];

        let message = contained_deletion_failure(3, &skipped, &[]).unwrap();

        assert_eq!(
            message,
            "Deleted 1 of 3 branches. Skipped a: 'a' changed since its status was measured.; \
             b: 'b' is used by worktree '/w'."
        );
    }

    fn batch() -> Vec<MeasuredBranchDeletion> {
        ["a", "b", "c"]
            .into_iter()
            .map(|name| MeasuredBranchDeletion {
                name: name.to_owned(),
                tip: CommitId(name.repeat(40).into()),
                allow_unmerged: false,
                worktree: None,
            })
            .collect()
    }

    /// Records each call; refuses `refuse` and cancels at `cancel_on`.
    fn run(
        calls: &mut Vec<(String, String, String)>,
        refuse: &str,
        cancel_on: Option<&str>,
    ) -> Result<(), Error> {
        delete_each_measured(
            |branch, base| {
                let name = branch.name.as_str();
                calls.push((
                    name.to_owned(),
                    branch.tip.as_ref().to_owned(),
                    base.to_owned(),
                ));
                if cancel_on == Some(name) {
                    return Err(Error::new(ErrorKind::Cancelled));
                }
                if name == refuse {
                    return Err(Error::new(ErrorKind::Backend(format!("'{name}' moved."))));
                }
                Ok(BranchDeletionOutcome::Deleted)
            },
            "refs/remotes/origin/main",
            &batch(),
        )
    }

    #[test]
    fn a_partial_batch_attempts_every_branch_with_its_measured_tip() {
        let mut calls = Vec::new();

        let error = run(&mut calls, "b", None).unwrap_err();

        assert_eq!(calls.len(), 3);
        assert!(
            calls
                .iter()
                .all(|(name, tip, base)| *tip == name.repeat(40)
                    && base == "refs/remotes/origin/main")
        );
        assert!(error.to_string().contains("Deleted 2 of 3"));
        assert!(error.to_string().contains("b: 'b' moved."));
    }

    #[test]
    fn cleanup_failure_counts_as_deleted() {
        let error = delete_each_measured(
            |_, _| {
                Ok(BranchDeletionOutcome::ConfigurationCleanupFailed(
                    "write failed".into(),
                ))
            },
            "refs/heads/main",
            &batch()[..1],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("Deleted 1 of 1 branch."));
        assert!(error.contains("a: write failed"));
        assert!(!error.contains("Skipped"));
    }

    #[test]
    fn cancellation_stops_the_batch() {
        let mut calls = Vec::new();

        let error = run(&mut calls, "", Some("a")).unwrap_err();

        assert!(matches!(error.kind(), ErrorKind::Cancelled));
        assert_eq!(calls.len(), 1);
    }

    /// Records every repository call one measured deletion makes.
    fn route(branch: &MeasuredBranchDeletion, refuse_worktree: bool) -> (Vec<String>, bool) {
        let log = std::cell::RefCell::new(Vec::new());
        let mut calls = DeletionCalls {
            delete_with_worktree: Box::new(|name, _, base, path| {
                log.borrow_mut()
                    .push(format!("with-worktree {name} {base:?} {}", path.display()));
                if refuse_worktree {
                    return Err(Error::new(ErrorKind::Backend("has changes".into())));
                }
                Ok(BranchDeletionOutcome::Deleted)
            }),
            delete_at_tip: Box::new(|name, _| {
                log.borrow_mut().push(format!("at-tip {name}"));
                Ok(BranchDeletionOutcome::Deleted)
            }),
            delete_contained: Box::new(|name, _, base| {
                log.borrow_mut().push(format!("contained {name} {base}"));
                Ok(BranchDeletionOutcome::Deleted)
            }),
        };
        let ok = delete_measured(&mut calls, branch, "refs/heads/main").is_ok();
        let calls_made = log.borrow().clone();
        (calls_made, ok)
    }

    fn measured(allow_unmerged: bool, worktree: Option<&str>) -> MeasuredBranchDeletion {
        MeasuredBranchDeletion {
            allow_unmerged,
            worktree: worktree.map(std::path::PathBuf::from),
            ..batch().remove(0)
        }
    }

    #[test]
    fn contained_branches_keep_the_containment_guard() {
        assert_eq!(
            route(&measured(false, None), false).0,
            ["contained a refs/heads/main"]
        );
    }

    #[test]
    fn unmerged_branches_use_only_the_tip_guard() {
        assert_eq!(route(&measured(true, None), false).0, ["at-tip a"]);
    }

    #[test]
    fn a_held_branch_is_deleted_with_its_worktree_under_its_own_guard() {
        assert_eq!(
            route(&measured(true, Some("/w/a")), false).0,
            ["with-worktree a None /w/a"]
        );
        assert_eq!(
            route(&measured(false, Some("/w/a")), false).0,
            ["with-worktree a Some(\"refs/heads/main\") /w/a"]
        );
    }

    #[test]
    fn a_refused_worktree_deletion_is_reported_as_skipped() {
        let (log, ok) = route(&measured(false, Some("/w/a")), true);
        assert_eq!(log, ["with-worktree a Some(\"refs/heads/main\") /w/a"]);
        assert!(!ok);
    }
}
