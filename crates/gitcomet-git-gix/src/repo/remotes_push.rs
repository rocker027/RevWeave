use super::GixRepo;
use super::remotes::{
    UpstreamBranch, branch_upstream_needs_setup, tracking_refs_for_remote_branch,
    tracking_refs_of_remote, write_branch_upstream_config, write_new_branch_upstream_config,
};
use crate::util::{
    bytes_to_text_preserving_utf8, command_output, git_command_failed_error, run_git_raw_output,
    run_git_with_output, validate_hex_commit_id, validate_ref_like_arg,
};
use gitcomet_core::domain::{CommitId, Upstream};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::services::{
    CancellationToken, CommandOutput, ForcePushLease, GitHooks, RejectedPush, Result,
    SafePushAfterCommitContext, SafePushAfterCommitDecision, SafePushAfterCommitTarget,
    UPSTREAM_CONFIG_WRITE_FAILED,
};
use gix::bstr::ByteSlice as _;
use rustc_hash::FxHashSet;
use std::process::Command;
use std::str;

/// Whether `--no-verify` skips an LFS upload: Git would run a `pre-push`
/// hook, and the pushed commits add pointers LFS's hook uploads. Config and
/// attributes can lie about the latter, so the commits decide.
fn skips_lfs_upload(repo: &gix::Repository, target: &SafePushAfterCommitTarget) -> Result<bool> {
    if !runs_pre_push_hook(repo) {
        return Ok(false);
    }
    let head = super::object_id_from_commit_id(&target.local_head, repo.object_hash()).ok_or_else(
        || {
            Error::new(ErrorKind::Backend(format!(
                "invalid pushed commit id {}",
                target.local_head
            )))
        },
    )?;
    let pushed = commits_the_remote_has(repo, &target.remote, &target.branch)?;
    super::large_files::introduces_lfs_pointers(repo, head, pushed)
}

/// Commits `remote` already has, as far as a push of `branch` needs: the
/// branch's tracking ref and the remote's default branch, a merge's usual
/// source; for a new branch, every tracking ref its fetch refspecs write (a
/// name prefix would also take a remote named `<remote>/x`). Hiding fewer
/// only scans more, so a ref that does not resolve, such as a pruned
/// `origin/HEAD`, is left out. Hiding thousands of refs costs ~0.4 s.
fn commits_the_remote_has(
    repo: &gix::Repository,
    remote: &str,
    branch: &str,
) -> Result<Vec<gix::ObjectId>> {
    let refs = crate::refs::view(repo)?;
    let resolve = |name: &[u8]| {
        let mut reference = refs.find(name).ok().flatten()?;
        Some(reference.peel_to_id().ok()?.detach())
    };
    let upstream = Upstream {
        remote: remote.to_string(),
        branch: branch.to_string(),
    };
    let mut commits: Vec<_> = tracking_refs_for_remote_branch(repo, &upstream)?
        .iter()
        .filter_map(|name| resolve(name.as_bytes()))
        .collect();
    if commits.is_empty() {
        let owned: FxHashSet<_> =
            tracking_refs_of_remote(repo, &refs, remote, &CancellationToken::new())?
                .into_iter()
                .collect();
        commits.extend(
            refs.remote_branches()?
                .peeled()
                .flatten()
                .filter(|reference| owned.contains(reference.name()))
                .map(|reference| reference.id().detach()),
        );
    } else {
        commits.extend(resolve(format!("refs/remotes/{remote}/HEAD").as_bytes()));
    }
    commits.retain(|id| repo.has_object(*id));
    Ok(commits)
}

/// Whether Git runs a `pre-push` hook here, all that `--no-verify` skips on a
/// push: one configured for the event, or an executable `pre-push` in the
/// hooks directory. Disabled configured hooks count too; that only scans more.
fn runs_pre_push_hook(repo: &gix::Repository) -> bool {
    let config = repo.config_snapshot();
    let configured = config
        .plumbing()
        .sections_by_name("hook")
        .into_iter()
        .flatten()
        .any(|section| {
            section
                .values("event")
                .iter()
                .any(|event| event == "pre-push")
        });
    // A relative `core.hooksPath` is relative to where hooks run.
    let hooks = match config.trusted_path("core.hooksPath") {
        Ok(Some(path)) => repo.workdir().unwrap_or(repo.git_dir()).join(path),
        Ok(None) => repo.common_dir().join("hooks"),
        Err(_) => return true,
    };
    configured || is_hook_program(&hooks.join("pre-push"))
}

