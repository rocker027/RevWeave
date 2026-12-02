use super::*;
use crate::localization::Language;

fn display_target(target: &str) -> SharedString {
    let is_full_object_id =
        matches!(target.len(), 40 | 64) && target.bytes().all(|byte| byte.is_ascii_hexdigit());
    if is_full_object_id {
        format!("{}…", gitcomet_core::domain::short_commit_id(target)).into()
    } else {
        target.to_owned().into()
    }
}

/// Previews the worktree redirect when the listed worktrees show `name`
/// checked out elsewhere; the backend decides for real.
fn worktree_note(
    this: &PopoverHost,
    repo_id: RepoId,
    name: &str,
    operation: &BranchExistsPromptOperation,
    language: Language,
) -> Option<String> {
    let repo = this.state.repos.iter().find(|repo| repo.id == repo_id)?;
    let path = crate::view::rows::listed_worktree_paths_by_branch(repo).remove(name)?;
    let path = path.display();
    let mut note = match language {
        Language::English => format!(
            "'{name}' is checked out in the worktree at {path}. Checkout existing opens that worktree; overwriting applies there and opens it."
        ),
        Language::TraditionalChinese => format!(
            "「{name}」已在 {path} 的工作樹中切換。選擇「切換到現有分支」會開啟該工作樹。選擇覆寫會在該工作樹套用變更並開啟它。"
        ),
    };
    if let BranchExistsPromptOperation::RenameBranch { old_name } = operation
        && matches!(&repo.head_branch, Loadable::Ready(head) if head == old_name)
    {
        note.push_str(language.text(
            " This tab is left on a detached HEAD at the same commit.",
            "此分頁會停留在同一筆提交，並進入 detached HEAD 狀態。",
        ));
    }
    Some(note)
}

