use super::*;
use crate::kit::interaction as controls;
use crate::localization::Language;
use gitcomet_integrations::{
    AuthMethod, GitHubClient, GitLabClient, HttpConfig, OsKeychainStore, RemoteRepository,
    SecretStore as _,
};
use gitcomet_state::session::{
    IntegrationAuthMethod, IntegrationConnection, IntegrationProviderKind, IntegrationSshKeyMode,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CloneUrlProtocol {
    Ssh,
    Https,
}

pub(super) struct CloneRemoteSearchState {
    pub(super) search_input: Entity<components::TextInput>,
    pub(super) connected: Vec<IntegrationConnection>,
    pub(super) selected_connection_id: Option<String>,
    pub(super) protocol: CloneUrlProtocol,
    pub(super) results: Vec<RemoteRepository>,
    pub(super) loading: bool,
    pub(super) error: Option<SharedString>,
    pub(super) search_generation: u64,
    pub(super) _search_task: Option<gpui::Task<()>>,
}

impl CloneRemoteSearchState {
    pub(super) fn new(window: &mut Window, cx: &mut gpui::Context<PopoverHost>) -> Self {
        let search_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "Search GitHub / GitLab repositories...".into(),
                    leading_icon: Some("icons/zoom.svg"),
                    ..Default::default()
                },
                window,
                cx,
            )
        });
        Self {
            search_input,
            connected: Vec::new(),
            selected_connection_id: None,
            protocol: CloneUrlProtocol::Ssh,
            results: Vec::new(),
            loading: false,
            error: None,
            search_generation: 0,
            _search_task: None,
        }
    }

    pub(super) fn has_connected_integrations(&self) -> bool {
        !self.connected.is_empty()
    }

    pub(super) fn refresh_connections_from_session(&mut self) {
        let connected: Vec<IntegrationConnection> = gitcomet_state::session::load()
            .integrations
            .connections
            .into_iter()
            .filter(|c| c.connected)
            .collect();
        let any_custom_ssh = connected
            .iter()
            .any(|c| c.ssh_key_mode == IntegrationSshKeyMode::CustomKey);
        self.protocol = if any_custom_ssh {
            CloneUrlProtocol::Ssh
        } else {
            CloneUrlProtocol::Https
        };
        if let Some(selected) = self.selected_connection_id.as_deref()
            && !connected.iter().any(|c| c.id == selected)
        {
            self.selected_connection_id = None;
        }
        if self.selected_connection_id.is_none() {
            self.selected_connection_id = connected
                .iter()
                .find(|c| c.provider == IntegrationProviderKind::GitHub)
                .map(|c| c.id.clone());
        }
        self.connected = connected;
    }

    pub(super) fn url_for_repo<'a>(&self, repo: &'a RemoteRepository) -> &'a str {
        match self.protocol {
            CloneUrlProtocol::Ssh => &repo.ssh_url,
            CloneUrlProtocol::Https => &repo.https_url,
        }
    }
}

fn to_auth_method(method: Option<IntegrationAuthMethod>) -> AuthMethod {
    match method {
        Some(IntegrationAuthMethod::GitHubDeviceFlow)
        | Some(IntegrationAuthMethod::GitHubOAuthPkce) => AuthMethod::GitHubOAuthPkce,
        Some(IntegrationAuthMethod::GitLabOAuthPkce) => AuthMethod::GitLabOAuthPkce,
        Some(IntegrationAuthMethod::PersonalAccessToken) | None => AuthMethod::PersonalAccessToken,
    }
}