/// Git's `find_hook`: an executable file, which Windows reads as any file,
/// with or without `.exe`.
#[cfg(unix)]
fn is_hook_program(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_hook_program(path: &std::path::Path) -> bool {
    path.exists() || path.with_extension("exe").exists()
}

fn safe_push_ref_display(remote: &str, branch: &str) -> String {
    format!("{remote}/{branch}")
}

fn push_branch_ref(branch: &str, kind: &str) -> Result<String> {
    validate_ref_like_arg(branch, kind)?;
    let name = format!("refs/heads/{branch}");
    gix::validate::reference::branch_name(gix::bstr::BStr::new(&name))
        .map_err(|error| Error::new(ErrorKind::Backend(format!("invalid {kind}: {error}"))))?;
    Ok(name)
}

fn find_push_source<'repo>(
    repo: &'repo gix::Repository,
    source: &str,
) -> Result<crate::refs::Reference<'repo>> {
    crate::refs::find(repo, source)?
        .filter(|reference| reference.name().as_bstr() == source)
        .ok_or_else(|| {
            Error::new(ErrorKind::Backend(format!(
                "Local branch {source} does not exist."
            )))
        })
}

fn push_destination_fingerprint(url: &str) -> Option<String> {
    let mut hash = gix::hash::hasher(gix::hash::Kind::Sha256);
    hash.update(url.as_bytes());
    Some(hash.try_finalize().ok()?.to_string())
}

fn direct_push_tip(repo: &gix::Repository, name: &str) -> Option<CommitId> {
    let mut reference = crate::refs::find(repo, name).ok()??;
    if matches!(reference.target(), gix::refs::TargetRef::Symbolic(_)) {
        return None;
    }
    let commit = reference.peel_to_commit().ok()?;
    Some(CommitId(commit.id.to_string().into()))
}

/// Git push also updates local refs matched by the remote's fetch mappings.
/// Inspect every positive mapping for this published branch, even if its local
/// destination is absent or a negative fetch spec would exclude a fetch.
fn rejected_push_tracking_is_safe(repo: &gix::Repository, upstream: &Upstream) -> bool {
    let Ok(remote) = repo.find_remote(upstream.remote.as_str()) else {
        return false;
    };
    let source = format!("refs/heads/{}", upstream.branch);
    let null = repo.object_hash().null();
    let matches = gix::refspec::MatchGroup::from_fetch_specs(
        remote
            .refspecs(gix::remote::Direction::Fetch)
            .iter()
            .map(|spec| spec.to_ref())
            .filter(|spec| !spec.to_bstring().starts_with(b"^")),
    )
    .match_lhs(
        Some(gix::refspec::match_group::Item {
            full_ref_name: source.as_bytes().as_bstr(),
            target: &null,
            object: None,
        })
        .into_iter(),
    );
    matches.mappings.into_iter().all(|mapping| {
        let Some(destination) = mapping.rhs else {
            return true;
        };
        if !destination.starts_with(b"refs/remotes/") {
            return false;
        }
        let Ok(destination) = destination.to_str() else {
            return false;
        };
        match crate::refs::find(repo, destination) {
            Ok(Some(reference)) => !matches!(reference.target(), gix::refs::TargetRef::Symbolic(_)),
            Ok(None) => true,
            Err(_) => false,
        }
    })
}

/// Trace2 rules out a failed pre-push hook before matching the Git client's
/// exact single-branch porcelain refusal. Hook text alone cannot enable a retry.
fn rejected_push_matches(error: &Error, source: &str, destination: &str) -> bool {
    if gitcomet_core::git_operation::current().is_some_and(|context| context.pre_push_rejected()) {
        return false;
    }
    let ErrorKind::Git(failure) = error.kind() else {
        return false;
    };
    if failure.exit_code() != Some(1) {
        return false;
    }
    let expected_refs = format!("{source}:{destination}");
    let output = String::from_utf8_lossy(failure.stdout());
    let mut statuses = output.lines().filter_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let flag = fields.next()?;
        let refs = fields.next()?;
        let summary = fields.next()?;
        Some((flag, refs, summary))
    });
    matches!(statuses.next(), Some(("!", refs, "[rejected] (non-fast-forward)" | "[rejected] (fetch first)"))
        if refs == expected_refs)
        && statuses.next().is_none()
}

