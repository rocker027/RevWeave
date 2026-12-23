//! Confirmations for deletions reached from menus and the command palette:
//! nothing is deleted before the user confirms here.
use super::*;
use crate::localization::Language;

pub(super) fn delete_tag_panel(
    this: &mut PopoverHost,
    repo_id: RepoId,
    name: String,
    remote: Option<String>,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let (title, text, command) = match &remote {
        None => (
            language.text("Delete tag?", "要刪除標籤嗎？"),
            language.text(
                "This removes the tag from this repository. A copy pushed to a remote stays there.",
                "這會刪除本機儲存庫的標籤。已推送至遠端的標籤仍會保留。",
            )
                .to_string(),
            format!("git tag -d {name}"),
        ),
        Some(remote) => (
            language.text("Delete tag from remote?", "要刪除遠端標籤嗎？"),
            match language {
                Language::English => format!("This removes the tag from {remote} for everyone who fetches from it."),
                Language::TraditionalChinese => format!("這會從 {remote} 刪除標籤，影響所有從這個遠端擷取的使用者。"),
            },
            format!("git push --delete {remote} refs/tags/{name}"),
        ),
    };
    ConfirmDialog::new(title, DIALOG_420_WIDTH)
        .mono_value(theme, name.clone())
        .text(theme, text)
        .command(theme, command)
        .render(
            theme,
            cancel_button_labeled(
                "delete_tag_confirm_cancel",
                "delete_tag_cancel_hint",
                language.text("Cancel", "取消"),
                theme,
            )
            .on_click(theme, cx, |this, _e, _w, cx| this.close_popover(cx)),
            components::Button::new("delete_tag_confirm_go", language.text("Delete", "刪除"))
                .style(components::ButtonStyle::Danger)
                .on_click(theme, cx, move |this, _e, _w, cx| {
                    match remote.clone() {
                        None => this.store.dispatch(Msg::DeleteTag {
                            repo_id,
                            name: name.clone(),
                        }),
                        Some(remote) => this.store.dispatch(Msg::DeleteRemoteTag {
                            repo_id,
                            remote,
                            name: name.clone(),
                        }),
                    }
                    this.close_popover(cx);
                }),
            cx,
        )
}

/// What "Discard all" would restore: every unstaged and untracked path except
/// submodules, whose discard also wipes uncommitted work inside them and is
/// left to their own rows, with how many were left out. `None` until both the
/// status and the submodule list have loaded.
pub(super) fn discard_all_entries(
    repo: &RepoState,
) -> Option<impl Iterator<Item = (usize, &gitcomet_core::domain::FileStatus)>> {
    let entries = repo.worktree_status_entries()?;
    let submodules = repo.submodules.ready()?;
    let modules: FxHashSet<_> = submodules.iter().map(|s| s.path.as_path()).collect();
    Some(
        entries.iter().enumerate().filter(move |(_, entry)| {
            modules.is_empty() || !modules.contains(entry.path.as_path())
        }),
    )
}

#[cfg(test)]
pub(super) fn discard_all_paths(repo: &RepoState) -> Option<(Vec<std::path::PathBuf>, usize)> {
    let paths: Vec<_> = discard_all_entries(repo)?
        .map(|(_, entry)| entry.path.clone())
        .collect();
    let skipped = repo.worktree_status_entries()?.len() - paths.len();
    Some((paths, skipped))
}
