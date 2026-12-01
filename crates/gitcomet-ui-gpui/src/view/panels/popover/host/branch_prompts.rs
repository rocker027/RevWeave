//! Branch prompts: create, rename, check out a remote branch, and the
//! inline branch picker; each validates its fields and dispatches.

use super::*;

impl PopoverHost {
    pub(in crate::view) fn open_branch_exists_prompt_state(
        &self,
    ) -> Option<BranchExistsPromptState> {
        let Some(PopoverKind::BranchExistsPrompt {
            repo_id,
            name,
            target,
            operation,
        }) = self.popover.as_ref()
        else {
            return None;
        };

        Some(BranchExistsPromptState {
            repo_id: *repo_id,
            name: name.clone(),
            target: target.clone(),
            operation: operation.clone(),
        })
    }

    pub(in crate::view::panels::popover) fn resolve_open_branch_exists_prompt(
        &self,
        choice: BranchExistsChoice,
    ) -> bool {
        let Some(prompt) = self.open_branch_exists_prompt_state() else {
            return false;
        };
        self.store
            .dispatch(Msg::ResolveBranchExistsPrompt { prompt, choice });
        true
    }

    pub(in crate::view::panels::popover) fn graph_remote_new_branch_name(
        &self,
        cx: &App,
    ) -> Option<String> {
        let Some(PopoverKind::BranchExistsPrompt {
            repo_id,
            operation: BranchExistsPromptOperation::GraphRemoteBranch(context),
            ..
        }) = self.popover.as_ref()
        else {
            return None;
        };
        let name = self.create_branch_input.read(cx).text();
        if !gitcomet_core::branch_name::is_valid_branch_name(name) || name == context.local_branch {
            return None;
        }
        let repo = self.state.repos.iter().find(|repo| repo.id == *repo_id)?;
        let branches = repo.branches.ready()?;
        let conflicts = branches.iter().any(|branch| {
            branch.name == name
                || branch
                    .name
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('/'))
                || name
                    .strip_prefix(&branch.name)
                    .is_some_and(|rest| rest.starts_with('/'))
        });
        (!conflicts).then(|| name.to_owned())
    }

    pub(in crate::view::panels::popover) fn confirm_branch_exists_choice(
        &self,
        choice: BranchExistsChoice,
        window: &Window,
        cx: &mut App,
    ) {
        let Some(prompt) = self.open_branch_exists_prompt_state() else {
            return;
        };
        if let BranchExistsPromptOperation::GraphRemoteBranch(context)
        | BranchExistsPromptOperation::RetryRemoteOverwrite(context) = &prompt.operation
        {
            let Some(origin) = self
                .state
                .repos
                .iter()
                .find(|repo| repo.id == prompt.repo_id)
            else {
                return;
            };
            if context.workdir != origin.spec.workdir
                && !crate::app::repository_entry_allowed(
                    cx,
                    &context.workdir,
                    gitcomet_extension_api::EntryOrigin::Chooser,
                    Some(window.window_handle().window_id()),
                )
            {
                return;
            }
        }
        self.store
            .dispatch(Msg::ResolveBranchExistsPrompt { prompt, choice });
    }

    pub(in crate::view::panels::popover) fn submit_graph_remote_new_branch(
        &mut self,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(name) = self.graph_remote_new_branch_name(cx) {
            self.confirm_branch_exists_choice(BranchExistsChoice::CreateTracking(name), window, cx);
        }
    }

    pub(in crate::view::panels::popover) fn inline_branch_picker_active(&self) -> bool {
        matches!(
            self.popover,
            Some(PopoverKind::BranchPicker { .. })
                | Some(PopoverKind::CreateBranchFromRefPrompt {
                    source_selectable: true,
                    ..
                })
                | Some(PopoverKind::Repo {
                    kind: RepoPopoverKind::Worktree(WorktreePopoverKind::AddPrompt),
                    ..
                })
        )
    }

    pub(in crate::view::panels::popover) fn handle_inline_branch_picker_escape(
        &mut self,
        cx: &mut gpui::Context<Self>,
    ) {
        match &self.popover {
            Some(PopoverKind::CreateBranchFromRefPrompt { .. }) => {
                self.branch_picker_selected_index = None;
                if let Some(input) = &self.branch_picker_search_input {
                    let target = self.create_branch_source_target.clone();
                    input.update(cx, |input, cx| {
                        input.clear_transient_key_presses();
                        input.set_text(target, cx);
                        cx.notify();
                    });
                }
                cx.notify();
            }
            Some(PopoverKind::Repo {
                kind: RepoPopoverKind::Worktree(WorktreePopoverKind::AddPrompt),
                ..
            }) => {
                self.branch_picker_selected_index = None;
                if let Some(input) = &self.branch_picker_search_input {
                    let target = self.worktree_ref_source_target.clone();
                    input.update(cx, |input, cx| {
                        input.clear_transient_key_presses();
                        input.set_text(target, cx);
                        cx.notify();
                    });
                }
                cx.notify();
            }
            _ => {
                self.close_popover(cx);
            }
        }
    }

    pub(in crate::view::panels::popover) fn handle_inline_worktree_source_select(
        &mut self,
        name: String,
        upstream: Option<Upstream>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !matches!(
            self.popover,
            Some(PopoverKind::Repo {
                kind: RepoPopoverKind::Worktree(WorktreePopoverKind::AddPrompt),
                ..
            })
        ) {
            return;
        }
        self.worktree_ref_source_target = name;
        self.worktree_ref_source_upstream = upstream;
        if let Some(input) = &self.branch_picker_search_input {
            input.update(cx, |input, cx| {
                input.clear_transient_key_presses();
                input.set_text(self.worktree_ref_source_target.clone(), cx);
                cx.notify();
            });
        }
        self.branch_picker_selected_index = None;
        // Hand focus to Add once the keystroke that picked the ref has
        // finished dispatching, so it cannot land on the button it just
        // moved to; `suppress_worktree_submit_after_ref_enter` covers
        // the same Enter until the next frame is on screen.
        cx.defer_in(window, |this, window, cx| {
            if matches!(
                this.popover,
                Some(PopoverKind::Repo {
                    kind: RepoPopoverKind::Worktree(WorktreePopoverKind::AddPrompt),
                    ..
                })
            ) {
                let focus = if this.can_submit_worktree_add(cx) {
                    this.worktree_focus.submit.clone()
                } else {
                    this.worktree_path_input
                        .read_with(cx, |input, _| input.focus_handle())
                };
                window.focus(&focus, cx);
                cx.notify();
            }
            cx.on_next_frame(window, |this, _window, cx| {
                this.suppress_worktree_submit_after_ref_enter = false;
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(in crate::view::panels::popover) fn handle_inline_branch_picker_select(
        &mut self,
        name: String,
        repo_id: RepoId,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        match &self.popover {
            Some(PopoverKind::CreateBranchFromRefPrompt { .. }) => {
                self.create_branch_source_target = name;
                if let Some(input) = &self.branch_picker_search_input {
                    input.update(cx, |input, cx| {
                        input.clear_transient_key_presses();
                        input.set_text(self.create_branch_source_target.clone(), cx);
                        cx.notify();
                    });
                }
                self.branch_picker_selected_index = None;
                cx.defer_in(window, |this, window, cx| {
                    if matches!(
                        this.popover,
                        Some(PopoverKind::CreateBranchFromRefPrompt { .. })
                    ) {
                        let focus = this
                            .create_branch_input
                            .read_with(cx, |input, _| input.focus_handle());
                        window.focus(&focus, cx);
                        cx.notify();
                    }
                });
                cx.notify();
            }
            Some(PopoverKind::Repo {
                kind: RepoPopoverKind::Worktree(WorktreePopoverKind::AddPrompt),
                ..
            }) => {
                self.handle_inline_worktree_source_select(name, None, window, cx);
            }
            Some(PopoverKind::BranchPicker {
                purpose: BranchPickerPurpose::Delete,
            }) => {
                if self.state.worktree_finish_blocks_workdir_mutation(repo_id)
                    || self.state.worktree_finish_protects_branch(repo_id, &name)
                {
                    self.push_toast(
                        components::ToastKind::Warning,
                        "This branch is protected by an active Worktree Finish run.".to_string(),
                        cx,
                    );
                    self.close_popover(cx);
                    return;
                }
                let is_centered = matches!(self.popover_anchor, Some(PopoverAnchor::Centered));
                self.root_view.request(
                    RootRequest::SetForceDeleteBranchCentered(is_centered),
                    None,
                    cx,
                );
                self.store.dispatch(Msg::DeleteBranch { repo_id, name });
                self.close_popover(cx);
            }
            Some(PopoverKind::BranchPicker {
                purpose: BranchPickerPurpose::RebaseOnto,
            }) => {
                self.open_popover_centered(
                    PopoverKind::RebaseOntoConfirm {
                        repo_id,
                        onto: format!("refs/heads/{name}"),
                    },
                    window,
                    cx,
                );
            }
            Some(PopoverKind::BranchPicker {
                purpose: BranchPickerPurpose::Merge,
            }) => {
                // The same gate as the branch menu's "Merge into current".
                let repo = self.state.repos.iter().find(|repo| repo.id == repo_id);
                let finish_busy =
                    repo.is_some_and(|r| self.state.worktree_finish_blocks_workdir_mutation(r.id));
                if !finish_busy
                    && super::super::merge_commit_confirm::merge_commit_is_allowed(
                        repo,
                        &self.state.large_file_settings,
                    )
                {
                    self.store.dispatch(Msg::MergeRef {
                        repo_id,
                        reference: format!("refs/heads/{name}"),
                    });
                } else {
                    let reason = if finish_busy {
                        "This worktree is currently in use by an active Worktree Finish run"
                    } else if repo.is_some_and(|repo| repo.history_rewrite_busy()) {
                        "Finish the merge, rebase, cherry-pick or revert in progress first"
                    } else {
                        "Merging is off while git-annex manages pull and push for this branch"
                    };
                    self.push_toast(components::ToastKind::Warning, reason.to_string(), cx);
                }
                self.close_popover(cx);
            }
            _ => {
                if self.state.worktree_finish_blocks_workdir_mutation(repo_id)
                    || self.state.worktree_finish_protects_branch(repo_id, &name)
                {
                    self.push_toast(
                        components::ToastKind::Warning,
                        "This worktree or branch is currently protected by an active Worktree Finish run"
                            .to_string(),
                        cx,
                    );
                    self.close_popover(cx);
                    return;
                }
                self.store.dispatch(Msg::CheckoutBranch { repo_id, name });
                self.close_popover(cx);
            }
        }
    }

    pub(in crate::view::panels::popover) fn can_submit_create_branch(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.create_branch_prompt_repo_and_target()
            .is_some_and(|(repo_id, _)| {
                !self.create_branch_checkout_enabled
                    || !self
                        .state
                        .repos
                        .iter()
                        .find(|repo| repo.id == repo_id)
                        .is_some_and(RepoState::is_bare)
            })
            && self
                .create_branch_input
                .read_with(cx, |input, _| is_submittable_branch_name(input.text()))
    }

    pub(in crate::view::panels::popover) fn create_branch_prompt_repo_and_target(
        &self,
    ) -> Option<(RepoId, String)> {
        match &self.popover {
            Some(PopoverKind::CreateBranchFromRefPrompt {
                repo_id,
                source_selectable: true,
                ..
            }) => {
                let target = self.create_branch_source_target.clone();
                if target.is_empty() {
                    None
                } else {
                    Some((*repo_id, target))
                }
            }
            Some(PopoverKind::CreateBranchFromRefPrompt {
                repo_id, target, ..
            }) => Some((*repo_id, target.clone())),
            _ => None,
        }
    }

    pub(in crate::view::panels::popover) fn submit_create_branch(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.can_submit_create_branch(cx) {
            return;
        }
        let Some((repo_id, target)) = self.create_branch_prompt_repo_and_target() else {
            return;
        };
        let name = self
            .create_branch_input
            .read_with(cx, |input, _| input.text().trim().to_string());
        if !is_submittable_branch_name(&name) {
            return;
        }

        let checkout = match self.popover {
            Some(PopoverKind::CreateBranchFromRefPrompt { .. }) => {
                self.create_branch_checkout_enabled
            }
            _ => return,
        };

        if (checkout && self.state.worktree_finish_blocks_workdir_mutation(repo_id))
            || self.state.worktree_finish_protects_branch(repo_id, &name)
        {
            self.push_toast(
                components::ToastKind::Warning,
                "This branch is protected by an active Worktree Finish run.".to_string(),
                cx,
            );
            self.dismiss_inline_popover(window, cx);
            return;
        }

        if checkout {
            self.store.dispatch(Msg::CreateBranchAndCheckout {
                repo_id,
                name,
                target,
                force: false,
            });
        } else {
            self.store.dispatch(Msg::CreateBranch {
                repo_id,
                name,
                target,
            });
        }
        self.dismiss_inline_popover(window, cx);
    }

    pub(in crate::view::panels::popover) fn can_submit_rename_branch(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(PopoverKind::RenameBranchPrompt { name, .. }) = &self.popover else {
            return false;
        };
        self.create_branch_input.read_with(cx, |input, _| {
            let new_name = input.text().trim();
            is_submittable_branch_name(new_name) && new_name != name
        })
    }

    pub(in crate::view::panels::popover) fn submit_rename_branch(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(PopoverKind::RenameBranchPrompt { repo_id, name, .. }) = self.popover.clone()
        else {
            return;
        };
        let new_name = self
            .create_branch_input
            .read_with(cx, |input, _| input.text().trim().to_string());
        if !is_submittable_branch_name(&new_name) || new_name == name {
            return;
        }
        if self.state.worktree_finish_blocks_workdir_mutation(repo_id)
            || self.state.worktree_finish_protects_branch(repo_id, &name)
            || self
                .state
                .worktree_finish_protects_branch(repo_id, &new_name)
        {
            self.push_toast(
                components::ToastKind::Warning,
                "This branch is protected by an active Worktree Finish run.".to_string(),
                cx,
            );
            self.dismiss_inline_popover(window, cx);
            return;
        }
        self.store.dispatch(Msg::RenameBranch {
            repo_id,
            old_name: name,
            new_name,
            force: false,
        });
        self.dismiss_inline_popover(window, cx);
    }

    pub(in crate::view::panels::popover) fn can_submit_checkout_remote_branch(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.create_branch_input
            .read_with(cx, |i, _| !i.text().trim().is_empty())
    }

    pub(in crate::view::panels::popover) fn submit_checkout_remote_branch(
        &mut self,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(PopoverKind::CheckoutRemoteBranchPrompt {
            repo_id,
            remote,
            branch,
        }) = self.popover.clone()
        else {
            return;
        };
        if !self.can_submit_checkout_remote_branch(cx) {
            return;
        }
        let local_branch = self
            .create_branch_input
            .read_with(cx, |i, _| i.text().trim().to_string());

        if self.state.worktree_finish_blocks_workdir_mutation(repo_id)
            || self
                .state
                .worktree_finish_protects_branch(repo_id, &local_branch)
        {
            self.push_toast(
                components::ToastKind::Warning,
                "This branch is protected by an active Worktree Finish run.".to_string(),
                cx,
            );
            self.close_popover(cx);
            return;
        }

        let local_branch_exists = self
            .state
            .repos
            .iter()
            .find(|r| r.id == repo_id)
            .and_then(|repo| match &repo.branches {
                Loadable::Ready(branches) => {
                    Some(branches.iter().any(|b| b.name == local_branch.as_str()))
                }
                _ => None,
            })
            .unwrap_or(false);
        if local_branch_exists {
            self.store.dispatch(Msg::ShowBranchExistsPrompt {
                prompt: BranchExistsPromptState {
                    repo_id,
                    name: local_branch,
                    target: format!("{remote}/{branch}"),
                    operation: BranchExistsPromptOperation::CheckoutRemoteBranch { remote, branch },
                },
            });
            return;
        }

        self.dispatch_checkout_remote_branch(
            repo_id,
            remote,
            branch,
            local_branch,
            CheckoutRemoteBranchMode::Create,
            cx,
        );
    }

    pub(in crate::view::panels::popover) fn dispatch_checkout_remote_branch(
        &mut self,
        repo_id: RepoId,
        remote: String,
        branch: String,
        local_branch: String,
        mode: CheckoutRemoteBranchMode,
        cx: &mut gpui::Context<Self>,
    ) {
        self.store.dispatch(Msg::CheckoutRemoteBranch {
            repo_id,
            remote,
            branch,
            local_branch,
            mode,
        });
        self.diff_renderer.update(cx, |pane, cx| {
            pane.rebuild_diff_cache(cx);
            cx.notify();
        });
        self.close_popover(cx);
    }
}