fn pin_reviewed_push_url(cmd: &mut Command, remote: &str, url: &str) {
    // An empty pushurl clears Git's accumulated list, including repository
    // config. The value lives in the child environment to keep credentials
    // out of process arguments and Trace2 command details.
    cmd.arg("-c")
        .arg(format!("remote.{remote}.pushurl="))
        .arg("-c")
        .arg(format!("remote.{remote}.mirror=false"))
        .arg(format!(
            "--config-env=remote.{remote}.pushurl=GITCOMET_REVIEWED_PUSH_URL"
        ))
        .env("GITCOMET_REVIEWED_PUSH_URL", url);
}

fn report_upstream_config_write_failure(output: &mut CommandOutput, error: Error) {
    if !output.stderr.is_empty() && !output.stderr.ends_with('\n') {
        output.stderr.push('\n');
    }
    output
        .stderr
        .push_str(&format!("{UPSTREAM_CONFIG_WRITE_FAILED}: {error}\n"));
}

impl GixRepo {
    fn single_remote_url(&self, remote: &str, push: bool) -> Result<Option<String>> {
        let mut cmd = self.git_workdir_cmd();
        cmd.args(["remote", "get-url", "--all"]);
        if push {
            cmd.arg("--push");
        }
        cmd.arg(remote);
        let output = run_git_raw_output(cmd, "git remote get-url for reviewed push")?;
        if !output.status.success() {
            return Err(git_command_failed_error(
                "git remote get-url for reviewed push",
                output,
            ));
        }
        let urls = str::from_utf8(&output.stdout).ok().map(str::lines);
        let Some(mut urls) = urls else {
            return Ok(None);
        };
        let first = urls.next().filter(|url| !url.is_empty());
        Ok(first.filter(|_| urls.next().is_none()).map(str::to_owned))
    }

    fn rejected_push_context(&self, local: &str, upstream: &Upstream) -> Option<RejectedPush> {
        if self
            .configured_branch_upstream(local)
            .ok()
            .flatten()
            .as_ref()
            != Some(upstream)
        {
            return None;
        }
        let push_url = self.single_remote_url(&upstream.remote, true).ok()??;
        // A tracking ref from another fetch endpoint cannot authorize replacing
        // the destination, even when the branch names happen to match.
        if self.single_remote_url(&upstream.remote, false).ok()?? != push_url {
            return None;
        }
        let repo = self.reopen_repo().ok()?;
        if !rejected_push_tracking_is_safe(&repo, upstream) {
            return None;
        }
        let local_head = direct_push_tip(&repo, &format!("refs/heads/{local}"))?;
        let tracking = self
            .live_tracking_ref(upstream, "review rejected push")
            .ok()?;
        let expected = direct_push_tip(&repo, &tracking)?;
        Some(RejectedPush {
            lease: ForcePushLease {
                remote: upstream.remote.clone(),
                branch: upstream.branch.clone(),
                expected,
                local_branch: local.to_owned(),
                local_head,
            },
            destination_fingerprint: push_destination_fingerprint(&push_url)?,
        })
    }

    pub(super) fn retry_rejected_push_with_output_impl(
        &self,
        reviewed: &RejectedPush,
    ) -> Result<CommandOutput> {
        let lease = &reviewed.lease;
        validate_ref_like_arg(&lease.remote, "remote name")?;
        let source = push_branch_ref(&lease.local_branch, "local branch name")?;
        let destination = push_branch_ref(&lease.branch, "remote branch name")?;
        validate_hex_commit_id(&lease.local_head)?;
        validate_hex_commit_id(&lease.expected)?;
        let stale = || {
            Error::new(ErrorKind::Backend(
            "The branch or push destination changed since the rejected push was reviewed. Push again to review the current branch.".into()
        ))
        };
        let upstream = Upstream {
            remote: lease.remote.clone(),
            branch: lease.branch.clone(),
        };
        if self
            .configured_branch_upstream(&lease.local_branch)?
            .as_ref()
            != Some(&upstream)
        {
            return Err(stale());
        }
        let repo = self.reopen_repo()?;
        if !rejected_push_tracking_is_safe(&repo, &upstream)
            || direct_push_tip(&repo, &source).as_ref() != Some(&lease.local_head)
        {
            return Err(stale());
        }
        let Some(url) = self.single_remote_url(&lease.remote, true)? else {
            return Err(stale());
        };
        if self.single_remote_url(&lease.remote, false)?.as_ref() != Some(&url)
            || push_destination_fingerprint(&url).as_ref()
                != Some(&reviewed.destination_fingerprint)
        {
            return Err(stale());
        }
        // Check the pinned URL's resolution as well: chained insteadOf rules
        // must not silently turn a reviewed destination into another endpoint.
        let mut verify = self.git_workdir_cmd();
        pin_reviewed_push_url(&mut verify, &lease.remote, &url);
        verify.args(["remote", "get-url", "--push", "--all", &lease.remote]);
        let resolved = run_git_raw_output(verify, "git remote verify reviewed push destination")?;
        if !resolved.status.success()
            || str::from_utf8(&resolved.stdout).ok().map(str::trim_end) != Some(url.as_str())
        {
            return Err(stale());
        }
        // Preserve the named remote for hooks and native tracking-ref updates,
        // while pinning its one destination and the immutable source revision.
        let mut cmd = self.git_workdir_cmd();
        pin_reviewed_push_url(&mut cmd, &lease.remote, &url);
        cmd.args(["push", "--porcelain", "--no-follow-tags", "--no-mirror"])
            .arg(format!(
                "--force-with-lease={destination}:{}",
                lease.expected
            ))
            .arg("--")
            .arg(&lease.remote)
            .arg(format!("{}:{destination}", lease.local_head));
        let output = run_git_with_output(cmd, "git push reviewed branch with exact lease")?;
        self.clear_pending_upstream_if_matches(&lease.local_branch, &upstream);
        Ok(output)
    }