fn cancel_action(
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Stateful<gpui::Div> {
    cancel_button_labeled(
        "branch_exists_cancel",
        "branch_exists_cancel_hint",
        language.text("Cancel", "取消"),
        theme,
    )
    .on_click(theme, cx, |this, _event, _window, cx| {
        this.resolve_open_branch_exists_prompt(BranchExistsChoice::Cancel);
        this.close_popover(cx);
    })
}

fn overwrite_action(
    theme: AppTheme,
    label: impl Into<SharedString>,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Stateful<gpui::Div> {
    components::Button::new("branch_exists_overwrite", label)
        .style(components::ButtonStyle::Danger)
        .truncate_label()
        .on_click(theme, cx, |this, _event, window, cx| {
            this.confirm_branch_exists_choice(BranchExistsChoice::OverwriteAndCheckout, window, cx);
        })
        .debug_selector(|| "branch_exists_overwrite".to_string())
}

pub(super) fn panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    name: String,
    target: String,
    operation: BranchExistsPromptOperation,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);

    let (source_label, show_full_text_tooltip, overwrite_label, overwrite_note): (
        SharedString,
        bool,
        &'static str,
        String,
    ) = match &operation {
        BranchExistsPromptOperation::GraphRemoteBranch(context) => {
            return graph_remote_panel(
                this,
                repo_id,
                &name,
                &target,
                &context.workdir,
                Some(context),
                cx,
            );
        }
        BranchExistsPromptOperation::GraphRemoteNameConflict { workdir, .. } => {
            return graph_remote_panel(this, repo_id, &name, &target, workdir, None, cx);
        }
        BranchExistsPromptOperation::CreateBranch => {
            let display = display_target(&target);
            let abbreviated = display.as_ref() != target.as_str();
            (
                format!("{} {display}", language.text("Target:", "目標：")).into(),
                !abbreviated,
                language.text("Overwrite and checkout", "覆寫並切換"),
                language
                    .text(
                        "Overwriting moves the branch to the target commit, clears its upstream tracking, and checks it out.",
                        "覆寫會將分支移至目標提交、清除上游追蹤設定，並切換到該分支。",
                    )
                    .to_owned(),
            )
        }
        BranchExistsPromptOperation::CheckoutRemoteBranch { .. } => {
            let display = display_target(&target);
            let abbreviated = display.as_ref() != target.as_str();
            (
                format!("{} {display}", language.text("Target:", "目標：")).into(),
                !abbreviated,
                language.text("Overwrite and checkout", "覆寫並切換"),
                language
                    .text(
                        "Overwriting moves the local branch to the remote commit, configures it to track that remote branch, and checks it out.",
                        "覆寫會將本機分支移至遠端提交、設定追蹤該遠端分支，並切換到此本機分支。",
                    )
                    .to_owned(),
            )
        }
        BranchExistsPromptOperation::RetryRemoteOverwrite(context) => (
            format!("{target} ({})", context.remote_tip).into(),
            true,
            language.text("Overwrite and checkout", "覆寫並切換"),
            match language {
                Language::English => format!(
                    "In {}, move '{name}' from {} to {}, set its upstream to {target}, and check it out.",
                    context.workdir.display(),
                    context.local_tip,
                    context.remote_tip
                ),
                Language::TraditionalChinese => format!(
                    "在 {} 將「{name}」從 {} 移至 {}，設定上游為 {target}，並切換到該分支。",
                    context.workdir.display(),
                    context.local_tip,
                    context.remote_tip
                ),
            },
        ),
        BranchExistsPromptOperation::RenameBranch { old_name } => (
            format!(
                "{} {old_name} → {name}",
                language.text("Renaming:", "重新命名：")
            )
            .into(),
            true,
            language.text("Overwrite", "覆寫"),
            match language {
                Language::English => format!(
                    "Overwriting deletes the existing '{name}' and renames '{old_name}' to '{name}'."
                ),
                Language::TraditionalChinese => {
                    format!("覆寫會刪除現有的「{name}」，並將「{old_name}」重新命名為「{name}」。")
                }
            },
        ),
    };
    let worktree_note = worktree_note(this, repo_id, &name, &operation, language);

    let mut source_text = components::TruncatedText::new(source_label, theme.ui_text(14.0))
        .id("branch_exists_target_text")
        .text_color(theme.colors.foreground.secondary);
    if show_full_text_tooltip {
        source_text = source_text.full_text_tooltip(this.tooltip_host.clone());
    }

    let mut dialog = ConfirmDialog::new(
        language.text("Branch already exists", "分支已存在"),
        DIALOG_540_WIDTH,
    )
    .text(
        theme,
        match language {
            Language::English => format!("A local branch named '{name}' already exists."),
            Language::TraditionalChinese => format!("名為「{name}」的本機分支已存在。"),
        },
    )
    .section(
        div()
            .debug_selector(|| "branch_exists_target".to_string())
            .px_2()
            .py_1()
            .min_w(px(0.0))
            .font_family(crate::font_preferences::EDITOR_MONOSPACE_FONT_FAMILY)
            .child(source_text.render(cx)),
    )
    .note(theme, overwrite_note);
    if let Some(note) = worktree_note {
        dialog = dialog.section(
            div()
                .debug_selector(|| "branch_exists_worktree_note".to_string())
                .px_2()
                .pb_1()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(SharedString::from(note)),
        );
    }

    dialog.render(
        theme,
        cancel_action(theme, language, cx),
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                components::Button::new(
                    "branch_exists_checkout_existing",
                    language.text("Checkout existing", "切換到現有分支"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, |this, _e, window, cx| {
                    this.confirm_branch_exists_choice(
                        BranchExistsChoice::CheckoutExisting,
                        window,
                        cx,
                    );
                })
                .debug_selector(|| "branch_exists_checkout_existing".to_string()),
            )
            .child(overwrite_action(theme, overwrite_label, cx)),
        cx,
    )
}

