use super::*;
use crate::localization::Language;
use crate::view::commit_profiles::CommitProfileEdit;
use gitcomet_extension_api::{HostedAction, HostedMenuItem};
use gitcomet_state::session::CommitProfile;
use std::path::PathBuf;

impl TitleBarView {
    pub(super) fn commit_profile_button(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> Option<impl IntoElement> {
        let root = self.root_view.upgrade()?;
        let root = root.read(cx);
        let path = root.commit_profile_path()?;
        let profiles = root.commit_profiles(cx);
        let current = profiles.active_for(&path);
        let language = Language::current(cx);
        let label = current
            .map(|profile| profile.label.clone())
            .unwrap_or_else(|| language.text("Git default", "Git 預設身分").to_string());
        let tooltip = current
            .map(|profile| format!("{} · {} <{}>", label, profile.name, profile.email))
            .unwrap_or_else(|| {
                language
                    .text("Choose a commit profile", "選擇提交身分")
                    .to_string()
            });
        let theme = self.theme;
        Some(
            components::Button::new("commit_profile_button", label)
                .unscaled()
                .style(components::ButtonStyle::Transparent)
                .truncate_label()
                .start_slot(svg_icon(
                    "icons/git_commit.svg",
                    theme.colors.foreground.secondary,
                    chrome_scale().px(TITLE_BAR_ICON_SIZE_PX),
                ))
                .end_slot(svg_icon(
                    "icons/chevron_down.svg",
                    theme.colors.foreground.secondary,
                    chrome_scale().px(12.0),
                ))
                .on_click_with_bounds(theme, cx, |this, _, bounds, window, cx| {
                    let _ = this.root_view.update(cx, |root, cx| {
                        root.open_commit_profile_menu(bounds, window, cx);
                    });
                })
                .max_w(px(176.0))
                .block_mouse_except_scroll()
                .debug_selector(|| "commit_profile_button".to_string())
                .gitcomet_tooltip(theme, tooltip.into()),
        )
    }
}

impl GitCometView {
    fn open_commit_profile_menu(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(path) = self.commit_profile_path() else {
            return;
        };
        if self.window_gated {
            return;
        }
        let profiles = self.commit_profiles(cx);
        let selected = profiles.active_for(&path);
        let language = Language::current(cx);
        let mut items = vec![HostedMenuItem::Header(
            language.text("Commit signature", "提交簽名").into(),
        )];
        match selected {
            Some(profile) => {
                items.push(HostedMenuItem::Header(profile.name.clone().into()));
                items.push(HostedMenuItem::Header(profile.email.clone().into()));
            }
            None => {
                items.push(HostedMenuItem::Header(
                    language.text("Git default", "Git 預設身分").into(),
                ));
                items.push(HostedMenuItem::Header(
                    language.text("Reading signature…", "正在讀取簽名…").into(),
                ));
            }
        }
        items.push(HostedMenuItem::Separator);
        let root = cx.weak_entity();
        let handle = window.window_handle();
        let select = |id: Option<String>, label: String, checked: bool| {
            let root = root.clone();
            let path = path.clone();
            let item = HostedMenuItem::action(HostedAction::new(label, move |app| {
                let _ = handle.update(app, |_, _, cx| {
                    let _ = root.update(cx, |view, cx| {
                        if let Err(error) = view.apply_commit_profile_edit(
                            &path,
                            CommitProfileEdit::Select(id.clone()),
                            cx,
                        ) {
                            view.push_toast(components::ToastKind::Error, error, cx);
                        }
                    });
                });
            }));
            if checked {
                item.with_icon("icons/check.svg")
            } else {
                item
            }
        };
        items.push(select(
            None,
            language.text("Git default", "Git 預設身分").to_owned(),
            selected.is_none(),
        ));
        for profile in &profiles.profiles {
            items.push(
                select(
                    Some(profile.id.clone()),
                    profile.label.clone(),
                    selected.is_some_and(|active| active.id == profile.id),
                )
                .with_tooltip(format!("{} <{}>", profile.name, profile.email)),
            );
        }
        let lookup_path = selected.is_none().then(|| path.clone());
        items.push(HostedMenuItem::Separator);
        items.push(HostedMenuItem::action(HostedAction::new(
            language.text("Manage commit profiles…", "管理提交身分…"),
            move |app| {
                let _ = handle.update(app, |_, window, cx| {
                    let _ = root.update(cx, |view, cx| {
                        if view.commit_profile_path().as_ref() == Some(&path) && !view.window_gated
                        {
                            view.open_commit_profile_manager(path.clone(), window, cx);
                        }
                    });
                });
            },
        )));
        let id = crate::view::extension_host::next_dialog_id();
        self.popover_host
            .update(cx, |host, _| host.set_hosted_menu(id, items));
        self.open_popover_for_bounds(
            PopoverKind::Hosted { id, menu: true }.invoked_by("commit_profile_button".into()),
            bounds,
            window,
            cx,
        );
        if let Some(path) = lookup_path {
            let store = self.store.clone();
            let input_path = path.clone();
            let lookup = cx.background_spawn(async move {
                crate::view::commit_profiles::default_signature(&store, &input_path)
            });
            cx.spawn(async move |root, cx| {
                let identity = lookup.await;
                let _ = root.update(cx, |view, cx| {
                    if view.commit_profile_path().as_ref() != Some(&path)
                        || view.commit_profiles(cx).active_for(&path).is_some()
                    {
                        return;
                    }
                    let (name, email) = match identity {
                        Some(identity) => (identity.name, identity.email),
                        None => (
                            language.text("Git default", "Git 預設身分").to_owned(),
                            language
                                .text("No commit identity available", "無法取得提交身分")
                                .to_owned(),
                        ),
                    };
                    view.popover_host.update(cx, |host, cx| {
                        host.update_commit_signature_headers(id, name, email, cx);
                    });
                });
            })
            .detach();
        }
    }

