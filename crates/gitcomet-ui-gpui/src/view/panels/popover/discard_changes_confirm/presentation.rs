use super::super::review_dialog::path_label;
use super::*;

#[cfg(test)]
mod tests;

impl Request {
    fn labels(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Files { .. } => (
                "discard_changes_cancel",
                "discard_changes_cancel_hint",
                "discard_changes_go",
            ),
            Self::Folder { .. } => (
                "discard_folder_changes_cancel",
                "discard_folder_changes_cancel_hint",
                "discard_folder_changes_go",
            ),
            Self::All => (
                "discard_all_confirm_cancel",
                "discard_all_cancel_hint",
                "discard_all_confirm_go",
            ),
        }
    }

    fn title(&self, lang: Language) -> &'static str {
        match self {
            Self::Files { .. } => lang.text("Discard changes?", "要捨棄變更嗎？"),
            Self::Folder { .. } => lang.text(
                "Discard changes in this folder?",
                "要捨棄資料夾內的變更嗎？",
            ),
            Self::All => lang.text("Discard all unstaged changes?", "要捨棄全部未暫存變更嗎？"),
        }
    }
}

impl Problem {
    fn detail(self, repo: &RepoState) -> Option<&str> {
        let failure = match self {
            Self::SubmodulesUnavailable => match &repo.submodules {
                Loadable::Error(error) => error,
                _ => return None,
            },
            Self::Unavailable => match (&repo.worktree_status, &repo.staged_status, &repo.status) {
                (Loadable::Error(error), _, _)
                | (_, Loadable::Error(error), _)
                | (_, _, Loadable::Error(error)) => error,
                _ => return None,
            },
            _ => return None,
        };
        failure.lines().map(str::trim).find(|line| !line.is_empty())
    }

    fn message(self, lang: Language) -> &'static str {
        match self {
            Self::Reading => lang.text("Checking files and submodules…", "正在確認檔案與子模組…"),
            Self::Busy => lang.text(
                "Git is busy. Wait for it to finish, then confirm again.",
                "Git 正在處理其他操作。請等候完成後再確認。",
            ),
            Self::Changed => lang.text(
                "The selection or file status changed. Nothing was discarded.",
                "選取範圍或檔案狀態已變更。這次沒有捨棄任何檔案。",
            ),
            Self::Unavailable => lang.text(
                "Could not read the file list. Reload to check these changes.",
                "無法讀取檔案清單。請重新載入後確認變更。",
            ),
            Self::SubmodulesUnavailable => lang.text(
                "Could not check which paths are submodules.",
                "無法確認哪些路徑是子模組。",
            ),
            Self::ConflictedSubmodule => lang.text(
                "Resolve submodule conflicts separately before discarding these changes.",
                "請先另外處理子模組的衝突，再捨棄這些變更。",
            ),
            Self::AddedSubmodule => lang.text(
                "Removing a new submodule also changes .gitmodules. Review it separately in Submodules.",
                "移除新增的子模組也會變更 .gitmodules。請到「子模組」中單獨處理。",
            ),
            Self::WrongRepository => lang.text(
                "This repository is no longer active. Cancel and reopen the confirmation.",
                "原來的儲存庫已不在使用中。請取消後重新確認。",
            ),
            Self::Missing => lang.text(
                "The original selection is no longer available. Cancel and select the files again.",
                "原先的選取範圍已失效。請取消後重新選取檔案。",
            ),
            Self::Unsupported => lang.text(
                "Open the repository’s Changes list to discard whole files.",
                "請從儲存庫的變更清單捨棄整個檔案的變更。",
            ),
        }
    }
}

impl Action {
    fn label(self, lang: Language) -> &'static str {
        match self {
            Self::RemoveUntracked => lang.text("Delete", "刪除"),
            Self::RemoveAdded => lang.text("Delete added", "刪除新增檔"),
            Self::RemoveConflict => lang.text("Delete (ours)", "依我方刪除"),
            Self::ResetSubmodule => lang.text("Reset module", "重設子模組"),
            Self::ResolveOurs => lang.text("Use ours", "採用我方"),
            Self::Restore => lang.text("Restore", "還原"),
        }
    }
}

impl Plan {
    fn summary(&self, lang: Language) -> String {
        let total = self.items.len();
        let deletions = self.deletions;
        match (lang, total, deletions) {
            (Language::English, 0, _) => "No changes to discard.".into(),
            (Language::English, 1, 1) => "This file will be deleted.".into(),
            (Language::English, 1, _) => "1 file will change.".into(),
            (Language::English, n, 0) => format!("{n} files will change."),
            (Language::English, n, d) if n == d => format!("{d} files will be deleted."),
            (Language::English, n, d) => format!("{n} files affected, including {d} to delete."),
            (Language::TraditionalChinese, 0, _) => "沒有可捨棄的變更。".into(),
            (Language::TraditionalChinese, n, 0) => format!("會變更 {n} 個檔案。"),
            (Language::TraditionalChinese, n, d) if n == d => format!("會刪除 {d} 個檔案。"),
            (Language::TraditionalChinese, n, d) => {
                format!("會影響 {n} 個檔案，其中 {d} 個會被刪除。")
            }
        }
    }

