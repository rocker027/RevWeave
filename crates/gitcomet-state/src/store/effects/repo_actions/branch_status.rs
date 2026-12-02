//! Branch status: measuring local branches against a base, and deleting the
//! ones the measurement showed as contained.

use super::*;
use gitcomet_core::branch_status::BranchDeletionOutcome;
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

/// Attempts every branch: one that changed since it was measured is skipped
/// with its reason, never allowed to stop the others. The branch list is
/// refreshed even after skips, because the deleted ones are gone.
pub(in crate::store::effects) fn schedule_delete_branches_contained_in(
    executor: &TaskExecutor,
    repos: &RepositoryRuntimes,
    msg_tx: StoreWorkerSender,
    repo_id: RepoId,
    base_ref: String,
    branches: Vec<(String, CommitId)>,
) {
    let labels: Vec<String> = branches
        .iter()
        .map(|(name, tip)| format!("{name}@{}", short_commit_id(tip.as_ref())))
        .collect();
    let context = single_line_context(format!(
        "{} contained in {base_ref}: {}",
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
            delete_each_contained(
                |name, tip, base| repo.delete_branch_contained_in(name, tip, base),
                &base_ref,
                &branches,
            )
        },
        |msg_tx, repo_id, _result| send_or_log(msg_tx, Msg::RefreshBranches { repo_id }),
        repo_action_finished(RepoActionKind::DeleteBranches),
    );
}

fn delete_each_contained(
    mut delete: impl FnMut(&str, &CommitId, &str) -> Result<BranchDeletionOutcome, Error>,
    base_ref: &str,
    branches: &[(String, CommitId)],
) -> Result<(), Error> {
    let mut skipped: Vec<(String, String)> = Vec::new();
    let mut warnings = Vec::new();
    for (name, tip) in branches {
        match delete(name, tip, base_ref) {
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

    fn batch() -> Vec<(String, CommitId)> {
        ["a", "b", "c"]
            .into_iter()
            .map(|name| (name.to_owned(), CommitId(name.repeat(40).into())))
            .collect()
    }

    /// Records each call; refuses `refuse` and cancels at `cancel_on`.
    fn run(
        calls: &mut Vec<(String, String, String)>,
        refuse: &str,
        cancel_on: Option<&str>,
    ) -> Result<(), Error> {
        delete_each_contained(
            |name, tip, base| {
                calls.push((name.to_owned(), tip.as_ref().to_owned(), base.to_owned()));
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
        let error = delete_each_contained(
            |_, _, _| {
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
}