    pub(super) fn push_branch_with_output_impl(
        &self,
        local_branch: &str,
        upstream: &Upstream,
        set_upstream: bool,
    ) -> Result<CommandOutput> {
        let fallback_context = gitcomet_core::git_operation::current().is_none().then(|| {
            gitcomet_core::git_operation::GitOperationContext::new("Push branch", |_, _| {})
        });
        let _scope = fallback_context
            .as_ref()
            .map(gitcomet_core::git_operation::attach);
        validate_ref_like_arg(&upstream.remote, "remote name")?;
        let source = push_branch_ref(local_branch, "local branch name")?;
        let destination = push_branch_ref(&upstream.branch, "remote branch name")?;
        let repo = self.reopen_repo()?;
        let remote = repo
            .find_remote(upstream.remote.as_str())
            .map_err(|error| {
                Error::new(ErrorKind::Backend(format!(
                    "Push remote {} is not available: {error}",
                    upstream.remote
                )))
            })?;
        if remote.url(gix::remote::Direction::Push).is_none() {
            return Err(Error::new(ErrorKind::Backend(format!(
                "Remote {} has no push URL.",
                upstream.remote
            ))));
        }
        find_push_source(&repo, &source)?;
        if set_upstream {
            branch_upstream_needs_setup(repo.config_snapshot().plumbing(), local_branch, upstream)?;
        }

        let reviewed = (!set_upstream)
            .then(|| self.rejected_push_context(local_branch, upstream))
            .flatten();
        // Using the local ref preserves the branch name seen by pre-push hooks.
        let refspec = format!("{source}:{destination}");
        let label = format!("git push --no-follow-tags -- {} {refspec}", upstream.remote);
        let mut cmd = self.git_workdir_cmd();
        cmd.args(["push", "--porcelain", "--no-follow-tags", "--"])
            .arg(&upstream.remote)
            .arg(refspec);
        let mut output = run_git_with_output(cmd, &label).map_err(|error| {
            if rejected_push_matches(&error, &source, &destination)
                && let Some(reviewed) = reviewed
            {
                return error.with_rejected_push(reviewed);
            }
            error
        })?;
        if set_upstream
            && let Err(error) = self.reopen_repo().and_then(|repo| {
                find_push_source(&repo, &source)?;
                if branch_upstream_needs_setup(
                    repo.config_snapshot().plumbing(),
                    local_branch,
                    upstream,
                )? {
                    write_new_branch_upstream_config(&repo, local_branch, upstream)?;
                }
                Ok(())
            })
        {
            report_upstream_config_write_failure(&mut output, error);
        } else {
            self.clear_pending_upstream_if_matches(local_branch, upstream);
        }
        Ok(output)
    }

    pub(super) fn push_set_upstream_with_output_impl(
        &self,
        remote: &str,
        branch: &str,
    ) -> Result<CommandOutput> {
        validate_ref_like_arg(remote, "remote name")?;
        validate_ref_like_arg(branch, "branch name")?;

        let command_label = format!("git push --set-upstream {remote} HEAD:refs/heads/{branch}");
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("push")
            .arg("--set-upstream")
            .arg("--")
            .arg(remote)
            .arg(format!("HEAD:refs/heads/{branch}"));
        let output = run_git_with_output(cmd, &command_label)?;
        if let Ok(Some(local_branch)) = self.current_branch_name() {
            self.clear_pending_upstream_if_matches(
                &local_branch,
                &Upstream {
                    remote: remote.to_string(),
                    branch: branch.to_string(),
                },
            );
        }
        Ok(output)
    }