    fn action_label(&self, lang: Language) -> &'static str {
        if self.deletions == 0 {
            lang.text("Discard", "捨棄")
        } else if self.deletions == self.items.len() {
            lang.text("Delete", "刪除")
        } else {
            lang.text("Discard and delete", "捨棄並刪除")
        }
    }

    fn notes(&self, lang: Language) -> Vec<String> {
        let mut notes = Vec::new();
        if self.has(Action::RemoveUntracked) {
            notes.push(
                lang.text(
                    "Untracked files will be deleted without moving them to the Trash.",
                    "未追蹤的檔案會直接刪除，不會移到垃圾桶。",
                )
                .to_string(),
            );
        }
        if self.has(Action::RemoveAdded) {
            notes.push(
                lang.text(
                    "New files marked for deletion will be removed from staging and from disk.",
                    "標示為刪除的新增檔案會從暫存區與磁碟移除。",
                )
                .to_string(),
            );
        }
        if self.has(Action::ResetSubmodule) {
            notes.push(lang.text(
                "Submodules will return to the recorded commit. Local changes inside them may be lost.",
                "子模組會重設至記錄的提交，裡面未提交的修改可能遺失。",
            ).to_string());
        }
        if let Some(note) = self.conflict_note() {
            notes.push(
                lang.text(
                    note,
                    "衝突會採用我方版本（ours）並暫存為已解決。我方沒有的檔案會被刪除。",
                )
                .to_string(),
            );
        }
        if self.has(Action::Restore) {
            notes.push(
                lang.text(
                    "Restored files will match the staged version. Unstaged edits will be lost.",
                    "標示為還原的檔案會回到暫存區的版本，未暫存的修改會遺失。",
                )
                .to_string(),
            );
        }
        let n = self.skipped_staged;
        if n > 0 {
            notes.push(match lang {
                Language::English => format!(
                    "Skipped {n} staged-only {}. Unstage first to discard those edits.",
                    if n == 1 { "file" } else { "files" }
                ),
                Language::TraditionalChinese => {
                    format!("略過 {n} 個只有暫存變更的檔案。要捨棄這些修改，請先取消暫存。")
                }
            });
        }
        let n = self.skipped_submodules;
        if n > 0 {
            notes.push(match lang {
                Language::English => format!(
                    "Skipped {n} {}. Review each from its own row.",
                    if n == 1 { "submodule" } else { "submodules" }
                ),
                Language::TraditionalChinese => {
                    format!("略過 {n} 個子模組。請從各自的檔案列單獨檢視。")
                }
            });
        }
        notes
    }
}

fn files(
    host: &PopoverHost,
    review: &Review,
    plan: &Rc<Plan>,
    visible: usize,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = host.theme;
    let lang = Language::current(cx);
    let height = components::control_height(popover_ui_scale(cx));
    let total = plan.items.len();
    let plan = Rc::clone(plan);
    let row = move |host: &PopoverHost, i: usize, cx: &mut gpui::Context<PopoverHost>| {
        let item = &plan.items[i];
        let text =
            components::TruncatedText::path(path_label(plan.path(item)), theme.ui_text(13.0))
                .id(("discard_review_text", i))
                .text_color(theme.colors.foreground.secondary)
                .path_leaf_color(theme.colors.foreground.primary)
                .full_text_tooltip(host.tooltip_host.clone());
        div()
            .debug_selector(move || format!("discard_review_row_{i}"))
            .flex()
            .items_center()
            .h(height)
            .min_w(px(0.))
            .gap_2()
            .pl_2()
            .pr_4()
            .child(div().flex_1().min_w(px(0.)).child(text.render(cx)))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme.colors.foreground.primary)
                    .text_size(theme.ui_text(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(item.action.label(lang)),
            )
            .into_any_element()
    };
    // A short review has nothing to scroll. Avoid the measuring pass and
    // scrollbar, while keeping the same labels, truncation and tooltips.
    if total <= visible {
        return div()
            .flex()
            .flex_col()
            .w_full()
            .flex_shrink_0()
            .children((0..total).map(|i| row(host, i, cx)));
    }
    let list = uniform_list(
        "discard_review_list",
        total,
        cx.processor(move |host, range: Range<usize>, _, cx| {
            range.map(|i| row(host, i, cx)).collect()
        }),
    )
    .h_full()
    .track_scroll(&review.scroll);
    div()
        .relative()
        .w_full()
        .min_h(px(0.))
        .h(height * visible)
        .flex_shrink_0()
        .child(list)
        .child(
            components::Scrollbar::new("discard_review_scrollbar", review.scroll.clone())
                .render(theme),
        )
}

