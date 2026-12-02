use super::*;
use crate::view::panels::popover::branch_worktree_cleanup::{
    cleanup_preserves_head, linked_worktree,
};
use gitcomet_core::services::{BranchWorktreeCleanup, WorktreeBranchDeletion};

#[derive(Default, Debug, PartialEq, Eq)]
struct Targets {
    local: Option<String>,
    remote: Option<(String, String)>,
}

fn targets(repo: &RepoState, target: &BranchMenuTarget) -> Targets {
    let branches = repo.branches.ready();
    let remotes = repo.remote_branches.ready();
    match target {
        BranchMenuTarget::Local { name } => {
            let Some(local) = branches.and_then(|rows| rows.iter().find(|b| b.name == *name))
            else {
                return Targets::default();
            };
            let remote = if let Some(upstream) = &local.upstream {
                remotes.and_then(|rows| {
                    rows.iter()
                        .find(|b| b.remote == upstream.remote && b.name == upstream.branch)
                })
            } else {
                let mut matching = remotes
                    .into_iter()
                    .flat_map(|rows| rows.iter())
                    .filter(|b| b.name == *name);
                let first = matching.next();
                first.filter(|_| matching.next().is_none())
            };
            Targets {
                local: Some(name.clone()),
                remote: remote
                    .filter(|b| b.name != "HEAD")
                    .map(|b| (b.remote.clone(), b.name.clone())),
            }
        }
        BranchMenuTarget::Remote { remote, branch } => {
            let Some(exact) = remotes.and_then(|rows| {
                rows.iter()
                    .find(|b| b.remote == *remote && b.name == *branch && b.name != "HEAD")
            }) else {
                return Targets::default();
            };
            let mut tracking = branches
                .into_iter()
                .flat_map(|rows| rows.iter())
                .filter(|b| {
                    b.upstream
                        .as_ref()
                        .is_some_and(|u| u.remote == *remote && u.branch == *branch)
                });
            let first = tracking.next();
            let local = if let Some(first) = first {
                tracking.next().is_none().then(|| first.name.clone())
            } else {
                branches
                    .and_then(|rows| {
                        rows.iter()
                            .find(|b| b.name == *branch && b.upstream.is_none())
                    })
                    .map(|b| b.name.clone())
            };
            Targets {
                local,
                remote: Some((exact.remote.clone(), exact.name.clone())),
            }
        }
    }
}

fn local_blocked(this: &PopoverHost, repo: &RepoState, repo_id: RepoId, name: &str) -> bool {
    repo.head_branch.ready().is_none_or(|head| head == name)
        || repo.worktrees.ready().is_some_and(|rows| {
            rows.iter().any(|worktree| {
                worktree.branch.as_deref().is_some_and(|branch| {
                    branch == name || branch.strip_prefix("refs/heads/") == Some(name)
                })
            })
        })
        || this.state.worktree_finish_protects_branch(repo_id, name)
        || this.state.worktree_finish_blocks_workdir_mutation(repo_id)
}

