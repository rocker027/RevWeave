use super::super::worktree_workspace_sync::CommitList;
use super::*;

impl SidebarPaneView {
    pub(super) fn open_workspace_batch(
        &mut self,
        repo_id: RepoId,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self.active_repo().filter(|repo| repo.id == repo_id) else {
            return;
        };
        let Some(trees) = repo.worktrees.ready() else {
            return;
        };
        let sources: Vec<_> = self
            .workspace_selected
            .iter()
            .filter(|path| {
                trees
                    .iter()
                    .skip(1)
                    .any(|tree| &tree.path == *path && finish_branch(tree).is_some())
                    && self
                        .worktree_workspace_status
                        .get(*path)
                        .is_some_and(|s| s.available)
                    && !self.state.worktree_finish_protects_worktree(repo_id, path)
            })
            .cloned()
            .collect();
        if sources.is_empty() || sources.len() != self.workspace_selected.len() {
            return;
        }
        let target = trees.first().and_then(finish_branch).map(str::to_owned);
        let kind = WorktreePopoverKind::FinishSetup {
            preselected: sources,
            target,
            mode: None,
        };
        let _ = self.root_view.update(cx, |root, cx| {
            root.open_popover_centered(PopoverKind::worktree(repo_id, kind), window, cx);
        });
    }

    pub(super) fn workspace_detail(
        &self,
        repo_id: RepoId,
        trees: &[Worktree],
        workdir: &Path,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let language = Language::current(cx);
        let Some(tree) = trees.iter().find(|tree| tree.path == workdir) else {
            return div().into_any_element();
        };
        let status = self.worktree_workspace_status.get(&tree.path);
        let available = status.is_some_and(|s| s.available);
        let primary = trees.first().is_some_and(|t| t.path == tree.path);
        let label = checkout_label(tree, language);
        let path = tree.path.display().to_string();
        let mut detail = div()
            .id("worktree_workspace_detail")
            .debug_selector(|| "worktree_workspace_detail".to_owned())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(theme.colors.stroke.default)
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(theme.ui_text(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .id("worktree_workspace_detail_branch")
                    .min_w_0()
                    .truncate()
                    .debug_selector(|| "worktree_workspace_detail_branch".into())
                    .child(label.clone())
                    .gitcomet_tooltip(theme, label.into()),
            )
            .child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .child(language.text("Current worktree", "目前工作樹")),
            )
            .child(
                div()
                    .id("worktree_workspace_detail_path")
                    .min_w_0()
                    .truncate()
                    .child(path.clone())
                    .gitcomet_tooltip(theme, path.into()),
            )
            .child(div().child(status_label(
                language,
                tree.bare,
                primary,
                status.and_then(|s| s.dirty),
                status.and_then(|s| s.divergence),
            )));
        let mut actions = div().flex().flex_wrap().gap_1();
        for (action, id, en, zh) in [
            (
                WorkspaceAction::Changes,
                "worktree_workspace_detail_changes",
                "View changes",
                "查看改動",
            ),
            (
                WorkspaceAction::Compare,
                "worktree_workspace_detail_compare",
                "Compare with primary",
                "與主工作樹比較",
            ),
            (
                WorkspaceAction::Conflicts,
                "worktree_workspace_detail_conflicts",
                "Resolve conflicts",
                "處理衝突",
            ),
        ] {
            if primary && matches!(action, WorkspaceAction::Compare) {
                continue;
            }
            if matches!(action, WorkspaceAction::Conflicts)
                && !status.and_then(|s| s.conflicts).is_some_and(|n| n > 0)
            {
                continue;
            }
            let path = tree.path.clone();
            actions = actions.child(
                components::Button::new(id, language.text(en, zh))
                    .style(components::ButtonStyle::Outlined)
                    .disabled(!available || tree.bare)
                    .on_click(theme, cx, move |this, _, window, cx| {
                        this.request_workspace_action(repo_id, path.clone(), action, window, cx)
                    })
                    .debug_selector(move || id.to_owned()),
            );
        }
        detail = detail.child(actions);
        if let Some(status) = status.filter(|s| s.available && !s.recent.is_empty()) {
            detail = detail.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(language.text("Recent commits", "近期提交")),
            );
            for (index, commit) in status.recent.iter().enumerate() {
                detail =
                    detail.child(self.workspace_commit_link(CommitList::Recent, index, commit, cx));
            }
        }
        detail.into_any_element()
    }
}