fn explanation(theme: AppTheme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .text_size(theme.ui_text(13.0))
        .text_color(theme.colors.foreground.secondary)
        .child(text.into())
}

pub(super) fn render(
    host: &PopoverHost,
    review: &mut Review,
    preview: Result<Rc<Plan>, Problem>,
    window: &Window,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let theme = host.theme;
    let lang = Language::current(cx);
    let scale = popover_ui_scale(cx);
    let size = review_dialog::Size::new(window, cx);
    let available = size.body;
    let (cancel, hint, go) = review.request.labels();
    let mut body = div()
        .id("discard_review_body")
        .debug_selector(|| "discard_review_body".to_string())
        .max_h(available)
        .track_scroll(&review.body)
        .overflow_y_scroll();
    let mut label = lang.text("Discard", "捨棄");
    let mut visible = 0;
    if let Request::Folder { folder, .. } = &review.request {
        body = body.child(
            div().px_2().py_1().min_w(px(0.)).child(
                components::TruncatedText::path(path_label(folder), theme.ui_text(13.0))
                    .id("discard_folder_name")
                    .full_text_tooltip(host.tooltip_host.clone())
                    .text_color(theme.colors.foreground.secondary)
                    .render(cx),
            ),
        );
    }
    match &preview {
        Ok(plan) => {
            label = plan.action_label(lang);
            body = body.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(theme.ui_text(14.0))
                    .text_color(theme.colors.foreground.primary)
                    .font_weight(FontWeight::MEDIUM)
                    .child(plan.summary(lang)),
            );
            for note in plan.notes(lang) {
                body = body.child(explanation(theme, note));
            }
            if !plan.items.is_empty() {
                let fit = (available / components::control_height(scale)).floor() as usize;
                visible = plan.items.len().min(fit.clamp(1, 6));
                body = body.child(explanation(
                    theme,
                    lang.text(
                        "RevWeave can’t undo this action.",
                        "RevWeave 無法復原這項操作。",
                    ),
                ));
                body = body
                    .child(popover_rule(theme))
                    .child(files(host, review, plan, visible, cx));
            }
        }
        Err(problem) => {
            let problem = *problem;
            body = body.child(
                explanation(theme, problem.message(lang))
                    .debug_selector(|| "discard_review_notice".to_string()),
            );
            if let Some(detail) = host.active_repo().and_then(|repo| problem.detail(repo)) {
                let text = components::TruncatedText::new(
                    SharedString::from(detail.to_owned()),
                    theme.ui_text(12.0),
                )
                .id("discard_review_error_text")
                .text_color(theme.colors.foreground.secondary)
                .full_text_tooltip(host.tooltip_host.clone());
                body = body.child(
                    div()
                        .px_2()
                        .py_1()
                        .min_w(px(0.))
                        .debug_selector(|| "discard_review_error".to_string())
                        .child(text.render(cx)),
                );
            }
            if matches!(
                problem,
                Problem::Changed | Problem::Unavailable | Problem::SubmodulesUnavailable
            ) {
                let text = match problem {
                    Problem::SubmodulesUnavailable => lang.text("Retry", "重試"),
                    Problem::Unavailable => lang.text("Reload", "重新載入"),
                    _ => lang.text("Review changes", "重新檢視"),
                };
                body = body.child(
                    div().px_2().py_1().child(
                        components::Button::new("discard_review_again", text)
                            .style(components::ButtonStyle::Outlined)
                            .on_click(theme, cx, move |host, _, _, cx| {
                                let Some(review) = host.discard_review.as_mut() else {
                                    return;
                                };
                                let repo_id = review.repo_id;
                                match problem {
                                    Problem::SubmodulesUnavailable => {
                                        host.store.dispatch(Msg::LoadSubmodules { repo_id });
                                    }
                                    Problem::Unavailable => {
                                        host.store.dispatch(Msg::ReloadRepo { repo_id })
                                    }
                                    _ => {
                                        review.changed = false;
                                        review.check_publication = true;
                                        review.shown = None;
                                        review.last_read = None;
                                        review.body = gpui::ScrollHandle::new();
                                        review.scroll = UniformListScrollHandle::new();
                                    }
                                }
                                cx.notify();
                            }),
                    ),
                );
            }
        }
    }
    let shown = preview.ok().filter(|p| !p.items.is_empty());
    review.visible_rows = visible;
    let cancel = dialog_cancel_button(cancel, hint, theme, cx);
    let go = components::Button::new(go, label)
        .style(components::ButtonStyle::Danger)
        .disabled(shown.is_none())
        .on_click(theme, cx, move |host, _, window, cx| {
            if let Some(seen) = &shown {
                confirm(host, seen, window, cx);
            }
        });
    size.render(theme, review.request.title(lang), body, cancel, go)
}
