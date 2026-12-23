//! Removing a submodule also cleans up its local Git directory. Keep the
//! warning and the exact module the user opened together until activation.
use super::*;
use crate::localization::Language;
use gitcomet_core::domain::Submodule;
use gitcomet_state::model::{LoadKind, RepoLifetime};

pub(super) struct Review {
    repo_id: RepoId,
    lifetime: Option<RepoLifetime>,
    module: Option<Submodule>,
    pub(super) body: gpui::ScrollHandle,
}

impl Review {
    pub(super) fn open(kind: &PopoverKind, repo: Option<&RepoState>) -> Option<Rc<Self>> {
        let PopoverKind::Repo {
            repo_id,
            kind: RepoPopoverKind::Submodule(SubmodulePopoverKind::RemoveConfirm { path }),
        } = kind
        else {
            return None;
        };
        let repo = repo.filter(|r| r.id == *repo_id);
        let module = repo
            .and_then(|r| r.submodules.ready())
            .and_then(|list| list.iter().find(|m| m.path == *path))
            .cloned();
        Some(Rc::new(Self {
            repo_id: *repo_id,
            lifetime: repo.map(RepoState::lifetime_id),
            module,
            body: gpui::ScrollHandle::new(),
        }))
    }

    fn check(&self, repo: Option<&RepoState>) -> Result<(), Problem> {
        let Some(repo) = repo.filter(|r| {
            r.id == self.repo_id
                && Some(r.lifetime_id()) == self.lifetime
                && r.open.ready().is_some()
                && r.has_working_tree()
        }) else {
            return Err(Problem::Changed);
        };
        if repo.file_discard_busy()
            || repo.loads_in_flight.is_in_flight(LoadKind::Submodules)
            || repo.submodules.is_loading()
        {
            return Err(Problem::Busy);
        }
        let expected = self.module.as_ref().ok_or(Problem::Changed)?;
        if !repo
            .submodules
            .ready()
            .is_some_and(|list| list.contains(expected))
        {
            return Err(Problem::Changed);
        }
        Ok(())
    }

    fn validate(&self, host: &PopoverHost) -> Result<(), Problem> {
        if !host.store.admits_file_discard() {
            return Err(Problem::Changed);
        }
        self.check(host.active_repo())?;
        let state = host.store.snapshot().ok_or(Problem::Changed)?;
        self.check(state.repos.iter().find(|r| Some(r.id) == state.active_repo))
    }
}

enum Problem {
    Busy,
    Changed,
}

impl Problem {
    fn message(&self, lang: Language) -> &'static str {
        match self {
            Self::Busy => lang.text(
                "Git is busy. Wait for it to finish, then review again.",
                "Git 正在處理其他操作。請等候完成後再確認。",
            ),
            Self::Changed => lang.text(
                "Cancel and select the submodule again in the active repository.",
                "請取消，再從目前使用的儲存庫重新選取子模組。",
            ),
        }
    }
}

pub(super) fn panel(
    host: &PopoverHost,
    path: &std::path::Path,
    window: &Window,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let Some(review) = host.submodule_removal.clone() else {
        return div();
    };
    let theme = host.theme;
    let lang = Language::current(cx);
    let size = review_dialog::Size::new(window, cx);
    let status = review.validate(host);
    let mut body = div()
        .id("submodule_remove_body")
        .max_h(size.body)
        .track_scroll(&review.body)
        .overflow_y_scroll()
        .child(div().px_2().py_1().min_w(px(0.)).child(
            components::TruncatedText::path(review_dialog::path_label(path), theme.ui_text(14.))
                .id("submodule_remove_path")
                .full_text_tooltip(host.tooltip_host.clone())
                .text_color(theme.colors.foreground.primary)
                .render(cx),
        ))
        .child(div()
            .debug_selector(|| "submodule_remove_warning".to_string())
            .px_2().py_1()
            .text_size(theme.ui_text(14.))
            .text_color(theme.colors.foreground.primary)
            .child(lang.text(
                "This deletes local files and Git data and updates .gitmodules. Back up local edits and unpushed commits first. RevWeave can’t undo this.",
                "移除時會刪除本機檔案與 Git 資料，並更新 .gitmodules。請先備份本機修改及尚未推送的提交。RevWeave 無法復原這項操作。",
            )));
    if let Err(problem) = &status {
        body = body.child(
            div()
                .debug_selector(|| "submodule_remove_notice".to_string())
                .px_2()
                .py_1()
                .text_size(theme.ui_text(13.))
                .text_color(theme.colors.foreground.secondary)
                .child(problem.message(lang)),
        );
    }
    let cancel = dialog_cancel_button(
        "submodule_remove_cancel",
        "submodule_remove_cancel_hint",
        theme,
        cx,
    );
    let go = components::Button::new("submodule_remove_go", lang.text("Remove", "移除"))
        .style(components::ButtonStyle::Danger)
        .disabled(status.is_err())
        .on_click(theme, cx, move |host, _, window, cx| {
            if !host
                .submodule_removal
                .as_ref()
                .is_some_and(|shown| Rc::ptr_eq(shown, &review))
                || review.validate(host).is_err()
            {
                cx.notify();
                return;
            }
            let Some(module) = &review.module else { return };
            host.store.dispatch(Msg::RemoveSubmodule {
                repo_id: review.repo_id,
                path: module.path.clone(),
            });
            host.close_popover_and_restore_focus(window, cx);
        });
    size.render(
        theme,
        lang.text("Remove submodule?", "要移除子模組嗎？"),
        body,
        cancel,
        go,
    )
}
