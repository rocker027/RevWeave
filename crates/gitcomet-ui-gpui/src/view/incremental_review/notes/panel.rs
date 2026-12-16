use super::*;

impl GitCometView {
    pub(in crate::view) fn with_review_notes(
        &self,
        main: AnyElement,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let Some(editor) = &self.review_notes.editor else {
            return main;
        };
        if !matches!(self.main_slot(), repository_views::MainSlot::History) {
            return main;
        }
        let Some(draft) = self.review_notes.drafts.get(&editor.key) else {
            return main;
        };
        let theme = self.theme;
        let lang = Language::current(cx);
        let revision = self.review_notes.revision;
        let mut button = |id: &'static str, label: &'static str, action: Action| {
            let key = match action {
                Action::Edit(i) | Action::Delete(i) => format!("{id}_{i}"),
                _ => id.to_string(),
            };
            let style = match action {
                Action::Save | Action::Send => components::ButtonStyle::Filled,
                Action::Edit(_) | Action::Delete(_) => components::ButtonStyle::Subtle,
                _ => components::ButtonStyle::Outlined,
            };
            components::Button::new(key.clone(), label)
                .style(style)
                .on_click(theme, cx, move |this, _, window, cx| {
                    this.review_action(action, revision, window, cx);
                })
                .debug_selector(move || key.clone())
        };
        let row = || {
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .flex_none()
                .gap_2()
                .min_w_0()
        };
        let hint = |s: String| {
            div()
                .text_xs()
                .text_color(theme.colors.foreground.secondary)
                .child(s)
        };
        let header = row()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                "{} · {}",
                lang.text("Review comments", "審查意見"),
                draft.notes.len()
            )))
            .child(hint(format!(
                "{} → {}",
                editor.key.base.short(),
                editor.key.tip.short()
            )))
            .child(div().flex_1())
            .child(button(
                "review_close",
                lang.text("Back to diff", "返回差異"),
                Action::Close,
            ));
        let mut content = div()
            .id("review_comments_scroll")
            .flex()
            .flex_col()
            .gap_3()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .overflow_y_scroll();
        if let Some(packet) = &editor.preview {
            content = content.child(
                div()
                    .debug_selector(|| "review_prompt".into())
                    .text_sm()
                    .child(packet.prompt().to_owned()),
            );
            let mut actions = row().child(button(
                "review_back",
                lang.text("Back", "返回"),
                Action::Back,
            ));
            if editor.confirming {
                content = content.child(div().font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{:?} · {:?}", packet.workdir(), packet.branch().unwrap_or("HEAD"))))
                    .child(lang.text(
                        "Send this request to the default local Orca agent? It can edit this checkout without isolation. The model may receive the comments and code. Orca keeps a local receipt. Check the changes yourself before committing.",
                        "將這份請求交給本機 Orca 預設代理？代理會直接修改此工作樹，沒有隔離。意見和程式碼可能傳給模型，並在本機保留派送紀錄。請自行核對變更後再提交。"));
                actions = actions.child(button(
                    "review_send",
                    lang.text("Confirm and send", "確認並送出"),
                    Action::Send,
                ));
            } else {
                actions = actions
                    .child(button(
                        "review_copy",
                        lang.text("Copy request", "複製請求"),
                        Action::Copy,
                    ))
                    .child(button(
                        "review_prepare",
                        lang.text("Send to Orca…", "交給 Orca…"),
                        Action::Prepare,
                    ));
            }
            content = content.child(actions);
        } else if draft.sending {
            content = content.child(lang.text(
                "Waiting for Orca. Closing this panel will not cancel the request.",
                "等待 Orca 回報。關閉面板不會取消已送出的請求。",
            ));
        } else {
            let editing = editor.editing.and_then(|i| draft.notes.get(i));
            if let Some(path) = editing.map(|n| &n.path).or(editor.selected.as_ref()) {
                let mut actions = row().child(button(
                    "review_save",
                    lang.text("Save comment", "儲存意見"),
                    Action::Save,
                ));
                if editing.is_some() {
                    actions = actions.child(button(
                        "review_cancel_edit",
                        lang.text("Cancel", "取消"),
                        Action::CancelEdit,
                    ));
                }
                content = content
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{path:?}")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .min_w_0()
                            .debug_selector(|| "review_input".into())
                            .child(editor.input.clone()),
                    )
                    .child(actions);
            } else {
                content = content.child(lang.text(
                    "Select a changed file and reopen comments to add a note.",
                    "請先選取變更檔案，再開啟審查意見以新增內容。",
                ));
            }
            content = content.child(hint(
                lang.text(
                    "Saved in this window until the repository closes.",
                    "已儲存的意見僅保留在這個視窗，關閉儲存庫即清除。",
                )
                .into(),
            ));
            if !draft.notes.is_empty() && editing.is_none() {
                content = content.child(row().child(button(
                    "review_preview_request",
                    lang.text("Preview request", "預覽請求"),
                    Action::Preview,
                )));
            }
            for (i, note) in draft.notes.iter().enumerate() {
                let mut heading = row().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(format!("{:?}", note.path)),
                );
                if editing.is_none() {
                    heading = heading
                        .child(button(
                            "review_edit",
                            lang.text("Edit", "編輯"),
                            Action::Edit(i),
                        ))
                        .child(button(
                            "review_delete",
                            lang.text("Remove", "移除"),
                            Action::Delete(i),
                        ));
                }
                content = content.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(theme.colors.stroke.subtle)
                        .py_1()
                        .child(heading)
                        .child(note.text.clone()),
                );
            }
            if let Some(report) = &draft.report {
                content = content.child(div().text_sm().child(report.clone()));
            }
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .p_3()
            .gap_3()
            .text_size(theme.ui_text(13.))
            .child(header)
            .children(
                editor
                    .notice
                    .clone()
                    .map(|s| div().debug_selector(|| "review_notice".into()).child(s)),
            )
            .child(content)
            .into_any_element()
    }
}