pub(super) fn append_entries(
    this: &PopoverHost,
    repo: Option<&RepoState>,
    repo_id: RepoId,
    target: &BranchMenuTarget,
    language: Language,
    items: &mut Vec<ContextMenuItem>,
    tooltips: &mut FxHashMap<usize, SharedString>,
    source_labels: &mut FxHashMap<usize, SharedString>,
) {
    let targets = repo.map(|repo| targets(repo, target)).unwrap_or_default();
    let expected_local = repo.and_then(|repo| {
        let local = targets.local.as_deref()?;
        repo.branches
            .ready()?
            .iter()
            .find(|b| b.name == local)
            .map(|b| b.target.clone())
    });
    let expected_remote = repo.and_then(|repo| {
        let (remote, branch) = targets.remote.as_ref()?;
        repo.remote_branches
            .ready()?
            .iter()
            .find(|b| b.remote == *remote && b.name == *branch)
            .map(|b| b.target.clone())
    });
    let local_disabled = targets
        .local
        .as_deref()
        .is_none_or(|name| repo.is_none_or(|repo| local_blocked(this, repo, repo_id, name)));
    let remote_disabled = targets.remote.as_ref().is_none_or(|(remote, branch)| {
        this.state.worktree_finish_blocks_workdir_mutation(repo_id)
            || this
                .state
                .worktree_finish_protects_branch(repo_id, &format!("{remote}/{branch}"))
    });
    let linked = repo.and_then(|repo| {
        let local = targets.local.as_deref()?;
        let tip = expected_local.as_ref()?;
        Some((repo, linked_worktree(repo, local, tip)?, local, tip))
    });
    if let Some((repo, tree, local, expected_local)) = linked {
        let remote = targets.remote.as_ref().zip(expected_remote.as_ref()).map(
            |((remote, branch), expected_remote)| WorktreeBranchDeletion::LocalAndRemote {
                upstream: Upstream {
                    remote: remote.clone(),
                    branch: branch.clone(),
                },
                expected_remote: expected_remote.clone(),
            },
        );
        for branches in [
            Some(WorktreeBranchDeletion::Keep),
            Some(WorktreeBranchDeletion::Local),
            remote,
        ]
        .into_iter()
        .flatten()
        {
            if !cleanup_preserves_head(repo, local, &branches) {
                continue;
            }
            let (source, label) = match &branches {
                WorktreeBranchDeletion::Keep => (
                    "Remove this worktree",
                    language
                        .text("Remove this worktree…", "移除這個工作樹…")
                        .to_owned(),
                ),
                WorktreeBranchDeletion::Local => (
                    "Remove worktree and delete local branch",
                    match language {
                        Language::English => format!("Remove worktree and local branch {local}…"),
                        Language::TraditionalChinese => {
                            format!("移除工作樹並刪除本機分支「{local}」…")
                        }
                    },
                ),
                WorktreeBranchDeletion::LocalAndRemote { upstream, .. } => (
                    "Remove worktree and delete local and remote branches",
                    match language {
                        Language::English => format!(
                            "Remove worktree and both branches ({local}, {}/{})…",
                            upstream.remote, upstream.branch
                        ),
                        Language::TraditionalChinese => format!(
                            "移除工作樹與兩個分支（{local}、{}/{}）…",
                            upstream.remote, upstream.branch
                        ),
                    },
                ),
            };
            let mut tooltip = format!("{}\nrefs/heads/{local}", tree.path.display());
            if let WorktreeBranchDeletion::LocalAndRemote { upstream, .. } = &branches {
                tooltip.push_str(&format!(
                    "\n{}: refs/heads/{}",
                    upstream.remote, upstream.branch
                ));
            }
            let cleanup = BranchWorktreeCleanup {
                path: tree.path.clone(),
                local: local.to_owned(),
                expected_local: expected_local.clone(),
                branches,
            };
            let index = items.len();
            source_labels.insert(index, source.into());
            tooltips.insert(index, tooltip.into());
            items.push(ContextMenuItem::Entry {
                label: label.into(),
                icon: Some("icons/trash.svg".into()),
                shortcut: None,
                disabled: this
                    .state
                    .worktree_cleanup_blocked_by_finish(repo_id, &cleanup),
                action: Box::new(ContextMenuAction::OpenPopover {
                    kind: PopoverKind::BranchWorktreeCleanupConfirm { repo_id, cleanup },
                }),
            });
        }
    }
    let entries = [
        (
            "Delete local branch…",
            "刪除本機分支…",
            targets.local.clone(),
            None,
            local_disabled,
        ),
        (
            "Delete remote branch…",
            "刪除遠端分支…",
            None,
            targets.remote.clone(),
            remote_disabled,
        ),
        (
            "Delete local and remote branches…",
            "刪除本機與遠端分支…",
            targets.local.clone(),
            targets.remote.clone(),
            local_disabled || remote_disabled,
        ),
    ];
    for (english, chinese, local, remote, disabled) in entries {
        let index = items.len();
        if linked.is_some() && local.is_some() {
            // The local ref is checked out. Its deletion must include its worktree.
            continue;
        }
        source_labels.insert(index, english.into());
        let tooltip = if disabled {
            if local.is_none() && english != "Delete remote branch…" {
                language.text("Choose the exact local branch label; a unique local branch could not be identified.", "無法確認唯一的本機分支，請選取確切的本機分支標籤。")
            } else if remote.is_none() && english != "Delete local branch…" {
                language.text("Choose the exact remote branch label; its remote target is missing or ambiguous.", "遠端目標不存在或有多個候選，請選取確切的遠端分支標籤。")
            } else {
                language.text("A checked-out branch or a branch protected by an active finish cannot be deleted.", "使用中或受進行中收尾保護的分支無法刪除。")
            }.to_string()
        } else {
            match (&local, &remote) {
                (Some(local), Some((remote, branch))) => {
                    format!("refs/heads/{local}\n{remote}: refs/heads/{branch}")
                }
                (Some(local), None) => format!("refs/heads/{local}"),
                (None, Some((remote, branch))) => format!("{remote}: refs/heads/{branch}"),
                (None, None) => String::new(),
            }
        };
        tooltips.insert(index, tooltip.into());
        let label = if linked.is_some()
            && let Some((remote, branch)) = &remote
        {
            match language {
                Language::English => format!("Delete remote branch {remote}/{branch}…").into(),
                Language::TraditionalChinese => {
                    format!("刪除遠端分支「{remote}/{branch}」…").into()
                }
            }
        } else {
            language.text(english, chinese).into()
        };
        let kind = match (&local, &remote) {
            (None, Some((remote, branch))) => PopoverKind::remote(
                repo_id,
                RemotePopoverKind::DeleteBranchConfirm {
                    remote: remote.clone(),
                    branch: branch.clone(),
                },
            ),
            _ => PopoverKind::BranchDeleteConfirm {
                repo_id,
                local,
                remote,
                expected_local: expected_local.clone(),
                expected_remote: expected_remote.clone(),
            },
        };
        items.push(ContextMenuItem::Entry {
            label,
            icon: Some("icons/trash.svg".into()),
            shortcut: None,
            disabled,
            action: Box::new(ContextMenuAction::OpenPopover { kind }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitcomet_core::domain::{Branch, RemoteBranch, RepoSpec};
    use std::sync::Arc;

    fn repo(locals: &[(&str, Option<(&str, &str)>)], remotes: &[(&str, &str)]) -> RepoState {
        let mut repo = RepoState::new_opening(
            RepoId(1),
            RepoSpec {
                workdir: "/repo".into(),
            },
        );
        repo.branches = Loadable::Ready(Arc::new(
            locals
                .iter()
                .map(|(name, upstream)| Branch {
                    name: (*name).into(),
                    target: CommitId("a".repeat(40).into()),
                    upstream: upstream.map(|(remote, branch)| Upstream {
                        remote: remote.into(),
                        branch: branch.into(),
                    }),
                    divergence: None,
                })
                .collect(),
        ));
        repo.remote_branches = Loadable::Ready(Arc::new(
            remotes
                .iter()
                .map(|(remote, name)| RemoteBranch {
                    remote: (*remote).into(),
                    name: (*name).into(),
                    target: CommitId("b".repeat(40).into()),
                })
                .collect(),
        ));
        repo
    }

    #[test]
    fn branch_delete_pair_uses_configured_upstream_with_a_different_name() {
        let repo = repo(
            &[("local-topic", Some(("fork", "published-topic")))],
            &[("origin", "local-topic"), ("fork", "published-topic")],
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::local("local-topic")),
            Targets {
                local: Some("local-topic".into()),
                remote: Some(("fork".into(), "published-topic".into())),
            }
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("fork", "published-topic")),
            Targets {
                local: Some("local-topic".into()),
                remote: Some(("fork".into(), "published-topic".into())),
            }
        );
    }

    #[test]
    fn branch_delete_pair_never_falls_back_from_a_missing_configured_upstream() {
        let repo = repo(&[("topic", Some(("fork", "gone")))], &[("origin", "topic")]);
        assert_eq!(
            targets(&repo, &BranchMenuTarget::local("topic")).remote,
            None
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("origin", "topic")).local,
            None
        );
    }

    #[test]
    fn branch_delete_pair_requires_unique_remote_when_no_upstream_is_set() {
        let unique = repo(&[("topic", None)], &[("fork", "topic")]);
        assert_eq!(
            targets(&unique, &BranchMenuTarget::local("topic")).remote,
            Some(("fork".into(), "topic".into()))
        );
        let ambiguous = repo(
            &[("topic", None)],
            &[("fork", "topic"), ("origin", "topic")],
        );
        assert_eq!(
            targets(&ambiguous, &BranchMenuTarget::local("topic")).remote,
            None
        );
        // Selecting an exact remote chip disambiguates the remote side.
        assert_eq!(
            targets(&ambiguous, &BranchMenuTarget::remote("fork", "topic")).local,
            Some("topic".into())
        );
    }

    #[test]
    fn branch_delete_pair_does_not_choose_between_multiple_tracking_locals() {
        let repo = repo(
            &[
                ("one", Some(("origin", "topic"))),
                ("two", Some(("origin", "topic"))),
            ],
            &[("origin", "topic")],
        );
        let resolved = targets(&repo, &BranchMenuTarget::remote("origin", "topic"));
        assert_eq!(resolved.local, None);
        assert_eq!(resolved.remote, Some(("origin".into(), "topic".into())));
    }

    #[test]
    fn branch_delete_pair_preserves_typed_remote_identity_and_rejects_head_alias() {
        let repo = repo(
            &[
                ("left", Some(("team/origin", "topic"))),
                ("right", Some(("team", "origin/topic"))),
            ],
            &[
                ("team/origin", "topic"),
                ("team", "origin/topic"),
                ("team", "HEAD"),
            ],
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("team/origin", "topic")).local,
            Some("left".into())
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("team", "origin/topic")).local,
            Some("right".into())
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("team", "HEAD")),
            Targets::default()
        );
        assert_eq!(
            targets(&repo, &BranchMenuTarget::remote("missing", "topic")),
            Targets::default()
        );
    }
}
