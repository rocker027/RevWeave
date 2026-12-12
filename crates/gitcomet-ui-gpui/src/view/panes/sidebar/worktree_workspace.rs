//! Linked checkouts of the active repository. Selecting a row opens that checkout.

use super::*;
use crate::kit::interaction::ControlInteractionExt as _;
use crate::view::commands::Command;
use gitcomet_core::domain::{UpstreamDivergence, Worktree};
use std::path::Path;

fn checkout_label(worktree: &Worktree, language: Language) -> String {
    if worktree.bare {
        return language.text("Bare repository", "裸儲存庫").to_owned();
    }
    if worktree.detached {
        let label = language.text("Detached HEAD", "分離 HEAD");
        return match &worktree.head {
            Some(head) => format!("{label} · {}", head.short()),
            None => label.to_owned(),
        };
    }
    worktree
        .branch
        .clone()
        .unwrap_or_else(|| language.text("Branch unavailable", "分支未知").to_owned())
}

/// The primary checkout is the comparison base, so it has no relative counts.
fn status_label(
    language: Language,
    bare: bool,
    primary: bool,
    dirty: Option<usize>,
    divergence: Option<UpstreamDivergence>,
) -> String {
    let mut details = Vec::new();
    if !bare {
        details.push(match dirty {
            Some(0) => language.text("Clean", "乾淨").to_owned(),
            Some(n) => match language {
                Language::English if n == 1 => "• 1 change".to_owned(),
                Language::English => format!("• {n} changes"),
                Language::TraditionalChinese => format!("• {n} 項改動"),
            },
            None => language.text("Changes unknown", "改動未知").to_owned(),
        });
    }
    if !primary {
        match divergence {
            Some(counts) => {
                details.push(format!("↓ {}   ↑ {}", counts.behind, counts.ahead));
            }
            None => details.push(language.text("History unknown", "提交差距未知").to_owned()),
        }
    }
    details.join("   ")
}

pub(super) fn active_finish_run(
    state: &AppState,
    repo_id: RepoId,
) -> Option<gitcomet_state::model::WorktreeFinishRunId> {
    state
        .worktree_finish_run_for_repo(repo_id)
        .filter(|run| run.is_active())
        .map(|run| run.id)
}

fn finish_branch(tree: &Worktree) -> Option<&str> {
    tree.branch
        .as_deref()
        .filter(|branch| !tree.bare && !tree.detached && !branch.is_empty())
}

impl SidebarPaneView {
    fn open_workspace_finish(
        &mut self,
        repo_id: RepoId,
        source: Option<&Path>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let state = self.store.snapshot();
        if state.active_repo != Some(repo_id) {
            return;
        }
        let kind = if let Some(run_id) = active_finish_run(&state, repo_id) {
            WorktreePopoverKind::FinishQueue { run_id }
        } else {
            let Some(path) = source else { return };
            let Some(trees) = state
                .repos
                .iter()
                .find(|repo| repo.id == repo_id)
                .and_then(|repo| repo.worktrees.ready())
            else {
                return;
            };
            let Some((primary, linked)) = trees.split_first() else {
                return;
            };
            if !linked
                .iter()
                .any(|tree| tree.path == path && finish_branch(tree).is_some())
                || !self
                    .worktree_workspace_status
                    .get(path)
                    .is_some_and(|status| status.available)
                || state.worktree_finish_protects_worktree(repo_id, path)
            {
                return;
            }
            WorktreePopoverKind::FinishSetup {
                preselected: vec![path.to_owned()],
                target: finish_branch(primary).map(str::to_owned),
                mode: None,
            }
        };
        let _ = self.root_view.update(cx, |root, cx| {
            root.open_popover_centered(PopoverKind::worktree(repo_id, kind), window, cx);
        });
    }