    fn push_head_to_branch_with_output_impl(
        &self,
        remote: &str,
        branch: &str,
        force_with_lease: bool,
    ) -> Result<CommandOutput> {
        validate_ref_like_arg(remote, "remote name")?;
        validate_ref_like_arg(branch, "branch name")?;

        let command_label = if force_with_lease {
            format!("git push --force-with-lease {remote} HEAD:refs/heads/{branch}")
        } else {
            format!("git push {remote} HEAD:refs/heads/{branch}")
        };

        let mut cmd = self.git_workdir_cmd();
        cmd.arg("push");
        if force_with_lease {
            cmd.arg("--force-with-lease");
        }
        let reviewed = (!force_with_lease)
            .then(|| self.current_branch_name().ok().flatten())
            .flatten()
            .and_then(|local| {
                self.rejected_push_context(
                    &local,
                    &Upstream {
                        remote: remote.to_owned(),
                        branch: branch.to_owned(),
                    },
                )
            });
        if !force_with_lease {
            cmd.arg("--porcelain");
        }
        cmd.arg("--")
            .arg(remote)
            .arg(format!("HEAD:refs/heads/{branch}"));
        run_git_with_output(cmd, &command_label).map_err(|error| {
            if rejected_push_matches(&error, "HEAD", &format!("refs/heads/{branch}"))
                && let Some(reviewed) = reviewed
            {
                return error.with_rejected_push(reviewed);
            }
            error
        })
    }

    fn push_head_to_branch_with_oid_lease_with_output_impl(
        &self,
        lease: &ForcePushLease,
    ) -> Result<CommandOutput> {
        validate_ref_like_arg(&lease.remote, "remote name")?;
        validate_ref_like_arg(&lease.branch, "branch name")?;
        validate_hex_commit_id(&lease.expected)?;
        validate_ref_like_arg(&lease.local_branch, "local branch name")?;
        validate_hex_commit_id(&lease.local_head)?;

        let current_branch = self.current_branch_name()?.ok_or_else(|| {
            Error::new(ErrorKind::Backend(format!(
                "stale force-push lease: expected branch {}, but HEAD is detached",
                lease.local_branch
            )))
        })?;
        if current_branch != lease.local_branch {
            return Err(Error::new(ErrorKind::Backend(format!(
                "stale force-push lease: expected branch {}, but current branch is {}",
                lease.local_branch, current_branch
            ))));
        }

        let current_head = self.head_commit_id_impl()?.ok_or_else(|| {
            Error::new(ErrorKind::Backend(
                "stale force-push lease: current HEAD does not point to a commit".to_string(),
            ))
        })?;
        if current_head != lease.local_head {
            return Err(Error::new(ErrorKind::Backend(format!(
                "stale force-push lease: expected HEAD {}, but current HEAD is {}",
                lease.local_head, current_head
            ))));
        }

        // Built-in force push and multi-ref publication use the same exact
        // lease validation and command builder. The source is the captured
        // commit, so a branch moving after the checks cannot alter the push.
        self.push_refs_impl(
            &lease.remote,
            &[gitcomet_core::services::RemoteRefUpdate {
                branch: lease.branch.clone(),
                expected: lease.expected.clone(),
                new: lease.local_head.clone(),
            }],
            false,
        )
    }

    fn validate_push_after_commit_target(&self, target: &SafePushAfterCommitTarget) -> Result<()> {
        validate_ref_like_arg(&target.remote, "remote name")?;
        validate_ref_like_arg(&target.branch, "branch name")?;
        validate_ref_like_arg(&target.local_branch, "local branch name")?;
        validate_hex_commit_id(&target.local_head)?;

        let current_branch = self.current_branch_name()?.ok_or_else(|| {
            Error::new(ErrorKind::Backend(format!(
                "stale push-after-commit target: expected branch {}, but HEAD is detached",
                target.local_branch
            )))
        })?;
        if current_branch != target.local_branch {
            return Err(Error::new(ErrorKind::Backend(format!(
                "stale push-after-commit target: expected branch {}, but current branch is {}",
                target.local_branch, current_branch
            ))));
        }

        let current_head = self.head_commit_id_impl()?.ok_or_else(|| {
            Error::new(ErrorKind::Backend(
                "stale push-after-commit target: current HEAD does not point to a commit"
                    .to_string(),
            ))
        })?;
        if current_head != target.local_head {
            return Err(Error::new(ErrorKind::Backend(format!(
                "stale push-after-commit target: expected HEAD {}, but current HEAD is {}",
                target.local_head, current_head
            ))));
        }

        Ok(())
    }

