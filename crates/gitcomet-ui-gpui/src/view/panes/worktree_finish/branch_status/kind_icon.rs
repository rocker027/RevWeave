//! The icon before a branch name telling local, worktree and remote-only
//! rows apart at a glance. The same icons mark these refs in the commit
//! graph's ref hover; the tooltip carries the meaning in words.

use super::WorktreeFinishView;
use super::model::{self, RowKind};
use crate::localization::Language;
use crate::view::*;

pub(super) fn icon(
    theme: AppTheme,
    language: Language,
    repo: &RepoState,
    name: &str,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let kind = model::row_kind(repo, name);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    div()
        .id(SharedString::from(format!("branch_status_kind_{name}")))
        .debug_selector({
            let name = name.to_owned();
            move || format!("branch_status_kind_{name}")
        })
        .flex_shrink_0()
        .flex()
        .items_center()
        .child(icons::svg_icon(
            path(&kind),
            theme.colors.foreground.secondary,
            scaled_px(13.0),
        ))
        .gitcomet_tooltip(theme, tooltip(language, &kind).into())
}

fn path(kind: &RowKind) -> &'static str {
    match kind {
        RowKind::Local => "icons/computer.svg",
        RowKind::Worktree(_) => "icons/git_worktree.svg",
        RowKind::RemoteOnly => "icons/cloud.svg",
    }
}

fn tooltip(language: Language, kind: &RowKind) -> String {
    match (kind, language) {
        (RowKind::Local, _) => language.text("Local branch", "本機分支").to_owned(),
        (RowKind::Worktree(path), Language::English) => {
            format!("Local branch checked out in a worktree: {}", path.display())
        }
        (RowKind::Worktree(path), Language::TraditionalChinese) => {
            format!("工作樹使用中的本機分支：{}", path.display())
        }
        (RowKind::RemoteOnly, _) => language
            .text(
                "Remote branch only; no local branch",
                "僅存在遠端，本機沒有對應分支",
            )
            .to_owned(),
    }
}