    pub(super) fn render_worktree_workspace(
        &mut self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        if let Some(panel) = self.render_worktree_sync(theme, cx) {
            return panel;
        }
        let language = Language::current(cx);
        let title = language.text("Worktrees", "工作樹");
        let Some(repo) = self.active_repo() else {
            return components::empty_state(
                theme,
                title,
                language.text("Open a repository.", "請先開啟儲存庫。"),
            )
            .into_any_element();
        };
        let refresh = components::Button::new(
            "worktree_workspace_refresh",
            language.text("Refresh", "重新整理"),
        )
        .style(components::ButtonStyle::Subtle)
        .on_click(theme, cx, |this, _, _, cx| {
            this.refresh_worktree_workspace(cx)
        })
        .debug_selector(|| "worktree_workspace_refresh".to_owned());
        let worktrees = match &repo.worktrees {
            Loadable::Ready(worktrees) if !worktrees.is_empty() => worktrees,
            Loadable::Ready(_) => {
                return components::empty_state(
                    theme,
                    title,
                    language.text("No worktrees found.", "沒有找到工作樹。"),
                )
                .child(refresh)
                .into_any_element();
            }
            Loadable::Error(err) => {
                return components::empty_state(
                    theme,
                    language.text("Could not load worktrees", "無法載入工作樹"),
                    err.clone(),
                )
                .child(refresh)
                .into_any_element();
            }
            Loadable::NotLoaded | Loadable::Loading => {
                return components::empty_state(
                    theme,
                    title,
                    language.text("Loading worktrees…", "正在載入工作樹…"),
                )
                .into_any_element();
            }
        };

        let repo_id = repo.id;
        let active_finish = active_finish_run(&self.state, repo_id);
        let primary = &worktrees[0];
        let base = checkout_label(primary, language);
        let heading = match language {
            Language::English => format!("Relative to primary · {base}"),
            Language::TraditionalChinese => format!("比較基準：主工作樹 · {base}"),
        };
        let legend = language.text(
            "↓ Commits behind the primary checkout   ↑ Commits ahead",
            "↓ 落後主工作樹的提交數   ↑ 領先主工作樹的提交數",
        );

        let mut list = div()
            .id(("worktree_workspace_list", repo.id.0))
            .debug_selector(|| "worktree_workspace_list".to_owned())
            .min_h_0()
            .flex_1()
            .overflow_y_scroll();
        for (index, worktree) in worktrees.iter().enumerate() {
            let is_primary = index == 0;
            let current = worktree.path == repo.spec.workdir;
            let path = self.cached_path_display(&worktree.path);
            let label = checkout_label(worktree, language);
            let marker = match (is_primary, current) {
                (true, true) => language.text("Primary · Current", "主工作樹 · 目前"),
                (true, false) => language.text("Primary", "主工作樹"),
                (false, true) => language.text("Current", "目前"),
                (false, false) => "",
            };
            let status = self.worktree_workspace_status.get(&worktree.path);
            let unavailable = status.is_some_and(|row| !row.available);
            let details = if unavailable {
                language
                    .text("Worktree unavailable", "工作樹無法使用")
                    .to_owned()
            } else if status.is_none() && self.worktree_workspace_loading {
                language
                    .text("Checking status…", "正在檢查狀態…")
                    .to_owned()
            } else {
                status_label(
                    language,
                    worktree.bare,
                    is_primary,
                    status.and_then(|row| row.dirty),
                    status.and_then(|row| row.divergence),
                )
            };
            let action_path: Arc<Path> = worktree.path.as_path().into();
            let checkout = div()
                .id(action_path.clone())
                .flex_1()
                .debug_selector(move || format!("worktree_workspace_row_{index}"))
                .px_2()
                .py_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .control_interaction(
                    controls::InteractionStyle::new(theme),
                    controls::InteractionState::default()
                        .disabled(unavailable)
                        .selected(current, selected_branch_row_bg(theme)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(theme.ui_text(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        )
                        .when(!marker.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(theme.ui_text(11.0))
                                    .text_color(theme.colors.accent.foreground)
                                    .child(marker),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme.ui_text(12.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(path.clone()),
                )
                .when(!details.is_empty(), |row| {
                    row.child(
                        div()
                            .text_size(theme.ui_text(12.0))
                            .when(unavailable, |status| {
                                status.debug_selector(move || {
                                    format!("worktree_workspace_unavailable_{index}")
                                })
                            })
                            .child(details),
                    )
                })
                .gitcomet_tooltip(theme, path)
                .on_activate(
                    unavailable,
                    controls::ControlActivation::Action,
                    cx.listener(move |this, _, window, cx| {
                        this.switch_worktree_workspace(
                            repo_id,
                            action_path.to_path_buf(),
                            window,
                            cx,
                        );
                    }),
                );
            let row = div()
                .flex()
                .items_center()
                .min_w_0()
                .border_b_1()
                .border_color(theme.colors.stroke.default)
                .child(checkout);
            let row = if !is_primary && active_finish.is_none() && finish_branch(worktree).is_some()
            {
                let source = worktree.path.clone();
                let id = format!("worktree_workspace_finish_{index}");
                let finish = components::Button::new(id, language.text("Finish…", "收尾…"))
                    .style(components::ButtonStyle::Subtle)
                    .disabled(!status.is_some_and(|s| s.available))
                    .on_click(theme, cx, move |pane, _, window, cx| {
                        pane.open_workspace_finish(repo_id, Some(&source), window, cx);
                    })
                    .debug_selector(move || format!("worktree_workspace_finish_{index}"))
                    .gitcomet_tooltip(
                        theme,
                        language
                            .text(
                                "Preview merging this worktree into the target branch",
                                "預覽將這棵工作樹合併至目標分支",
                            )
                            .into(),
                    );
                row.child(div().flex_none().pr_1().child(finish))
            } else {
                row
            };
            list = list.child(row);
        }
        if worktrees.len() == 1 {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .p_2()
                    .child(
                        div()
                            .text_size(theme.ui_text(12.0))
                            .text_color(theme.colors.foreground.secondary)
                            .child(language.text(
                                "No linked worktrees yet. Add one to work on another branch in a separate folder.",
                                "目前沒有連結的工作樹。新增後，就能在另一個資料夾處理不同的分支。",
                            )),
                    )
                    .child(
                        components::Button::new(
                            "worktree_workspace_add",
                            language.text("Add worktree…", "新增工作樹…"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, |pane, _, window, cx| {
                            pane.run_command(Command::AddWorktree.id(), window, cx);
                        })
                        .debug_selector(|| "worktree_workspace_add".to_owned()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .id("worktree_workspace_base")
                            .flex_1()
                            .min_w_0()
                            .text_size(theme.ui_text(12.0))
                            .text_color(theme.colors.foreground.secondary)
                            .truncate()
                            .child(heading)
                            .gitcomet_tooltip(theme, legend.into()),
                    )
                    .child(refresh),
            )
            .child(list)
            .when(active_finish.is_some(), |page| {
                page.child(
                    div().flex_none().p_2().child(
                        components::Button::new(
                            "worktree_workspace_finish_queue",
                            language.text("View finish queue", "查看收尾佇列"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, move |pane, _, window, cx| {
                            pane.open_workspace_finish(repo_id, None, window, cx);
                        })
                        .debug_selector(|| "worktree_workspace_finish_queue".to_owned())
                        .w_full(),
                    ),
                )
            })
            .when_some(self.worktree_sync_entry(theme, cx), |page, button| {
                page.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(theme.colors.stroke.default)
                        .p_2()
                        .child(button),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_workspace_status_distinguishes_clean_unknown_and_primary() {
        let relative = Some(UpstreamDivergence {
            ahead: 1,
            behind: 2,
        });
        assert_eq!(
            status_label(Language::English, false, false, Some(3), relative),
            "• 3 changes   ↓ 2   ↑ 1"
        );
        assert_eq!(
            status_label(Language::TraditionalChinese, false, true, Some(0), relative),
            "乾淨"
        );
        assert_eq!(
            status_label(Language::English, false, false, None, None),
            "Changes unknown   History unknown"
        );
        assert_eq!(status_label(Language::English, true, true, None, None), "");
    }

    #[test]
    fn worktree_workspace_checkout_label_identifies_detached_commit_and_bare_base() {
        let mut tree = Worktree {
            branch: None,
            detached: true,
            bare: false,
            path: "/worktrees/example".into(),
            head: Some(CommitId("123456789".into())),
        };
        assert_eq!(
            checkout_label(&tree, Language::English),
            "Detached HEAD · 1234567"
        );
        tree.bare = true;
        assert_eq!(
            checkout_label(&tree, Language::TraditionalChinese),
            "裸儲存庫"
        );
    }
}