    fn push_after_commit_target_with_output_impl(
        &self,
        target: &SafePushAfterCommitTarget,
        set_upstream: bool,
        hooks: GitHooks,
    ) -> Result<CommandOutput> {
        self.validate_push_after_commit_target(target)?;
        // Git LFS uploads objects from its `pre-push` hook, and `--no-verify`
        // skips that hook too. Upload them first, as the hook would have, so
        // the pushed commits never point at objects the server lacks.
        if !hooks.skipped() || !skips_lfs_upload(&self.reopen_repo()?, target)? {
            return self.push_after_commit_target_once(target, set_upstream, hooks);
        }
        // Both commands answer the same credentials prompt.
        crate::util::with_shared_git_auth(|| {
            let local_head = target.local_head.to_string();
            let mut cmd = self.git_workdir_cmd();
            cmd.args(["lfs", "push"])
                .arg(&target.remote)
                .arg(&local_head);
            let label = format!("git lfs push {} {local_head}", target.remote);
            let uploaded = run_git_with_output(cmd, &label)?;
            let pushed = self.push_after_commit_target_once(target, set_upstream, hooks)?;
            let label = format!("{label} && {}", pushed.command);
            Ok(super::lfs::combine(&label, vec![uploaded, pushed]))
        })
    }

    fn push_after_commit_target_once(
        &self,
        target: &SafePushAfterCommitTarget,
        set_upstream: bool,
        hooks: GitHooks,
    ) -> Result<CommandOutput> {
        let source = target.local_head.to_string();
        let refspec = format!("{source}:refs/heads/{}", target.branch);
        let flags = if hooks.skipped() { " --no-verify" } else { "" };
        let command_label = format!(
            "git push{flags} {} {}:refs/heads/{}",
            target.remote, source, target.branch
        );

        let mut cmd = self.git_workdir_cmd();
        cmd.arg("push");
        if hooks.skipped() {
            cmd.arg("--no-verify");
        }
        cmd.arg("--").arg(&target.remote).arg(refspec);
        let mut output = run_git_with_output(cmd, &command_label)?;
        let upstream = Upstream {
            remote: target.remote.clone(),
            branch: target.branch.clone(),
        };
        if !set_upstream {
            self.clear_pending_upstream_if_matches(&target.local_branch, &upstream);
        } else if let Err(error) = self.reopen_repo().and_then(|repo| {
            // What `--set-upstream` would write, which a commit source skips.
            write_branch_upstream_config(
                &repo,
                &target.local_branch,
                &upstream,
                UpstreamBranch::Published,
            )
        }) {
            // Like `git push --set-upstream`: the push stands and says what failed.
            report_upstream_config_write_failure(&mut output, error);
            output.stderr.push_str(&format!(
                "hint: run `git branch --set-upstream-to={}/{} {}`\n",
                upstream.remote, upstream.branch, target.local_branch
            ));
        }
        Ok(output)
    }

    pub(super) fn push_after_commit_with_output_impl(
        &self,
        target: &SafePushAfterCommitTarget,
    ) -> Result<CommandOutput> {
        self.push_after_commit_target_with_output_impl(target, false, GitHooks::Run)
    }

    pub(super) fn push_after_commit_set_upstream_with_output_impl(
        &self,
        target: &SafePushAfterCommitTarget,
    ) -> Result<CommandOutput> {
        self.push_after_commit_target_with_output_impl(target, true, GitHooks::Run)
    }

    pub(super) fn push_after_commit_with_hooks_impl(
        &self,
        target: &SafePushAfterCommitTarget,
        set_upstream: bool,
        hooks: GitHooks,
    ) -> Result<CommandOutput> {
        self.push_after_commit_target_with_output_impl(target, set_upstream, hooks)
    }

