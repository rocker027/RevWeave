use super::*;
use crate::localization::text;
use gitcomet_core::domain::Worktree;
use gitcomet_core::services::{BranchWorktreeCleanup, WorktreeBranchDeletion};

/// Git lists the primary worktree first, even when queried from a linked checkout.
pub(super) fn linked_worktree<'a>(
    repo: &'a RepoState,
    local: &str,
    tip: &CommitId,
) -> Option<&'a Worktree> {
    if !repo.is_bare() && repo.head_branch.ready().is_some_and(|head| head == local) {
        return None;
    }
    let worktrees = repo.worktrees.ready()?;
    let mut holding = worktrees
        .iter()
        .enumerate()
        .filter(|(_, tree)| !tree.bare && tree.branch.as_deref() == Some(local));
    let (index, tree) = holding.next()?;
    (holding.next().is_none()
        && index != 0
        && !tree.detached
        && tree.path != repo.spec.workdir
        && tree.head.as_ref() == Some(tip))
    .then_some(tree)
}

/// A bare repository can point HEAD at a branch checked out in a linked worktree.
pub(super) fn cleanup_preserves_head(
    repo: &RepoState,
    local: &str,
    branches: &WorktreeBranchDeletion,
) -> bool {
    matches!(branches, WorktreeBranchDeletion::Keep)
        || repo.head_branch.ready().is_some_and(|head| head != local)
}

fn targets_unchanged(state: &AppState, repo_id: RepoId, cleanup: &BranchWorktreeCleanup) -> bool {
    let Some(repo) = state.repos.iter().find(|repo| repo.id == repo_id) else {
        return false;
    };
    if state.active_repo != Some(repo_id)
        || !cleanup_preserves_head(repo, &cleanup.local, &cleanup.branches)
    {
        return false;
    }
    linked_worktree(repo, &cleanup.local, &cleanup.expected_local)
        .is_some_and(|tree| tree.path == cleanup.path)
        && repo.branches.ready().is_some_and(|branches| {
            branches.iter().any(|branch| {
                branch.name == cleanup.local && branch.target == cleanup.expected_local
            })
        })
        && match &cleanup.branches {
            WorktreeBranchDeletion::LocalAndRemote {
                upstream,
                expected_remote,
            } => repo.remote_branches.ready().is_some_and(|branches| {
                branches.iter().any(|branch| {
                    branch.remote == upstream.remote
                        && branch.name == upstream.branch
                        && branch.target == *expected_remote
                })
            }),
            _ => true,
        }
}

