use super::*;
use gitcomet_state::store::orca_commit_message::DEFAULT_COMMIT_MESSAGE_PROMPT;

/// The saved template, or the default one when none was saved yet.
pub(super) fn saved_commit_message_prompt() -> String {
    session::load()
        .commit_message_prompt_template
        .filter(|template| !template.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_COMMIT_MESSAGE_PROMPT.to_string())
}

impl SettingsWindowView {
    fn persist_commit_message_prompt(
        &mut self,
        template: String,
        success: &'static str,
        cx: &mut gpui::Context<Self>,
    ) {
        static WRITER: OnceLock<PreferenceWriter> = OnceLock::new();
        let writer = WRITER.get_or_init(PreferenceWriter::default);
        let sequence = writer.next();
        self.commit_message_prompt_status = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            writer.persist(sequence, || {
                // An empty value follows the default as the application is upgraded.
                let template = if template.trim() == DEFAULT_COMMIT_MESSAGE_PROMPT.trim() {
                    String::new()
                } else {
                    template
                };
                session::persist_ui_settings(session::UiSettings {
                    commit_message_prompt_template: Some(template),
                    ..session::UiSettings::default()
                })
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if writer.is_current(sequence) {
                    this.commit_message_prompt_status =
                        prompt_save_status(result, success, Language::current(cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn commit_message_prompt_card(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<gpui::Div> {
        let hint = |label: SharedString| {
            div()
                .px_2()
                .pb_1()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(label)
        };
        self.card(
            "settings_window_commit_message_card",
            text(cx, "AI commit message", "AI 提交訊息"),
            theme,
        )
        .child(hint(
            text(
                cx,
                "The prompt sent to the default Orca agent with the staged diff when you generate a commit message.",
                "產生提交訊息時，這段提示詞會連同已暫存的差異送給 Orca 的預設 agent。",
            )
            .into(),
        ))
        .child(
            div()
                .px_2()
                .pb_1()
                .w_full()
                .min_w(px(0.0))
                .child(self.commit_message_prompt_input.clone()),
        )
        .child(
            div()
                .px_2()
                .pb_1()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    components::Button::new(
                        "settings_window_commit_message_save",
                        text(cx, "Save", "儲存"),
                    )
                    .style(components::ButtonStyle::Filled)
                    .on_click(theme, cx, |this, _e, _w, cx| {
                        this.save_commit_message_prompt(cx);
                    }),
                )
                .child(
                    components::Button::new(
                        "settings_window_commit_message_reset",
                        text(cx, "Restore default", "還原預設"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, |this, _e, _w, cx| {
                        this.reset_commit_message_prompt(cx);
                    }),
                ),
        )
        .when_some(self.commit_message_prompt_status.clone(), |card, status| {
            card.child(hint(status))
        })
    }

    fn save_commit_message_prompt(&mut self, cx: &mut gpui::Context<Self>) {
        let template = self.commit_message_prompt_input.read(cx).text().to_string();
        self.persist_commit_message_prompt(
            template,
            text(cx, "Prompt template saved.", "已儲存提示詞模板。"),
            cx,
        );
    }

    fn reset_commit_message_prompt(&mut self, cx: &mut gpui::Context<Self>) {
        self.commit_message_prompt_input.update(cx, |input, cx| {
            input.set_text(DEFAULT_COMMIT_MESSAGE_PROMPT, cx);
        });
        self.persist_commit_message_prompt(
            String::new(),
            text(
                cx,
                "Default prompt template restored.",
                "已還原預設提示詞模板。",
            ),
            cx,
        );
    }
}

fn prompt_save_status(
    result: std::io::Result<bool>,
    success: &'static str,
    language: Language,
) -> Option<SharedString> {
    match result {
        Ok(true) => Some(success.into()),
        Ok(false) => None,
        Err(err) => Some(
            format!(
                "{} {err}",
                language.text(
                    "Could not save the prompt template.",
                    "無法儲存提示詞模板。"
                )
            )
            .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_or_superseded_prompt_writes_do_not_report_success() {
        let writer = PreferenceWriter::default();
        let first = writer.next();
        let last = writer.next();
        let old = writer.persist(first, || panic!("stale save should be skipped"));
        assert!(prompt_save_status(old, "saved", Language::English).is_none());
        let error = writer.persist(last, || Err(std::io::Error::other("storage full")));
        assert_eq!(
            prompt_save_status(error, "saved", Language::English)
                .unwrap()
                .as_ref(),
            "Could not save the prompt template. storage full"
        );
    }
}