    fn fetch_remote_branch_tip_with_output(
        &self,
        remote: &str,
        branch: &str,
    ) -> Result<Option<(CommitId, CommandOutput)>> {
        validate_ref_like_arg(remote, "remote name")?;
        validate_ref_like_arg(branch, "branch name")?;

        let remote_ref = format!("refs/heads/{branch}");
        let label = format!("git fetch --no-prune --refmap= {remote} {remote_ref}");
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("fetch")
            .arg("--no-prune")
            .arg("--no-prune-tags")
            .arg("--no-tags")
            .arg("--refmap=")
            .arg("--")
            .arg(remote)
            .arg(&remote_ref);
        let output = run_git_raw_output(cmd, &label)?;
        if !output.status.success() {
            if self.remote_confirms_ref_missing(remote, &remote_ref) {
                return Ok(None);
            }
            return Err(git_command_failed_error(&label, output));
        }
        let fetch_output = command_output(&label, &output);

        let label = "git rev-parse --verify FETCH_HEAD^{commit}";
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("rev-parse")
            .arg("--verify")
            .arg("FETCH_HEAD^{commit}");
        let output = run_git_raw_output(cmd, label)?;
        if !output.status.success() {
            return Err(git_command_failed_error(label, output));
        }

        let tip = bytes_to_text_preserving_utf8(&output.stdout)
            .trim()
            .to_string();
        let tip = CommitId(tip.into());
        validate_hex_commit_id(&tip)?;
        Ok(Some((tip, fetch_output)))
    }

    /// Exit status 2 is the remote's own answer that it has no such ref; any
    /// other outcome leaves the failed fetch to speak for itself.
    fn remote_confirms_ref_missing(&self, remote: &str, remote_ref: &str) -> bool {
        let label = format!("git ls-remote --exit-code {remote} {remote_ref}");
        let mut cmd = self.git_workdir_cmd();
        cmd.arg("ls-remote")
            .arg("--exit-code")
            .arg("--")
            .arg(remote)
            .arg(remote_ref);
        run_git_raw_output(cmd, &label).is_ok_and(|output| output.status.code() == Some(2))
    }

    fn fetch_remote_branch_tip_for_safe_push(
        &self,
        remote: &str,
        branch: &str,
    ) -> Result<Option<CommitId>> {
        Ok(self
            .fetch_remote_branch_tip_with_output(remote, branch)?
            .map(|(tip, _)| tip))
    }

    fn safe_push_decision_for_target(
        &self,
        context: &SafePushAfterCommitContext,
        local_branch: &str,
        remote: String,
        branch: String,
        has_upstream: bool,
    ) -> Result<SafePushAfterCommitDecision> {
        let display_ref = safe_push_ref_display(&remote, &branch);
        let Some(post_head) = context.post_head.as_ref() else {
            return Ok(SafePushAfterCommitDecision::Blocked {
                summary: "No commit was created to push.".to_string(),
                lease: None,
            });
        };
        let target = SafePushAfterCommitTarget {
            remote,
            branch,
            local_branch: local_branch.to_string(),
            local_head: post_head.clone(),
        };

        let Some(remote_tip) =
            self.fetch_remote_branch_tip_for_safe_push(&target.remote, &target.branch)?
        else {
            return if has_upstream {
                Ok(SafePushAfterCommitDecision::Blocked {
                    summary: format!(
                        "The configured upstream branch {display_ref} was not found on the remote."
                    ),
                    lease: None,
                })
            } else {
                Ok(SafePushAfterCommitDecision::PushSetUpstream { target })
            };
        };

        if self.commit_is_ancestor(&remote_tip, post_head)? {
            return if has_upstream {
                Ok(SafePushAfterCommitDecision::Push { target })
            } else {
                Ok(SafePushAfterCommitDecision::PushSetUpstream { target })
            };
        }

        if context.amend && context.pre_head.as_ref() == Some(&remote_tip) {
            return Ok(SafePushAfterCommitDecision::Blocked {
                summary: format!(
                    "The amended commit appears to be published at {display_ref}. Use Force push with lease to update it without overwriting newer remote work."
                ),
                lease: Some(ForcePushLease {
                    remote: target.remote,
                    branch: target.branch,
                    expected: remote_tip,
                    local_branch: local_branch.to_string(),
                    local_head: post_head.clone(),
                }),
            });
        }

        Ok(SafePushAfterCommitDecision::Blocked {
            summary: format!(
                "Remote branch {display_ref} changed while committing. Pull or rebase manually, then push again."
            ),
            lease: None,
        })
    }