fn fetch_remote_repositories(
    connections: Vec<IntegrationConnection>,
    selected_connection_id: Option<String>,
    query: String,
) -> (Vec<RemoteRepository>, Option<String>) {
    let store = OsKeychainStore::for_current_product();
    let mut repos = Vec::new();
    let mut first_error: Option<String> = None;

    for conn in connections {
        if let Some(ref filter_id) = selected_connection_id
            && &conn.id != filter_id
        {
            continue;
        }
        let token = match store.load_secret(&conn.id) {
            Ok(Some(token)) => token,
            Ok(None) => {
                if first_error.is_none() {
                    first_error = Some(format!(
                        "{}: missing token in OS Keychain. Reconnect in Settings > Integrations.",
                        conn.label
                    ));
                }
                continue;
            }
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(format!("{}: {err}", conn.label));
                }
                continue;
            }
        };

        let http = HttpConfig {
            ca_cert_path: conn.ca_cert_path.clone(),
            ..HttpConfig::default()
        };
        let fetched = match conn.provider {
            IntegrationProviderKind::GitHub => GitHubClient::default_public(&http)
                .and_then(|client| client.search_repositories(&token, &conn.id, &query, 25)),
            IntegrationProviderKind::GitLabSelfManaged => {
                GitLabClient::new(&conn.base_url, &http, false).and_then(|client| {
                    client.search_projects(
                        &token,
                        to_auth_method(conn.auth_method),
                        &conn.id,
                        &query,
                        25,
                    )
                })
            }
        };
        match fetched {
            Ok(mut items) => repos.append(&mut items),
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(format!("{}: {err}", conn.label));
                }
            }
        }
    }

    (repos, first_error)
}

pub(super) fn is_remote_repo_picker_open(kind: Option<&PopoverKind>) -> bool {
    matches!(
        kind,
        Some(PopoverKind::CloneRepo)
            | Some(PopoverKind::Repo {
                kind: RepoPopoverKind::Remote(RemotePopoverKind::AddPrompt),
                ..
            })
    )
}

impl PopoverHost {
    pub(super) fn on_remote_repo_picker_opened(&mut self, cx: &mut gpui::Context<Self>) {
        self.clone_remote_search.refresh_connections_from_session();
        self.clone_remote_search
            .search_input
            .update(cx, |input, cx| {
                input.set_text("", cx);
            });
        self.clone_remote_search.error = None;
        if self.clone_remote_search.has_connected_integrations() {
            self.trigger_clone_remote_search(false, cx);
        } else {
            self.clone_remote_search.results.clear();
            self.clone_remote_search.loading = false;
            self.clone_remote_search._search_task = None;
        }
    }

    pub(super) fn trigger_clone_remote_search(
        &mut self,
        debounce: bool,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.clone_remote_search.has_connected_integrations() {
            return;
        }
        self.clone_remote_search.search_generation =
            self.clone_remote_search.search_generation.wrapping_add(1);
        let generation = self.clone_remote_search.search_generation;
        let connections = self.clone_remote_search.connected.clone();
        let selected_connection_id = self.clone_remote_search.selected_connection_id.clone();
        let query = self
            .clone_remote_search
            .search_input
            .read(cx)
            .text()
            .trim()
            .to_string();

        self.clone_remote_search.loading = true;
        self.clone_remote_search.error = None;
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            if debounce {
                smol::Timer::after(Duration::from_millis(250)).await;
            }
            let (repos, err) = cx
                .background_spawn(async move {
                    fetch_remote_repositories(connections, selected_connection_id, query)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.clone_remote_search.search_generation != generation {
                    return;
                }
                this.clone_remote_search.loading = false;
                this.clone_remote_search.results = repos;
                this.clone_remote_search.error = err.map(SharedString::from);
                cx.notify();
            });
        });
        self.clone_remote_search._search_task = Some(task);
    }

    pub(super) fn select_clone_remote_repository(
        &mut self,
        repo: &RemoteRepository,
        cx: &mut gpui::Context<Self>,
    ) {
        let url = self.clone_remote_search.url_for_repo(repo).to_string();
        match &self.popover {
            Some(PopoverKind::CloneRepo) => {
                self.clone_repo_url_input.update(cx, |input, cx| {
                    input.set_text(url, cx);
                });
            }
            Some(PopoverKind::Repo {
                kind: RepoPopoverKind::Remote(RemotePopoverKind::AddPrompt),
                ..
            }) => {
                self.remote_url_input.update(cx, |input, cx| {
                    input.set_text(url, cx);
                });
            }
            _ => {}
        }
        cx.notify();
    }
}