    fn open_commit_profile_manager(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let root = cx.weak_entity();
        let language = Language::current(cx);
        let dialog_id = crate::view::extension_host::next_dialog_id();
        let empty = self.commit_profiles(cx).profiles.is_empty();
        self.open_extension_dialog(
            dialog_id,
            language
                .text("Manage commit profiles", "管理提交身分")
                .into(),
            Box::new(move |window, app| {
                let input = |window: &mut Window, app: &mut App| {
                    app.new(|cx| components::TextInput::new(Default::default(), window, cx))
                };
                let label = input(window, app);
                let name = input(window, app);
                let email = input(window, app);
                if empty {
                    window.focus(&label.read(app).focus_handle(), app);
                }
                app.new(|cx| {
                    cx.observe_global::<crate::view::commit_profiles::SharedCommitProfiles>(
                        |_, cx| cx.notify(),
                    )
                    .detach();
                    ProfileManager {
                        dialog_id,
                        root,
                        path,
                        label,
                        name,
                        email,
                        page: if empty {
                            ManagerPage::Edit(None)
                        } else {
                            ManagerPage::List
                        },
                        error: None,
                    }
                })
                .into()
            }),
            window,
            cx,
        );
    }
}

enum ManagerPage {
    List,
    Edit(Option<CommitProfile>),
    ConfirmRemove(CommitProfile),
}

struct ProfileManager {
    dialog_id: u64,
    root: WeakEntity<GitCometView>,
    path: PathBuf,
    label: Entity<components::TextInput>,
    name: Entity<components::TextInput>,
    email: Entity<components::TextInput>,
    page: ManagerPage,
    error: Option<String>,
}

impl ProfileManager {
    fn edit(
        &mut self,
        profile: Option<&CommitProfile>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        for (input, value) in [
            (&self.label, profile.map(|p| &p.label)),
            (&self.name, profile.map(|p| &p.name)),
            (&self.email, profile.map(|p| &p.email)),
        ] {
            input.update(cx, |field, cx| {
                field.set_text(value.cloned().unwrap_or_default(), cx)
            });
        }
        self.page = ManagerPage::Edit(profile.cloned());
        self.error = None;
        window.focus(&self.label.read(cx).focus_handle(), cx);
        cx.notify();
    }

