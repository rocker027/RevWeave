//! Render only the captured tips and decisions from this preview.
use super::*;

pub(super) fn confirm_label(strategy: Option<Strategy>, language: Language) -> &'static str {
    match strategy {
        Some(Strategy::FastForward) => language.text("Fast-forward worktree", "快轉工作樹"),
        Some(Strategy::Merge) => language.text("Merge into worktree", "合併至工作樹"),
        Some(Strategy::Rebase) => language.text("Rebase worktree", "變基工作樹"),
        None => language.text("Confirm sync", "確認同步"),
    }
}

fn recommendation(strategy: Strategy, language: Language) -> &'static str {
    match strategy {
        Strategy::FastForward => language.text(
            "The worktree has no unique commits. Fast-forward without creating a merge commit.",
            "工作樹沒有獨有的提交，快轉即可更新，無需建立合併提交。",
        ),
        Strategy::Merge => language.text(
            "Both branches have new commits. Merge preserves both histories and commit IDs.",
            "雙方都有新提交，合併會保留兩邊的歷史與提交識別碼。",
        ),
        Strategy::Rebase => language.text(
            "Tracked files have local edits. Rebase can temporarily stash them and reapply them afterward.",
            "已追蹤檔案有本機改動，變基可以暫存這些改動，完成後再套回。",
        ),
    }
}

pub(super) fn advice(
    preview: &WorktreeSyncPreview,
    theme: AppTheme,
    language: Language,
) -> gpui::Div {
    let mut section = div().flex().flex_col().gap_1().min_w_0();
    if let Some(strategy) = preview.recommended {
        let label = strategy_label(strategy, language);
        let title = match language {
            Language::English => format!("Recommended · {label}"),
            Language::TraditionalChinese => format!("建議使用{label}"),
        };
        section = section
            .debug_selector(|| "worktree_sync_recommendation".into())
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.accent.foreground)
                    .child(title),
            )
            .child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .child(recommendation(strategy, language)),
            );
    }
    section
}

pub(super) fn direction(
    preview: &WorktreeSyncPreview,
    theme: AppTheme,
    language: Language,
) -> impl IntoElement {
    let mut rows = div()
        .id("worktree_sync_direction")
        .debug_selector(|| "worktree_sync_direction".to_owned())
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1();
    for (id, label, name, oid) in [
        (
            "worktree_sync_from",
            language.text("From", "來源"),
            short_ref(&preview.base_ref),
            preview.base_head.short(),
        ),
        (
            "worktree_sync_to",
            language.text("Update", "更新"),
            preview.branch.as_str(),
            preview.head.short(),
        ),
    ] {
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.colors.foreground.secondary)
                        .child(label),
                )
                .child(
                    div()
                        .id(id)
                        .debug_selector(move || id.into())
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.to_owned())
                        .gitcomet_tooltip(theme, name.to_owned().into()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.colors.foreground.secondary)
                        .child(oid.to_owned()),
                ),
        );
    }
    rows
}

pub(super) fn incoming(
    pane: &SidebarPaneView,
    commits: Option<&[(String, String)]>,
    total: usize,
    language: Language,
    cx: &mut gpui::Context<SidebarPaneView>,
) -> gpui::Div {
    let theme = pane.theme;
    let section = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(theme.colors.stroke.default)
        .pt_2();
    let Some(commits) = commits else {
        return section
            .debug_selector(|| "worktree_sync_commits_error".into())
            .text_color(theme.colors.status.warning.foreground)
            .child(language.text(
                "Could not read the incoming commits. Refresh the preview.",
                "無法讀取待帶入的提交，請更新預覽。",
            ));
    };
    let count = commits.len();
    let heading = match language {
        Language::English if total > count => {
            format!("Incoming commits · latest {count} of {total}")
        }
        Language::TraditionalChinese if total > count => {
            format!("待帶入的提交 · 顯示最新 {count} 筆，共 {total} 筆")
        }
        Language::English => format!("Incoming commits · {total}"),
        Language::TraditionalChinese => format!("待帶入的提交 · {total} 筆"),
    };
    let mut section = section
        .debug_selector(|| "worktree_sync_commits".into())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(heading));
    for (index, commit) in commits.iter().enumerate() {
        section =
            section.child(pane.workspace_commit_link(CommitList::Incoming, index, commit, cx));
    }
    section
}
