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
        cancel_button_labeled(
            "branch_exists_cancel",
            "branch_exists_cancel_hint",
            language.text("Cancel", "取消"),
            theme,
        )
        .on_click(theme, cx, |this, _e, _w, cx| {
            this.resolve_open_branch_exists_prompt(BranchExistsChoice::Cancel);
            this.close_popover(cx);
        }),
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
                .on_click(theme, cx, |this, _e, _w, cx| {
                    this.resolve_open_branch_exists_prompt(BranchExistsChoice::CheckoutExisting);
                    this.close_popover(cx);
                })
                .debug_selector(|| "branch_exists_checkout_existing".to_string()),
            )
            .child(
                components::Button::new("branch_exists_overwrite", overwrite_label)
                    .style(components::ButtonStyle::Danger)
                    .on_click(theme, cx, |this, _e, _w, cx| {
                        this.resolve_open_branch_exists_prompt(
                            BranchExistsChoice::OverwriteAndCheckout,
                        );
                        this.close_popover(cx);
                    })
                    .debug_selector(|| "branch_exists_overwrite".to_string()),
            ),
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