    fn apply(&mut self, change: CommitProfileEdit, cx: &mut gpui::Context<Self>) {
        let expected = match &self.page {
            ManagerPage::Edit(original) => original.as_ref(),
            ManagerPage::ConfirmRemove(profile) => Some(profile),
            ManagerPage::List => None,
        };
        let result = self.root.update(cx, |view, cx| {
            if let Some(original) = expected
                && !view.commit_profiles(cx).profiles.contains(original)
            {
                return Err(Language::current(cx)
                    .text(
                        "This profile changed. Cancel and reopen it to use its latest details.",
                        "這個身分已變更。請取消並重新開啟，以載入最新資料。",
                    )
                    .to_owned());
            }
            view.apply_commit_profile_edit(&self.path, change, cx)
        });
        match result {
            Ok(Ok(())) => {
                self.page = ManagerPage::List;
                self.error = None;
            }
            Ok(Err(error)) => self.error = Some(error),
            Err(_) => {
                self.error = Some(
                    Language::current(cx)
                        .text("Repository is closed.", "儲存庫已關閉。")
                        .into(),
                )
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut gpui::Context<Self>) {
        let ManagerPage::Edit(original) = &self.page else {
            return;
        };
        let label = self.label.read(cx).text().trim().to_string();
        let name = self.name.read(cx).text().trim().to_string();
        let email = self.email.read(cx).text().trim().to_string();
        if label.is_empty() || name.is_empty() || email.is_empty() {
            self.error = Some(
                Language::current(cx)
                    .text(
                        "Enter a profile label, name, and email address.",
                        "請填寫身分名稱、提交者姓名與電子郵件。",
                    )
                    .into(),
            );
            cx.notify();
            return;
        }
        self.apply(
            CommitProfileEdit::Save {
                id: original.as_ref().map(|profile| profile.id.clone()),
                label,
                name,
                email,
            },
            cx,
        );
    }

    fn back(&mut self, cx: &mut gpui::Context<Self>) {
        self.page = ManagerPage::List;
        self.error = None;
        cx.notify();
    }
}

impl Render for ProfileManager {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let Some(root) = self.root.upgrade() else {
            return div();
        };
        let view = root.read(cx);
        let theme = view.theme;
        let language = Language::current(cx);
        let profiles = view.commit_profiles(cx);
        let container = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                {
                    let _ = this.root.update(cx, |view, cx| {
                        view.close_extension_dialog(this.dialog_id, window, cx)
                    });
                    cx.stop_propagation();
                }
            }));
        let body = match &self.page {
            ManagerPage::List => {
                let mut list = div()
                    .id("commit_profiles_list")
                    .max_h(px(250.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1();
                for (ix, profile) in profiles.profiles.iter().enumerate() {
                    let edit = profile.clone();
                    let remove = profile.clone();
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(profile.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_color(theme.colors.foreground.secondary)
                                            .truncate()
                                            .child(format!("{} <{}>", profile.name, profile.email)),
                                    ),
                            )
                            .child(
                                components::Button::new(
                                    format!("commit_profile_edit_{ix}"),
                                    language.text("Edit", "編輯"),
                                )
                                .on_click(theme, cx, move |this, _, window, cx| {
                                    this.edit(Some(&edit), window, cx)
                                })
                                .debug_selector(move || format!("commit_profile_edit_{ix}")),
                            )
                            .child(
                                components::Button::new(
                                    format!("commit_profile_remove_{ix}"),
                                    language.text("Remove", "移除"),
                                )
                                .style(components::ButtonStyle::Subtle)
                                .on_click(
                                    theme,
                                    cx,
                                    move |this, _, _, cx| {
                                        this.page = ManagerPage::ConfirmRemove(remove.clone());
                                        this.error = None;
                                        cx.notify()
                                    },
                                ),
                            ),
                    );
                }
                container.child(list).child(
                    components::Button::new(
                        "commit_profile_new",
                        language.text("New profile", "新增身分"),
                    )
                    .on_click(theme, cx, |this, _, window, cx| this.edit(None, window, cx))
                    .debug_selector(|| "commit_profile_new".into()),
                )
            }
            ManagerPage::Edit(id) => {
                let fields = [
                    (
                        language.text("Profile label", "身分名稱"),
                        "commit_profile_label",
                        self.label.clone(),
                    ),
                    (
                        language.text("Commit name", "提交者姓名"),
                        "commit_profile_name",
                        self.name.clone(),
                    ),
                    (
                        language.text("Commit email", "提交者電子郵件"),
                        "commit_profile_email",
                        self.email.clone(),
                    ),
                ];
                let mut form = container;
                for (label, selector, input) in fields {
                    form = form.child(
                        div().flex().flex_col().gap_1().child(label).child(
                            div()
                                .debug_selector(move || selector.to_owned())
                                .child(input),
                        ),
                    );
                }
                form.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_1()
                        .child(
                            components::Button::new(
                                "commit_profile_cancel_edit",
                                language.text("Cancel", "取消"),
                            )
                            .on_click(theme, cx, |this, _, _, cx| this.back(cx)),
                        )
                        .child(
                            components::Button::new(
                                "commit_profile_save",
                                if id.is_some() {
                                    language.text("Save", "儲存")
                                } else {
                                    language.text("Save and use", "儲存並使用")
                                },
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, |this, _, _, cx| this.save(cx))
                            .debug_selector(|| "commit_profile_save".into()),
                        ),
                )
            }
            ManagerPage::ConfirmRemove(profile) => {
                let id = profile.id.clone();
                container
                    .child(match language {
                        Language::English => format!(
                            "Remove “{}”? Worktrees using this profile will use the Git default.",
                            profile.label
                        ),
                        Language::TraditionalChinese => format!(
                            "移除「{}」？使用這個身分的工作樹將改用 Git 預設身分。",
                            profile.label
                        ),
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_1()
                            .child(
                                components::Button::new(
                                    "commit_profile_cancel_remove",
                                    language.text("Cancel", "取消"),
                                )
                                .on_click(
                                    theme,
                                    cx,
                                    |this, _, _, cx| this.back(cx),
                                ),
                            )
                            .child(
                                components::Button::new(
                                    "commit_profile_confirm_remove",
                                    language.text("Remove profile", "移除身分"),
                                )
                                .style(components::ButtonStyle::Danger)
                                .on_click(
                                    theme,
                                    cx,
                                    move |this, _, _, cx| {
                                        this.apply(CommitProfileEdit::Remove(id.clone()), cx)
                                    },
                                ),
                            ),
                    )
            }
        };
        body.when_some(self.error.clone(), |body, error| {
            body.child(
                div()
                    .debug_selector(|| "commit_profile_error".into())
                    .text_color(theme.colors.status.danger.foreground)
                    .child(error),
            )
        })
    }
}