pub(super) fn panel(this: &mut PopoverHost, cx: &mut gpui::Context<PopoverHost>) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let can_clone = this.can_submit_clone_repo(cx);
    let scaled_px = super::popover_scaled_px_fn(cx);
    let has_integrations = this.clone_remote_search.has_connected_integrations();
    let width_px = if has_integrations { 520.0 } else { 420.0 };

    let mut root = div()
        .flex()
        .flex_col()
        .w(scaled_px(width_px))
        .child(popover_title(
            theme,
            language.text("Clone repository", "複製儲存庫"),
        ))
        .child(super::popover_rule(theme));

    if has_integrations {
        root = root
            .child(remote_search_section(
                this,
                theme,
                language,
                "clone_remote",
                cx,
            ))
            .child(super::popover_rule(theme));
    }

    root.child(input_label(
        theme,
        language.text("Repository URL / Path", "儲存庫網址或路徑"),
    ))
    .child(
        div()
            .px_2()
            .pb_1()
            .w_full()
            .min_w(px(0.0))
            .child(this.clone_repo_url_input.clone()),
    )
    .child(input_label(
        theme,
        language.text("Destination parent folder", "目的地的上層資料夾"),
    ))
    .child(
        div()
            .px_2()
            .pb_1()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(this.clone_repo_parent_dir_input.clone()),
            )
            .child(
                components::Button::new("clone_repo_browse", language.text("Browse", "瀏覽"))
                    .focus_handle(this.clone_repo_browse_focus_handle.clone())
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, |this, _e, window, cx| {
                        cx.stop_propagation();
                        let view = cx.weak_entity();
                        let directory = crate::view::path_prompt::existing_folder(
                            this.clone_repo_parent_dir_input.read(cx).text(),
                            None,
                        );
                        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                            files: false,
                            directories: true,
                            multiple: false,
                            prompt: Some(
                                Language::current(cx)
                                    .text("Clone into folder", "複製到資料夾")
                                    .into(),
                            ),
                            directory,
                        });

                        window
                            .spawn(cx, async move |cx| {
                                let result = rx.await;
                                let paths = match result {
                                    Ok(Ok(Some(paths))) => paths,
                                    Ok(Ok(None)) => return,
                                    Ok(Err(_)) | Err(_) => return,
                                };
                                let Some(path) = paths.into_iter().next() else {
                                    return;
                                };
                                let _ = view.update(cx, |this, cx| {
                                    this.clone_repo_parent_dir_input.update(cx, |input, cx| {
                                        input.set_text(path.display().to_string(), cx);
                                    });
                                    cx.notify();
                                });
                            })
                            .detach();
                    }),
            ),
    )
    .child(super::popover_rule(theme))
    .child(
        super::prompt_footer_row()
            .child(
                cancel_button_labeled(
                    "clone_repo_cancel",
                    "clone_repo_cancel_hint",
                    language.text("Cancel", "取消"),
                    theme,
                )
                .focus_handle(this.clone_repo_focus.cancel.clone())
                .on_click(theme, cx, |this, _e, window, cx| {
                    this.dismiss_prompt_popover(window, cx);
                }),
            )
            .child(
                components::Button::new("clone_repo_go", language.text("Clone", "複製"))
                    .focus_handle(this.clone_repo_focus.submit.clone())
                    .separated_end_slot(super::hotkey_hint(theme, "clone_repo_go_hint", "Enter"))
                    .style(components::ButtonStyle::Filled)
                    .disabled(!can_clone)
                    .on_click(theme, cx, |this, _e, _w, cx| {
                        this.submit_clone_repo(cx);
                    }),
            ),
    )
}