    fn validate_safe_push_after_commit_context(
        &self,
        local_branch: &str,
        post_head: &CommitId,
    ) -> Result<Option<SafePushAfterCommitDecision>> {
        validate_ref_like_arg(local_branch, "local branch name")?;
        validate_hex_commit_id(post_head)?;

        let Some(current_branch) = self.current_branch_name()? else {
            return Ok(Some(SafePushAfterCommitDecision::Blocked {
                summary: format!(
                    "Current branch changed from {local_branch} to detached HEAD after committing. Check out {local_branch} and push manually."
                ),
                lease: None,
            }));
        };
        if current_branch != local_branch {
            return Ok(Some(SafePushAfterCommitDecision::Blocked {
                summary: format!(
                    "Current branch changed from {local_branch} to {current_branch} after committing. Check out {local_branch} and push manually."
                ),
                lease: None,
            }));
        }

        let Some(current_head) = self.head_commit_id_impl()? else {
            return Ok(Some(SafePushAfterCommitDecision::Blocked {
                summary: format!(
                    "Current HEAD no longer points to the commit created on {local_branch}. Push manually."
                ),
                lease: None,
            }));
        };
        if &current_head != post_head {
            return Ok(Some(SafePushAfterCommitDecision::Blocked {
                summary: format!(
                    "Current HEAD changed after committing on {local_branch}. Expected {post_head}, but current HEAD is {current_head}. Push manually."
                ),
                lease: None,
            }));
        }

        Ok(None)
    }

    pub(super) fn safe_push_after_commit_impl(
        &self,
        context: &SafePushAfterCommitContext,
    ) -> Result<SafePushAfterCommitDecision> {
        let Some(post_head) = context.post_head.as_ref() else {
            return Ok(SafePushAfterCommitDecision::Blocked {
                summary: "No commit was created to push.".to_string(),
                lease: None,
            });
        };
        let Some(local_branch) = context.local_branch.as_deref() else {
            return Ok(SafePushAfterCommitDecision::Blocked {
                summary: "Push after commit needs a checked-out branch.".to_string(),
                lease: None,
            });
        };

        if let Some(decision) =
            self.validate_safe_push_after_commit_context(local_branch, post_head)?
        {
            return Ok(decision);
        }

        if let Some(upstream) = self.configured_branch_upstream(local_branch)? {
            let has_live_upstream = self.branch_upstream(local_branch)?.is_some();
            return self.safe_push_decision_for_target(
                context,
                local_branch,
                upstream.remote,
                upstream.branch,
                has_live_upstream,
            );
        }

        let Some(remote) = self.preferred_remote_name()? else {
            return Ok(SafePushAfterCommitDecision::Blocked {
                summary: "No git remote is configured for push after commit.".to_string(),
                lease: None,
            });
        };

        self.safe_push_decision_for_target(
            context,
            local_branch,
            remote,
            local_branch.to_string(),
            false,
        )
    }

    pub(super) fn push_with_output_impl(&self) -> Result<CommandOutput> {
        let fallback_context = gitcomet_core::git_operation::current()
            .is_none()
            .then(|| gitcomet_core::git_operation::GitOperationContext::new("Push", |_, _| {}));
        let _scope = fallback_context
            .as_ref()
            .map(gitcomet_core::git_operation::attach);
        if let Some(branch) = self.current_branch_name()? {
            if let Some(upstream) = self.configured_branch_upstream(&branch)? {
                let output = self.push_head_to_branch_with_output_impl(
                    &upstream.remote,
                    &upstream.branch,
                    false,
                )?;
                self.clear_pending_upstream_if_matches(&branch, &upstream);
                return Ok(output);
            }

            if let Some(remote) = self.preferred_remote_name()? {
                return self.push_set_upstream_with_output_impl(&remote, &branch);
            }
        }

        let mut cmd = self.git_workdir_cmd();
        cmd.arg("push");
        run_git_with_output(cmd, "git push")
    }

    pub(super) fn push_force_with_output_impl(&self) -> Result<CommandOutput> {
        if let Some(branch) = self.current_branch_name()?
            && let Some(upstream) = self.branch_upstream(&branch)?
        {
            let output = self.push_head_to_branch_with_output_impl(
                &upstream.remote,
                &upstream.branch,
                true,
            )?;
            self.clear_pending_upstream_if_matches(&branch, &upstream);
            return Ok(output);
        }

        let mut cmd = self.git_workdir_cmd();
        cmd.arg("push").arg("--force-with-lease");
        run_git_with_output(cmd, "git push --force-with-lease")
    }

    pub(super) fn push_force_with_lease_with_output_impl(
        &self,
        lease: &ForcePushLease,
    ) -> Result<CommandOutput> {
        self.push_head_to_branch_with_oid_lease_with_output_impl(lease)
    }
}