fn graph_remote_panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    name: &str,
    target: &str,
    workdir: &std::path::Path,
    overwrite: Option<&gitcomet_core::domain::RemoteOverwriteContext>,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let linked = this
        .state
        .repos
        .iter()
        .find(|repo| repo.id == repo_id)
        .is_some_and(|repo| repo.spec.workdir != workdir);
    let create_label = if linked {
        language.text("Open worktree and create", "開啟工作樹並建立")
    } else {
        language.text("Create branch here", "在此建立分支")
    };
    let title = if overwrite.is_some() {
        language.text("Branch already exists", "分支已存在")
    } else {
        language.text("Choose a local branch name", "選擇本機分支名稱")
    };
    let mut dialog = ConfirmDialog::new(title, DIALOG_540_WIDTH).text(
        theme,
        match (language, overwrite.is_some()) {
            (Language::English, true) => {
                format!("Local branch '{name}' has commits outside {target}.")
            }
            (Language::TraditionalChinese, true) => {
                format!("本機分支「{name}」有尚未包含在 {target} 的提交。")
            }
            (Language::English, false) => {
                format!("The name '{name}' conflicts with an existing local branch.")
            }
            (Language::TraditionalChinese, false) => {
                format!("「{name}」與現有本機分支的名稱衝突。")
            }
        },
    );
    if linked {
        let path = workdir.display();
        dialog = dialog.section(
            popover_detail(
                theme,
                match language {
                    Language::English => format!("'{name}' is checked out in {path}."),
                    Language::TraditionalChinese => format!("「{name}」已在 {path} 工作樹中使用。"),
                },
            )
            .debug_selector(|| "graph_remote_worktree".to_string()),
        );
    }
    let placeholder = language.text("New branch name", "新分支名稱");
    if this.create_branch_input.read(cx).placeholder() != placeholder {
        this.create_branch_input
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
    }
    let can_create = this.graph_remote_new_branch_name(cx).is_some();
    let dialog = dialog
        .section(popover_detail(
            theme,
            match language {
                Language::English => format!("New local branch tracking {target}"),
                Language::TraditionalChinese => format!("建立追蹤 {target} 的本機分支"),
            },
        ))
        .section(
            div()
                .px_2()
                .pb_1()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .min_w(px(0.0))
                        .flex_1()
                        .child(this.create_branch_input.clone()),
                )
                .child(
                    components::Button::new("graph_remote_create", create_label)
                        .disabled(!can_create)
                        .style(components::ButtonStyle::Filled)
                        .on_click(theme, cx, |this, _event, window, cx| {
                            this.submit_graph_remote_new_branch(window, cx);
                        })
                        .debug_selector(|| "graph_remote_create".to_string()),
                ),
        );
    let Some(context) = overwrite else {
        return dialog.render(theme, cancel_action(theme, language, cx), div(), cx);
    };
    let reset_label = match (language, linked) {
        (Language::English, false) => format!("Reset {name} to {target}"),
        (Language::English, true) => format!("Open worktree and reset {name} to {target}"),
        (Language::TraditionalChinese, false) => format!("將 {name} 重設到 {target}"),
        (Language::TraditionalChinese, true) => format!("開啟工作樹並將 {name} 重設到 {target}"),
    };
    dialog
        .note(
            theme,
            match language {
                Language::English => format!(
                    "Resetting moves {name} from {} to {} and sets its upstream to {target}.",
                    display_target(context.local_tip.as_ref()),
                    display_target(context.remote_tip.as_ref())
                ),
                Language::TraditionalChinese => format!(
                    "重設會將 {name} 從 {} 移到 {}，並設定上游為 {target}。",
                    display_target(context.local_tip.as_ref()),
                    display_target(context.remote_tip.as_ref())
                ),
            },
        )
        .render(
            theme,
            cancel_action(theme, language, cx),
            overwrite_action(theme, reset_label, cx),
            cx,
        )
}

#[cfg(test)]
mod tests {
    use super::display_target;

    #[test]
    fn abbreviates_only_full_object_ids() {
        assert_eq!(
            display_target("0123456789abcdef0123456789abcdef01234567").as_ref(),
            "0123456…"
        );
        assert_eq!(
            display_target("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
                .as_ref(),
            "0123456…"
        );
    }

    #[test]
    fn preserves_revision_names_and_short_hex_values() {
        assert_eq!(
            display_target("origin/feature-one").as_ref(),
            "origin/feature-one"
        );
        assert_eq!(
            display_target("origin/feature-two").as_ref(),
            "origin/feature-two"
        );
        assert_eq!(display_target("deadbeef").as_ref(), "deadbeef");
    }
}