pub(super) fn remote_search_section(
    this: &PopoverHost,
    theme: AppTheme,
    language: Language,
    id_prefix: &'static str,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let state = &this.clone_remote_search;
    let is_ssh = state.protocol == CloneUrlProtocol::Ssh;

    let mut provider_row = div().flex().flex_wrap().items_center().gap_1().child(
        components::Button::new(
            SharedString::from(format!("{id_prefix}_filter_all")),
            language.text("All", "全部"),
        )
        .style(if state.selected_connection_id.is_none() {
            components::ButtonStyle::Filled
        } else {
            components::ButtonStyle::Outlined
        })
        .on_click(theme, cx, |this, _e, _w, cx| {
            this.clone_remote_search.selected_connection_id = None;
            this.trigger_clone_remote_search(false, cx);
        }),
    );

    for conn in &state.connected {
        let selected = state.selected_connection_id.as_deref() == Some(conn.id.as_str());
        let cid = conn.id.clone();
        let btn_id = SharedString::from(format!("{id_prefix}_filter_{}", conn.id));
        provider_row = provider_row.child(
            components::Button::new(btn_id, conn.label.clone())
                .style(if selected {
                    components::ButtonStyle::Filled
                } else {
                    components::ButtonStyle::Outlined
                })
                .on_click(theme, cx, move |this, _e, _w, cx| {
                    this.clone_remote_search.selected_connection_id = Some(cid.clone());
                    this.trigger_clone_remote_search(false, cx);
                }),
        );
    }

    let protocol_toggle = div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            components::Button::new(SharedString::from(format!("{id_prefix}_proto_ssh")), "SSH")
                .style(if is_ssh {
                    components::ButtonStyle::Filled
                } else {
                    components::ButtonStyle::Outlined
                })
                .on_click(theme, cx, |this, _e, _w, cx| {
                    this.clone_remote_search.protocol = CloneUrlProtocol::Ssh;
                    cx.notify();
                }),
        )
        .child(
            components::Button::new(
                SharedString::from(format!("{id_prefix}_proto_https")),
                "HTTPS",
            )
            .style(if !is_ssh {
                components::ButtonStyle::Filled
            } else {
                components::ButtonStyle::Outlined
            })
            .on_click(theme, cx, |this, _e, _w, cx| {
                this.clone_remote_search.protocol = CloneUrlProtocol::Https;
                cx.notify();
            }),
        );

    let results_list_id = format!("{id_prefix}_results_list");
    let mut results_box = div()
        .id(SharedString::from(results_list_id.clone()))
        .debug_selector({
            let results_list_id = results_list_id.clone();
            move || results_list_id.clone()
        })
        .max_h(px(176.0))
        .overflow_y_scroll()
        .rounded(px(theme.radii.row))
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .bg(theme.colors.surface.panel)
        .flex()
        .flex_col();

    if state.loading {
        results_box = results_box.child(
            div()
                .px_2()
                .py_2()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("Searching repositories...", "正在搜尋遠端儲存庫...")),
        );
    } else if state.results.is_empty() {
        results_box = results_box.child(
            div()
                .px_2()
                .py_2()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text(
                    "No matching remote repositories found.",
                    "找不到符合條件的遠端儲存庫。",
                )),
        );
    } else {
        for (idx, repo) in state.results.iter().enumerate() {
            let repo_clone = repo.clone();
            let row_id_str = format!("{id_prefix}_repo_row_{idx}");
            let row_id = SharedString::from(row_id_str.clone());
            let visibility = if repo.private {
                language.text("Private", "私有")
            } else {
                language.text("Public", "公開")
            };
            results_box = results_box.child(
                div()
                    .id(row_id)
                    .debug_selector(move || row_id_str.clone())
                    .px_2()
                    .py_1p5()
                    .control_interaction(
                        controls::InteractionStyle::new(theme),
                        controls::InteractionState::default(),
                    )
                    .when(idx > 0, |d| {
                        d.border_t_1().border_color(theme.colors.stroke.subtle)
                    })
                    .on_activate(
                        false,
                        controls::ControlActivation::Action,
                        cx.listener(move |this, _e: &ClickEvent, _w, cx| {
                            this.select_clone_remote_repository(&repo_clone, cx);
                        }),
                    )
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(theme.ui_text(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.colors.foreground.primary)
                                    .truncate()
                                    .child(repo.full_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(theme.ui_text(10.0))
                                    .text_color(theme.colors.foreground.secondary)
                                    .child(format!("{} • {}", repo.host, visibility)),
                            ),
                    )
                    .when_some(
                        repo.description.as_ref().filter(|d| !d.trim().is_empty()),
                        |d, desc| {
                            d.child(
                                div()
                                    .text_size(theme.ui_text(11.0))
                                    .text_color(theme.colors.foreground.secondary)
                                    .truncate()
                                    .child(desc.clone()),
                            )
                        },
                    ),
            );
        }
    }

    div()
        .px_2()
        .py_1p5()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(theme.ui_text(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.colors.foreground.secondary)
                        .child(language.text("Remote repositories", "遠端儲存庫")),
                )
                .child(protocol_toggle),
        )
        .child(provider_row)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(state.search_input.clone()),
                )
                .child(
                    components::Button::new(
                        SharedString::from(format!("{id_prefix}_search_refresh")),
                        language.text("Search", "搜尋"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, |this, _e, _w, cx| {
                        this.trigger_clone_remote_search(false, cx);
                    }),
                ),
        )
        .when_some(state.error.clone(), |d, err| {
            d.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.status.danger.foreground)
                    .child(err),
            )
        })
        .child(results_box)
}