pub(super) fn panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    cleanup: BranchWorktreeCleanup,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let (title, details) = match &cleanup.branches {
        WorktreeBranchDeletion::Keep => (
            text(cx, "Remove this worktree?", "要移除這個工作樹嗎？"),
            text(
                cx,
                "The local and remote branches will be kept.",
                "會保留本機與遠端分支。",
            ),
        ),
        WorktreeBranchDeletion::Local => (
            text(
                cx,
                "Remove worktree and delete local branch?",
                "要移除工作樹並刪除本機分支嗎？",
            ),
            text(
                cx,
                "The local branch must be merged into the current HEAD. If branch deletion fails after removal, the worktree stays removed.",
                "本機分支須已合併至目前 HEAD。若後續刪除分支失敗，工作樹仍已移除。",
            ),
        ),
        WorktreeBranchDeletion::LocalAndRemote { .. } => (
            text(
                cx,
                "Remove worktree and delete both branches?",
                "要移除工作樹並刪除本機與遠端分支嗎？",
            ),
            text(
                cx,
                "Both branches must be merged into the current HEAD. After removing the worktree, the remote branch is deleted for everyone, then the local branch. If a step fails, earlier deletions remain in effect.",
                "兩個分支都須已合併至目前 HEAD。移除工作樹後會先刪除遠端分支，再刪除本機分支。刪除遠端會影響所有使用者。若中途失敗，已完成的刪除仍然有效。",
            ),
        ),
    };
    let mut dialog = ConfirmDialog::new(title, DIALOG_540_WIDTH)
        .mono_value(theme, cleanup.path.display().to_string())
        .mono_value(theme, format!("refs/heads/{}", cleanup.local));
    if let WorktreeBranchDeletion::LocalAndRemote { upstream, .. } = &cleanup.branches {
        dialog = dialog.mono_value(
            theme,
            format!("{}: refs/heads/{}", upstream.remote, upstream.branch),
        );
    }
    dialog = dialog.text(theme, details).note(
        theme,
        text(
            cx,
            "The worktree must be clean, unlocked and free of ignored files.",
            "工作樹須乾淨、未鎖定，且沒有被 Git 忽略的檔案。",
        ),
    );
    let current = targets_unchanged(&this.state, repo_id, &cleanup);
    let protected = this
        .state
        .worktree_cleanup_blocked_by_finish(repo_id, &cleanup);
    if !current {
        dialog = dialog.note(theme, text(cx, "The worktree or a selected branch changed. Reopen its menu to review the current targets.", "工作樹或選取的分支已變動。請重新開啟選單確認目標。"));
    } else if protected {
        dialog = dialog.note(
            theme,
            text(
                cx,
                "An active Worktree Finish run protects this selection.",
                "進行中的工作樹收尾任務正在使用這個目標。",
            ),
        );
    }
    dialog.render(
        theme,
        dialog_cancel_button(
            "branch_worktree_cleanup_cancel",
            "branch_worktree_cleanup_cancel_hint",
            theme,
            cx,
        ),
        components::Button::new("branch_worktree_cleanup_go", text(cx, "Remove", "移除"))
            .style(components::ButtonStyle::Danger)
            .disabled(!current || protected)
            .on_click(theme, cx, move |this, _event, window, cx| {
                if targets_unchanged(&this.state, repo_id, &cleanup)
                    && !this
                        .state
                        .worktree_cleanup_blocked_by_finish(repo_id, &cleanup)
                {
                    this.store.dispatch(Msg::CleanupBranchWorktree {
                        repo_id,
                        cleanup: cleanup.clone(),
                    });
                    this.close_popover_and_restore_focus(window, cx);
                }
            }),
        cx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitcomet_core::domain::RepoSpec;

    #[test]
    fn cleanup_requires_a_unique_other_linked_checkout_of_the_selected_tip() {
        let tip = CommitId("a".repeat(40).into());
        let tree = |path: &str, branch: &str| Worktree {
            path: path.into(),
            branch: Some(branch.into()),
            head: Some(tip.clone()),
            detached: false,
            bare: false,
        };
        let mut repo = RepoState::new_opening(
            RepoId(1),
            RepoSpec {
                workdir: "/current".into(),
            },
        );
        let mut worktrees = vec![
            tree("/primary", "primary"),
            tree("/current", "main"),
            tree("/side", "topic"),
        ];
        repo.worktrees = Loadable::Ready(Arc::new(worktrees.clone()));
        assert!(linked_worktree(&repo, "primary", &tip).is_none());
        assert!(linked_worktree(&repo, "main", &tip).is_none());
        assert_eq!(linked_worktree(&repo, "topic", &tip), Some(&worktrees[2]));
        assert!(linked_worktree(&repo, "topic", &CommitId("b".repeat(40).into())).is_none());
        worktrees.push(tree("/duplicate", "topic"));
        repo.worktrees = Loadable::Ready(Arc::new(worktrees.clone()));
        assert!(linked_worktree(&repo, "topic", &tip).is_none());
        worktrees.pop();
        worktrees[2].detached = true;
        repo.worktrees = Loadable::Ready(Arc::new(worktrees));
        assert!(linked_worktree(&repo, "topic", &tip).is_none());
    }

    #[test]
    fn bare_origin_can_remove_a_linked_worktree_but_keeps_its_head_branch() {
        use gitcomet_core::domain::{Branch, RemoteBranch, RepositoryMode, Upstream};

        let repo_id = RepoId(7);
        let tip = CommitId("a".repeat(40).into());
        let mut repo = RepoState::new_opening(
            repo_id,
            RepoSpec {
                workdir: "/repo.git".into(),
            },
        );
        repo.repository_mode = Some(RepositoryMode::Bare);
        repo.head_branch = Loadable::Ready("main".into());
        repo.worktrees = Loadable::Ready(Arc::new(vec![
            Worktree {
                path: "/repo.git".into(),
                head: None,
                branch: None,
                bare: true,
                detached: false,
            },
            Worktree {
                path: "/topic".into(),
                head: Some(tip.clone()),
                branch: Some("topic".into()),
                bare: false,
                detached: false,
            },
        ]));
        repo.branches = Loadable::Ready(Arc::new(vec![Branch {
            name: "topic".into(),
            target: tip.clone(),
            upstream: None,
            divergence: None,
        }]));
        let upstream = Upstream {
            remote: "origin".into(),
            branch: "topic".into(),
        };
        repo.remote_branches = Loadable::Ready(Arc::new(vec![RemoteBranch {
            remote: upstream.remote.clone(),
            name: upstream.branch.clone(),
            target: tip.clone(),
        }]));
        let mut state = AppState {
            repos: vec![repo],
            active_repo: Some(repo_id),
            ..AppState::test_default()
        };
        let cleanup = BranchWorktreeCleanup {
            path: "/topic".into(),
            local: "topic".into(),
            expected_local: tip.clone(),
            branches: WorktreeBranchDeletion::Keep,
        };
        let confirm = PopoverKind::BranchWorktreeCleanupConfirm {
            repo_id,
            cleanup: cleanup.clone(),
        };
        assert_eq!(confirm.working_tree_repository(Some(repo_id)), None);

        let local = BranchWorktreeCleanup {
            branches: WorktreeBranchDeletion::Local,
            ..cleanup.clone()
        };
        let both = BranchWorktreeCleanup {
            branches: WorktreeBranchDeletion::LocalAndRemote {
                upstream,
                expected_remote: tip,
            },
            ..cleanup.clone()
        };
        for selection in [&cleanup, &local, &both] {
            assert!(targets_unchanged(&state, repo_id, selection));
        }
        state.repos[0].head_branch = Loadable::Ready("topic".into());
        assert!(targets_unchanged(&state, repo_id, &cleanup));
        assert!(!targets_unchanged(&state, repo_id, &local));
        assert!(!targets_unchanged(&state, repo_id, &both));
    }
}
