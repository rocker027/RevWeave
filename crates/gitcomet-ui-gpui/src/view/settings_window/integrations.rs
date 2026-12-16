//! Settings → Integrations page (GitHub + GitLab Self-Managed).
//!
//! Renders a GitKraken-inspired two-column layout: provider/instance list on
//! the left and account connection + SSH key management on the right.

use super::*;
use gitcomet_integrations::{
    AuthMethod, DEFAULT_GITHUB_DEVICE_SCOPE, DEFAULT_GITLAB_OAUTH_SCOPE, GitHubClient,
    GitLabClient, HttpConfig, IntegrationError, OsKeychainStore, SecretStore as _, SecretToken,
    default_github_client_id, default_ssh_directory, extract_ssh_host, generate_ed25519_keypair,
    normalize_base_url, read_and_validate_public_key, validate_private_key_file,
};
use gitcomet_state::session::{
    DEFAULT_GITHUB_CONNECTION_ID, IntegrationAuthMethod, IntegrationChange, IntegrationConnection,
    IntegrationProviderKind, IntegrationSshKeyMode,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GitHubLoginTab {
    DeviceFlow,
    PersonalAccessToken,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GitLabLoginTab {
    PersonalAccessToken,
    OAuthPkce,
}

#[derive(Clone, Debug)]
struct IntegrationStatusBanner {
    is_error: bool,
    message: SharedString,
}

struct ActiveDeviceFlow {
    connection_id: String,
    user_code: String,
    verification_uri: String,
    _task: gpui::Task<()>,
}

struct ActivePkceFlow {
    connection_id: String,
    authorization_url: String,
    cancel: Arc<AtomicBool>,
    _task: gpui::Task<()>,
}

impl Drop for ActivePkceFlow {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

pub(super) struct IntegrationsSettingsState {
    connections: Vec<IntegrationConnection>,
    selected_id: String,
    adding_gitlab: bool,
    github_login_tab: GitHubLoginTab,
    gitlab_login_tab: GitLabLoginTab,
    github_client_id_input: Entity<components::TextInput>,
    pat_input: Entity<components::TextInput>,
    gitlab_host_input: Entity<components::TextInput>,
    gitlab_label_input: Entity<components::TextInput>,
    gitlab_ssh_port_input: Entity<components::TextInput>,
    gitlab_ca_cert_input: Entity<components::TextInput>,
    gitlab_oauth_client_id_input: Entity<components::TextInput>,
    ssh_key_title_input: Entity<components::TextInput>,
    ssh_key_passphrase_input: Entity<components::TextInput>,
    device_flow: Option<ActiveDeviceFlow>,
    pkce_flow: Option<ActivePkceFlow>,
    op_generation: u64,
    busy_connection_id: Option<String>,
    busy_message: Option<SharedString>,
    status: Option<IntegrationStatusBanner>,
}

impl IntegrationsSettingsState {
    pub(super) fn new(window: &mut Window, cx: &mut gpui::Context<SettingsWindowView>) -> Self {
        let mut connections = session::load().integrations.connections;
        ensure_default_github_entry(&mut connections);

        let initial_github_client_id = connections
            .iter()
            .find(|c| c.id == DEFAULT_GITHUB_CONNECTION_ID)
            .and_then(|c| c.oauth_client_id.clone())
            .or_else(default_github_client_id)
            .unwrap_or_default();

        let github_client_id_input =
            cx.new(|cx| {
                let mut input = components::TextInput::new(
                    components::TextInputOptions {
                        placeholder:
                            "GitHub OAuth App Client ID (or set REVWEAVE_GITHUB_OAUTH_CLIENT_ID)"
                                .into(),
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                input.set_text(initial_github_client_id, cx);
                input
            });

        let pat_input = cx.new(|cx| {
            let mut input = components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "Paste Personal Access Token...".into(),
                    ..Default::default()
                },
                window,
                cx,
            );
            input.set_masked(true, cx);
            input
        });

        let gitlab_host_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "https://gitlab.company.com".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let gitlab_label_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "(optional) Display name".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let gitlab_ssh_port_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "(optional) 22".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let gitlab_ca_cert_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "(optional) /path/to/company-ca.pem".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let gitlab_oauth_client_id_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "GitLab OAuth Application ID".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let ssh_key_title_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "(optional) Enter a title for your key".into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });

        let ssh_key_passphrase_input = cx.new(|cx| {
            let mut input = components::TextInput::new(
                components::TextInputOptions {
                    placeholder: "(optional) SSH key passphrase".into(),
                    ..Default::default()
                },
                window,
                cx,
            );
            input.set_masked(true, cx);
            input
        });

        Self {
            connections,
            selected_id: DEFAULT_GITHUB_CONNECTION_ID.to_string(),
            adding_gitlab: false,
            github_login_tab: GitHubLoginTab::DeviceFlow,
            gitlab_login_tab: GitLabLoginTab::PersonalAccessToken,
            github_client_id_input,
            pat_input,
            gitlab_host_input,
            gitlab_label_input,
            gitlab_ssh_port_input,
            gitlab_ca_cert_input,
            gitlab_oauth_client_id_input,
            ssh_key_title_input,
            ssh_key_passphrase_input,
            device_flow: None,
            pkce_flow: None,
            op_generation: 0,
            busy_connection_id: None,
            busy_message: None,
            status: None,
        }
    }

    fn selected_connection(&self) -> Option<&IntegrationConnection> {
        self.connections.iter().find(|c| c.id == self.selected_id)
    }

    fn replace_connections(&mut self, mut connections: Vec<IntegrationConnection>) {
        ensure_default_github_entry(&mut connections);
        self.connections = connections;
    }

    fn begin_operation(&mut self, conn_id: &str, message: SharedString) -> u64 {
        self.op_generation = self.op_generation.wrapping_add(1);
        self.busy_connection_id = Some(conn_id.to_string());
        self.busy_message = Some(message);
        self.status = None;
        self.op_generation
    }

    fn finish_operation(&mut self, generation: u64) -> bool {
        if self.op_generation == generation {
            self.busy_connection_id = None;
            self.busy_message = None;
            true
        } else {
            false
        }
    }

    fn upsert_local(&mut self, conn: IntegrationConnection) {
        if let Some(slot) = self.connections.iter_mut().find(|c| c.id == conn.id) {
            *slot = conn;
        } else {
            self.connections.push(conn);
        }
        ensure_default_github_entry(&mut self.connections);
    }
}

fn ensure_default_github_entry(connections: &mut Vec<IntegrationConnection>) {
    if !connections
        .iter()
        .any(|c| c.id == DEFAULT_GITHUB_CONNECTION_ID)
    {
        connections.insert(0, IntegrationConnection::default_github());
    }
}

fn to_integration_auth_method(method: Option<IntegrationAuthMethod>) -> AuthMethod {
    match method {
        Some(IntegrationAuthMethod::GitHubDeviceFlow) => AuthMethod::GitHubDeviceFlow,
        Some(IntegrationAuthMethod::GitLabOAuthPkce) => AuthMethod::GitLabOAuthPkce,
        Some(IntegrationAuthMethod::PersonalAccessToken) | None => AuthMethod::PersonalAccessToken,
    }
}

fn http_config_for(conn: &IntegrationConnection) -> HttpConfig {
    HttpConfig {
        ca_cert_path: conn.ca_cert_path.clone(),
        ..HttpConfig::default()
    }
}

fn default_key_title(conn: &IntegrationConnection) -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "desktop".to_string());
    format!("RevWeave ({} - {host})", conn.label)
}

fn key_stem_for_connection(conn: &IntegrationConnection) -> String {
    let host_part: String = conn
        .ssh_host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("revweave_{host_part}_ed25519")
}

fn parse_optional_port(raw: &str) -> Result<Option<u16>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let port: u16 = trimmed
        .parse()
        .map_err(|_| "SSH port must be a number between 1 and 65535.".to_string())?;
    if port == 0 {
        return Err("SSH port must be between 1 and 65535.".to_string());
    }
    Ok(Some(port))
}

fn sanitize_error_for_ui(err: &IntegrationError, lang: Language) -> SharedString {
    match err {
        IntegrationError::Unauthorized => lang
            .text(
                "Authentication failed. Verify your token and try again.",
                "驗證失敗，請確認 Token 是否正確或已過期。",
            )
            .into(),
        IntegrationError::Forbidden => lang
            .text(
                "Permission denied. Ensure the token grants repository and SSH key scopes.",
                "權限不足，請確認 Token 包含儲存庫與 SSH 金鑰權限。",
            )
            .into(),
        IntegrationError::DeviceFlowExpired => lang
            .text(
                "Authorization timed out. Start sign-in again.",
                "授權逾時，請重新發起登入。",
            )
            .into(),
        IntegrationError::DeviceFlowAccessDenied => lang
            .text("Authorization was cancelled.", "已取消授權。")
            .into(),
        IntegrationError::OAuthStateMismatch => lang
            .text(
                "OAuth callback state mismatch; sign-in rejected for safety.",
                "OAuth 回呼 state 不符，已基於安全拒絕此次登入。",
            )
            .into(),
        other => other.to_string().into(),
    }
}

impl SettingsWindowView {
    pub(super) fn integrations_card(
        &mut self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<gpui::Div> {
        let lang = Language::current(cx);
        let left_list = self.integrations_provider_list(theme, cx);
        let right_detail = if self.integrations.adding_gitlab {
            self.integrations_add_gitlab_form(theme, cx)
        } else if let Some(conn) = self.integrations.selected_connection().cloned() {
            self.integrations_detail_pane(&conn, theme, cx)
        } else {
            div()
                .flex_1()
                .p_3()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(lang.text("Select an integration.", "請選擇整合服務。"))
        };

        self.card(
            "settings_window_integrations_card",
            text(cx, "Integrations", "整合服務"),
            theme,
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .gap_3()
                .px_2()
                .pb_2()
                .child(left_list)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .pl_3()
                        .border_l_1()
                        .border_color(theme.colors.stroke.subtle)
                        .child(right_detail),
                ),
        )
    }

    fn integrations_provider_list(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let mut list = div().w(px(196.0)).flex_none().flex().flex_col().gap_1();

        for conn in &self.integrations.connections {
            let is_selected =
                !self.integrations.adding_gitlab && self.integrations.selected_id == conn.id;
            let conn_id = conn.id.clone();
            let subtitle = match conn.provider {
                IntegrationProviderKind::GitHub => conn
                    .username
                    .as_deref()
                    .map(|u| format!("@{u}"))
                    .unwrap_or_else(|| "github.com".to_string()),
                IntegrationProviderKind::GitLabSelfManaged => conn.ssh_host.clone(),
            };
            let connected = conn.connected;
            let row_id_str = format!("settings_integrations_provider_{}", conn.id);
            let row_id = SharedString::from(row_id_str.clone());

            list = list.child(
                div()
                    .id(row_id)
                    .debug_selector(move || row_id_str.clone())
                    .px_2()
                    .py_1p5()
                    .rounded(px(theme.radii.row))
                    .cursor_pointer()
                    .when(is_selected, |d| d.bg(theme.colors.surface.raised))
                    .hover_style(|s| s.bg(theme.colors.surface.raised))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.select_integration_connection(&conn_id, cx);
                    }))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme.ui_text(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.colors.foreground.primary)
                                    .truncate()
                                    .child(conn.label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(theme.ui_text(11.0))
                                    .text_color(theme.colors.foreground.secondary)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .when(connected, |d| {
                        d.child(
                            div().w(px(8.0)).h(px(8.0)).rounded_full().bg(theme
                                .colors
                                .status
                                .success
                                .foreground),
                        )
                    }),
            );
        }

        list.child(
            div().pt_2().child(
                components::Button::new(
                    "settings_integrations_add_gitlab",
                    text(cx, "+ GitLab Self-Managed", "+ 新增 GitLab 自架"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, |this, _e, _w, cx| {
                    this.open_add_gitlab_form(cx);
                }),
            ),
        )
    }

    fn integrations_add_gitlab_form(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let label = |s: &'static str| {
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(s)
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_size(theme.ui_text(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text(cx, "Add GitLab Self-Managed", "新增 GitLab 自架主機")),
            )
            .child(label(text(cx, "Instance URL (HTTPS)", "主機網址（HTTPS）")))
            .child(self.integrations.gitlab_host_input.clone())
            .child(label(text(
                cx,
                "Display name (optional)",
                "顯示名稱（選填）",
            )))
            .child(self.integrations.gitlab_label_input.clone())
            .child(label(text(
                cx,
                "SSH port (optional, default 22)",
                "SSH 連接埠（選填，預設 22）",
            )))
            .child(self.integrations.gitlab_ssh_port_input.clone())
            .child(label(text(
                cx,
                "Custom CA certificate PEM (optional, for internal CAs)",
                "自訂 CA 憑證 PEM（選填，適用內網憑證）",
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(self.integrations.gitlab_ca_cert_input.clone()),
                    )
                    .child(
                        components::Button::new(
                            "settings_integrations_gitlab_ca_browse",
                            text(cx, "Browse", "瀏覽"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, |this, _e, window, cx| {
                            this.browse_gitlab_ca_cert(window, cx);
                        }),
                    ),
            )
            .child(
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        components::Button::new(
                            "settings_integrations_gitlab_save",
                            text(cx, "Add instance", "新增主機"),
                        )
                        .style(components::ButtonStyle::Filled)
                        .on_click(theme, cx, |this, _e, _w, cx| {
                            this.submit_add_gitlab_instance(cx);
                        }),
                    )
                    .child(
                        components::Button::new(
                            "settings_integrations_gitlab_cancel",
                            text(cx, "Cancel", "取消"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, |this, _e, _w, cx| {
                            this.integrations.adding_gitlab = false;
                            this.integrations.status = None;
                            cx.notify();
                        }),
                    ),
            )
            .when_some(self.integrations.status.clone(), |d, banner| {
                d.child(self.integrations_status_banner(&banner, theme))
            })
    }

    fn integrations_detail_pane(
        &self,
        conn: &IntegrationConnection,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let mut pane = div().flex().flex_col().gap_3();

        // Header row
        let mut header = div().flex().items_center().justify_between().gap_2().child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(theme.ui_text(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(conn.label.clone()),
                )
                .child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(match conn.ssh_port {
                            Some(port) => {
                                format!("{}  •  SSH {}:{}", conn.base_url, conn.ssh_host, port)
                            }
                            None => format!("{}  •  SSH {}", conn.base_url, conn.ssh_host),
                        }),
                ),
        );
        if conn.provider == IntegrationProviderKind::GitLabSelfManaged {
            let remove_id = conn.id.clone();
            header = header.child(
                components::Button::new(
                    "settings_integrations_remove_instance",
                    text(cx, "Remove", "移除主機"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, move |this, _e, _w, cx| {
                    this.remove_integration_connection(remove_id.clone(), cx);
                }),
            );
        }
        pane = pane.child(header);

        // Connection status or sign-in section
        if conn.connected {
            pane = pane.child(self.integrations_connected_card(conn, theme, cx));
        } else {
            pane = pane.child(self.integrations_login_section(conn, theme, cx));
        }

        // SSH Key section (mirrors GitKraken's Integrations SSH panel)
        pane = pane.child(self.integrations_ssh_section(conn, theme, cx));

        if self.integrations.busy_connection_id.as_deref() == Some(conn.id.as_str())
            && let Some(busy) = self.integrations.busy_message.clone()
        {
            pane = pane.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded(px(theme.radii.row))
                    .bg(theme.colors.surface.raised)
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(busy),
            );
        }

        if let Some(banner) = self.integrations.status.clone() {
            pane = pane.child(self.integrations_status_banner(&banner, theme));
        }

        pane
    }

    fn integrations_connected_card(
        &self,
        conn: &IntegrationConnection,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let display = conn
            .display_name
            .clone()
            .or_else(|| conn.username.clone())
            .unwrap_or_else(|| conn.label.clone());
        let username = conn
            .username
            .as_deref()
            .map(|u| format!("@{u}"))
            .unwrap_or_default();
        let initial = display
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        let disconnect_id = conn.id.clone();

        div()
            .p_2p5()
            .rounded(px(theme.radii.panel))
            .border_1()
            .border_color(theme.colors.stroke.default)
            .bg(theme.colors.surface.panel)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(theme.radii.row))
                            .bg(theme.colors.surface.raised)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(theme.ui_text(14.0))
                            .font_weight(FontWeight::BOLD)
                            .child(initial),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme.ui_text(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(display),
                            )
                            .when(!username.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(theme.ui_text(11.0))
                                        .text_color(theme.colors.foreground.secondary)
                                        .child(username),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded(px(theme.radii.row))
                            .bg(theme.colors.status.success.background)
                            .border_1()
                            .border_color(theme.colors.status.success.border)
                            .text_size(theme.ui_text(11.0))
                            .text_color(theme.colors.status.success.foreground)
                            .child(text(cx, "Connected", "已連線")),
                    )
                    .child(
                        components::Button::new(
                            "settings_integrations_disconnect",
                            text(cx, "Disconnect", "中斷連線"),
                        )
                        .style(components::ButtonStyle::Danger)
                        .on_click(theme, cx, move |this, _e, _w, cx| {
                            this.disconnect_integration(disconnect_id.clone(), cx);
                        }),
                    ),
            )
    }

    fn integrations_login_section(
        &self,
        conn: &IntegrationConnection,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let mut box_div = div()
            .p_2p5()
            .rounded(px(theme.radii.panel))
            .border_1()
            .border_color(theme.colors.stroke.subtle)
            .bg(theme.colors.surface.panel)
            .flex()
            .flex_col()
            .gap_2();

        match conn.provider {
            IntegrationProviderKind::GitHub => {
                let is_device = self.integrations.github_login_tab == GitHubLoginTab::DeviceFlow;
                box_div = box_div.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            components::Button::new(
                                "settings_integrations_gh_tab_device",
                                text(cx, "OAuth Device Flow", "OAuth 裝置驗證"),
                            )
                            .style(if is_device {
                                components::ButtonStyle::Filled
                            } else {
                                components::ButtonStyle::Outlined
                            })
                            .on_click(theme, cx, |this, _e, _w, cx| {
                                this.integrations.github_login_tab = GitHubLoginTab::DeviceFlow;
                                cx.notify();
                            }),
                        )
                        .child(
                            components::Button::new(
                                "settings_integrations_gh_tab_pat",
                                text(cx, "Personal Access Token", "個人存取權杖 (PAT)"),
                            )
                            .style(if !is_device {
                                components::ButtonStyle::Filled
                            } else {
                                components::ButtonStyle::Outlined
                            })
                            .on_click(theme, cx, |this, _e, _w, cx| {
                                this.integrations.github_login_tab =
                                    GitHubLoginTab::PersonalAccessToken;
                                cx.notify();
                            }),
                        ),
                );

                if is_device {
                    if let Some(active) = self
                        .integrations
                        .device_flow
                        .as_ref()
                        .filter(|f| f.connection_id == conn.id)
                    {
                        let user_code = active.user_code.clone();
                        let copy_code = user_code.clone();
                        let verify_url = active.verification_uri.clone();
                        box_div = box_div
                            .child(
                                div()
                                    .text_size(theme.ui_text(12.0))
                                    .text_color(theme.colors.foreground.secondary)
                                    .child(text(
                                        cx,
                                        "Enter this code on GitHub to finish connecting:",
                                        "請在 GitHub 網頁輸入以下驗證碼以完成連線：",
                                    )),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(theme.radii.row))
                                    .bg(theme.colors.surface.raised)
                                    .text_size(theme.ui_text(18.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(user_code),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        components::Button::new(
                                            "settings_integrations_gh_copy_code",
                                            text(cx, "Copy code", "複製驗證碼"),
                                        )
                                        .style(components::ButtonStyle::Outlined)
                                        .on_click(
                                            theme,
                                            cx,
                                            move |_this, _e, _w, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(
                                                        copy_code.clone(),
                                                    ),
                                                );
                                            },
                                        ),
                                    )
                                    .child(
                                        components::Button::new(
                                            "settings_integrations_gh_open_browser",
                                            text(cx, "Open GitHub", "開啟 GitHub"),
                                        )
                                        .style(components::ButtonStyle::Filled)
                                        .on_click(
                                            theme,
                                            cx,
                                            move |_this, _e, _w, cx| {
                                                crate::view::platform_open::open_url_later(
                                                    &verify_url,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    .child(
                                        components::Button::new(
                                            "settings_integrations_gh_cancel_device",
                                            text(cx, "Cancel", "取消"),
                                        )
                                        .style(components::ButtonStyle::Outlined)
                                        .on_click(
                                            theme,
                                            cx,
                                            |this, _e, _w, cx| {
                                                this.integrations.device_flow = None;
                                                this.integrations.busy_connection_id = None;
                                                this.integrations.busy_message = None;
                                                cx.notify();
                                            },
                                        ),
                                    ),
                            );
                    } else {
                        let conn_id = conn.id.clone();
                        box_div = box_div
                            .child(
                                div()
                                    .text_size(theme.ui_text(12.0))
                                    .text_color(theme.colors.foreground.secondary)
                                    .child(text(
                                        cx,
                                        "GitHub OAuth App Client ID (with Device Flow enabled):",
                                        "GitHub OAuth App Client ID（須啟用 Device Flow）：",
                                    )),
                            )
                            .child(self.integrations.github_client_id_input.clone())
                            .child(
                                components::Button::new(
                                    "settings_integrations_gh_start_device",
                                    text(cx, "Connect with GitHub", "以 GitHub 裝置驗證連線"),
                                )
                                .style(components::ButtonStyle::Filled)
                                .on_click(
                                    theme,
                                    cx,
                                    move |this, _e, _w, cx| {
                                        this.start_github_device_flow(conn_id.clone(), cx);
                                    },
                                ),
                            );
                    }
                } else {
                    let conn_id = conn.id.clone();
                    box_div = box_div
                        .child(
                            div()
                                .text_size(theme.ui_text(12.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(text(
                                    cx,
                                    "Recommended scopes: repo, read:user, admin:public_key. Stored in OS Keychain.",
                                    "建議權限：repo、read:user、admin:public_key。權杖僅存入系統鑰匙圈。",
                                )),
                        )
                        .child(self.integrations.pat_input.clone())
                        .child(
                            components::Button::new(
                                "settings_integrations_gh_connect_pat",
                                text(cx, "Connect with Token", "以權杖連線"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                this.connect_with_pat(conn_id.clone(), cx);
                            }),
                        );
                }
            }
            IntegrationProviderKind::GitLabSelfManaged => {
                let is_pat =
                    self.integrations.gitlab_login_tab == GitLabLoginTab::PersonalAccessToken;
                box_div = box_div.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            components::Button::new(
                                "settings_integrations_gl_tab_pat",
                                text(cx, "Personal Access Token", "個人存取權杖 (PAT)"),
                            )
                            .style(if is_pat {
                                components::ButtonStyle::Filled
                            } else {
                                components::ButtonStyle::Outlined
                            })
                            .on_click(theme, cx, |this, _e, _w, cx| {
                                this.integrations.gitlab_login_tab =
                                    GitLabLoginTab::PersonalAccessToken;
                                cx.notify();
                            }),
                        )
                        .child(
                            components::Button::new(
                                "settings_integrations_gl_tab_pkce",
                                text(cx, "OAuth 2.0 PKCE", "OAuth 2.0 PKCE"),
                            )
                            .style(if !is_pat {
                                components::ButtonStyle::Filled
                            } else {
                                components::ButtonStyle::Outlined
                            })
                            .on_click(theme, cx, |this, _e, _w, cx| {
                                this.integrations.gitlab_login_tab = GitLabLoginTab::OAuthPkce;
                                cx.notify();
                            }),
                        ),
                );

                if is_pat {
                    let conn_id = conn.id.clone();
                    box_div = box_div
                        .child(
                            div()
                                .text_size(theme.ui_text(12.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(text(
                                    cx,
                                    "Create a GitLab Personal Access Token with `api` or `read_user` + `write_repository` scope.",
                                    "請在自架 GitLab 建立具 `api`（或 `read_user`＋SSH 金鑰權限）的 PAT，僅存入系統鑰匙圈。",
                                )),
                        )
                        .child(self.integrations.pat_input.clone())
                        .child(
                            components::Button::new(
                                "settings_integrations_gl_connect_pat",
                                text(cx, "Connect with Token", "以權杖連線"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                this.connect_with_pat(conn_id.clone(), cx);
                            }),
                        );
                } else if let Some(active) = self
                    .integrations
                    .pkce_flow
                    .as_ref()
                    .filter(|f| f.connection_id == conn.id)
                {
                    let auth_url = active.authorization_url.clone();
                    box_div = box_div
                        .child(
                            div()
                                .text_size(theme.ui_text(12.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(text(
                                    cx,
                                    "Waiting for browser authorization callback on 127.0.0.1...",
                                    "正在等待瀏覽器回呼本機 127.0.0.1 完成授權...",
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    components::Button::new(
                                        "settings_integrations_gl_reopen_pkce",
                                        text(cx, "Open browser again", "重新開啟瀏覽器"),
                                    )
                                    .style(components::ButtonStyle::Filled)
                                    .on_click(
                                        theme,
                                        cx,
                                        move |_this, _e, _w, cx| {
                                            crate::view::platform_open::open_url_later(
                                                &auth_url, cx,
                                            );
                                        },
                                    ),
                                )
                                .child(
                                    components::Button::new(
                                        "settings_integrations_gl_cancel_pkce",
                                        text(cx, "Cancel", "取消"),
                                    )
                                    .style(components::ButtonStyle::Outlined)
                                    .on_click(
                                        theme,
                                        cx,
                                        |this, _e, _w, cx| {
                                            this.integrations.pkce_flow = None;
                                            this.integrations.busy_connection_id = None;
                                            this.integrations.busy_message = None;
                                            cx.notify();
                                        },
                                    ),
                                ),
                        );
                } else {
                    let conn_id = conn.id.clone();
                    box_div = box_div
                        .child(
                            div()
                                .text_size(theme.ui_text(12.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(text(
                                    cx,
                                    "Register a non-confidential GitLab OAuth Application with PKCE enabled.",
                                    "請輸入自架 GitLab 非機密（PKCE）OAuth Application ID。",
                                )),
                        )
                        .child(self.integrations.gitlab_oauth_client_id_input.clone())
                        .child(
                            components::Button::new(
                                "settings_integrations_gl_start_pkce",
                                text(cx, "Sign in via Browser", "開啟瀏覽器登入"),
                            )
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                this.start_gitlab_pkce_flow(conn_id.clone(), cx);
                            }),
                        );
                }
            }
        }

        box_div
    }

    fn integrations_ssh_section(
        &self,
        conn: &IntegrationConnection,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let lang = Language::current(cx);
        let provider_name = match conn.provider {
            IntegrationProviderKind::GitHub => "GitHub",
            IntegrationProviderKind::GitLabSelfManaged => "GitLab",
        };
        let has_custom_key = conn.ssh_key_mode == IntegrationSshKeyMode::CustomKey
            && conn.ssh_private_key_path.is_some();

        let status_line = if has_custom_key {
            let priv_str = conn
                .ssh_private_key_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            format!(
                "{} {}",
                lang.text(
                    "Active SSH key (auto-applied to Git):",
                    "已套用 SSH 金鑰（自動用於 Git）："
                ),
                priv_str
            )
        } else {
            lang.text(
                "No SSH key configured. Using your system default SSH settings.",
                "尚未指定 SSH 金鑰，目前沿用系統預設 SSH 設定。",
            )
            .to_string()
        };

        let gen_label = if conn.connected {
            if lang == Language::TraditionalChinese {
                format!("產生 SSH 金鑰並上傳至 {provider_name}")
            } else {
                format!("Generate SSH key and add to {provider_name}")
            }
        } else if lang == Language::TraditionalChinese {
            "僅於本機產生 Ed25519 SSH 金鑰".to_string()
        } else {
            "Generate local Ed25519 SSH key".to_string()
        };

        let gen_id = conn.id.clone();
        let priv_browse_id = conn.id.clone();
        let pub_browse_id = conn.id.clone();
        let reset_id = conn.id.clone();

        div()
            .p_2p5()
            .rounded(px(theme.radii.panel))
            .border_1()
            .border_color(theme.colors.stroke.subtle)
            .bg(theme.colors.surface.panel)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.ui_text(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text(cx, "SSH Key", "SSH 金鑰")),
                    )
                    .when(has_custom_key, |d| {
                        d.child(
                            components::Button::new(
                                "settings_integrations_ssh_use_default",
                                text(cx, "Use system default", "改回系統預設 SSH"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, cx| {
                                    this.reset_integration_ssh_to_default(reset_id.clone(), cx);
                                },
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(if has_custom_key {
                        theme.colors.status.success.foreground
                    } else {
                        theme.colors.foreground.secondary
                    })
                    .child(status_line),
            )
            .when_some(conn.ssh_public_key_path.as_ref(), |d, pub_path| {
                d.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(format!(
                            "{} {}",
                            lang.text("Public key:", "公鑰："),
                            pub_path.display()
                        )),
                )
            })
            .child(
                div()
                    .pt_1()
                    .text_size(theme.ui_text(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(text(cx, "Generate SSH Key", "產生新 SSH 金鑰")),
            )
            .child(self.integrations.ssh_key_title_input.clone())
            .child(self.integrations.ssh_key_passphrase_input.clone())
            .child(
                components::Button::new("settings_integrations_ssh_generate", gen_label)
                    .style(components::ButtonStyle::Filled)
                    .on_click(theme, cx, move |this, _e, _w, cx| {
                        this.generate_and_apply_ssh_key(gen_id.clone(), cx);
                    }),
            )
            .child(
                div()
                    .pt_1()
                    .text_size(theme.ui_text(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(text(cx, "Add existing SSH key", "選擇既有的 SSH 金鑰")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        components::Button::new(
                            "settings_integrations_ssh_browse_private",
                            text(cx, "Browse for Private SSH Key", "瀏覽私鑰檔案"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(
                            theme,
                            cx,
                            move |this, _e, window, cx| {
                                this.browse_existing_ssh_private_key(
                                    priv_browse_id.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ),
                    )
                    .child(
                        components::Button::new(
                            "settings_integrations_ssh_browse_public",
                            text(cx, "Browse for Public SSH Key", "瀏覽公鑰檔案（並上傳）"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(
                            theme,
                            cx,
                            move |this, _e, window, cx| {
                                this.browse_existing_ssh_public_key(
                                    pub_browse_id.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ),
                    ),
            )
    }

    fn integrations_status_banner(
        &self,
        banner: &IntegrationStatusBanner,
        theme: AppTheme,
    ) -> gpui::Div {
        let colors = if banner.is_error {
            theme.colors.status.danger
        } else {
            theme.colors.status.success
        };
        div()
            .px_2p5()
            .py_1p5()
            .rounded(px(theme.radii.row))
            .bg(colors.background)
            .border_1()
            .border_color(colors.border)
            .text_size(theme.ui_text(12.0))
            .text_color(colors.foreground)
            .child(banner.message.clone())
    }

    fn select_integration_connection(&mut self, id: &str, cx: &mut gpui::Context<Self>) {
        self.integrations.adding_gitlab = false;
        self.integrations.selected_id = id.to_string();
        self.integrations.status = None;
        self.integrations.pat_input.update(cx, |input, cx| {
            input.set_text("", cx);
        });
        if let Some(conn) = self.integrations.selected_connection().cloned() {
            if conn.provider == IntegrationProviderKind::GitLabSelfManaged {
                let cid = conn.oauth_client_id.unwrap_or_default();
                self.integrations
                    .gitlab_oauth_client_id_input
                    .update(cx, |input, cx| input.set_text(cid, cx));
            }
        }
        cx.notify();
    }

    fn open_add_gitlab_form(&mut self, cx: &mut gpui::Context<Self>) {
        self.integrations.adding_gitlab = true;
        self.integrations.status = None;
        self.integrations
            .gitlab_host_input
            .update(cx, |i, cx| i.set_text("", cx));
        self.integrations
            .gitlab_label_input
            .update(cx, |i, cx| i.set_text("", cx));
        self.integrations
            .gitlab_ssh_port_input
            .update(cx, |i, cx| i.set_text("", cx));
        self.integrations
            .gitlab_ca_cert_input
            .update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn browse_gitlab_ca_cert(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let view = cx.weak_entity();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                Language::current(cx)
                    .text("Select CA certificate PEM", "選擇 CA 憑證 PEM 檔")
                    .into(),
            ),
            directory: None,
        });
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.integrations
                        .gitlab_ca_cert_input
                        .update(cx, |i, cx| i.set_text(path.display().to_string(), cx));
                    cx.notify();
                });
            })
            .detach();
    }

    fn submit_add_gitlab_instance(&mut self, cx: &mut gpui::Context<Self>) {
        let host_raw = self
            .integrations
            .gitlab_host_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let label_raw = self
            .integrations
            .gitlab_label_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let port_raw = self
            .integrations
            .gitlab_ssh_port_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let ca_raw = self
            .integrations
            .gitlab_ca_cert_input
            .read(cx)
            .text()
            .trim()
            .to_string();

        let parsed = match normalize_base_url(&host_raw, false) {
            Ok(url) => url,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };
        let ssh_host = match extract_ssh_host(parsed.as_str()) {
            Ok(host) => host,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };
        let ssh_port = match parse_optional_port(&port_raw) {
            Ok(port) => port,
            Err(msg) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: msg.into(),
                });
                cx.notify();
                return;
            }
        };

        let label = if label_raw.is_empty() {
            format!("GitLab ({ssh_host})")
        } else {
            label_raw
        };
        let id = gitcomet_integrations::new_gitlab_connection_id();
        let mut conn = IntegrationConnection::new_gitlab_self_managed(
            id.clone(),
            label,
            parsed.as_str().trim_end_matches('/').to_string(),
            ssh_host,
            ssh_port,
        );
        if !ca_raw.is_empty() {
            conn.ca_cert_path = Some(PathBuf::from(ca_raw));
        }

        if let Err(err) =
            session::update_integrations(IntegrationChange::Upsert(Box::new(conn.clone())))
        {
            self.integrations.status = Some(IntegrationStatusBanner {
                is_error: true,
                message: err.to_string().into(),
            });
            cx.notify();
            return;
        }

        self.integrations.upsert_local(conn);
        self.integrations.adding_gitlab = false;
        self.integrations.selected_id = id;
        self.integrations.status = Some(IntegrationStatusBanner {
            is_error: false,
            message: text(
                cx,
                "GitLab Self-Managed instance added. Sign in below to connect.",
                "已新增 GitLab 自架主機，請於下方登入連線。",
            )
            .into(),
        });
        cx.notify();
    }

    fn connect_with_pat(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        let Some(conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        let raw_token = self.integrations.pat_input.read(cx).text().to_string();
        let token = match SecretToken::new(raw_token) {
            Ok(token) => token,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };

        let generation = self.integrations.begin_operation(
            &conn.id,
            text(cx, "Verifying token...", "正在驗證權杖...").into(),
        );
        cx.notify();

        let target_id = conn.id.clone();
        let task = cx.background_spawn(async move {
            let http = http_config_for(&conn);
            let user = match conn.provider {
                IntegrationProviderKind::GitHub => {
                    let client = GitHubClient::default_public(&http)?;
                    client.verify_token(&token)?
                }
                IntegrationProviderKind::GitLabSelfManaged => {
                    let client = GitLabClient::new(&conn.base_url, &http, false)?;
                    client.verify_token(&token, AuthMethod::PersonalAccessToken)?
                }
            };
            let store = OsKeychainStore::for_current_product();
            store.store_secret(&conn.id, &token)?;
            let config = session::update_integrations(IntegrationChange::SetConnected {
                id: conn.id.clone(),
                auth_method: IntegrationAuthMethod::PersonalAccessToken,
                username: user.username,
                display_name: user.display_name,
                email: user.email,
                avatar_url: user.avatar_url,
            });
            match config {
                Ok(config) => Ok(config),
                Err(err) => {
                    let _ = store.delete_secret(&conn.id);
                    Err(IntegrationError::Io(err.to_string()))
                }
            }
        });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok(config) => {
                        if this.integrations.selected_id == target_id {
                            this.integrations
                                .pat_input
                                .update(cx, |i, cx| i.set_text("", cx));
                        }
                        this.integrations.replace_connections(config.connections);
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: false,
                                message: lang
                                    .text(
                                        "Connected successfully. Token saved in OS Keychain.",
                                        "連線成功，權杖已安全存入系統鑰匙圈。",
                                    )
                                    .into(),
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_github_device_flow(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        let Some(mut conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        let client_id = self
            .integrations
            .github_client_id_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        if client_id.is_empty() {
            self.integrations.status = Some(IntegrationStatusBanner {
                is_error: true,
                message: text(
                    cx,
                    "Enter a GitHub OAuth App Client ID (or switch to Personal Access Token).",
                    "請先輸入 GitHub OAuth App Client ID，或改用個人存取權杖 (PAT)。",
                )
                .into(),
            });
            cx.notify();
            return;
        }
        conn.oauth_client_id = Some(client_id.clone());
        let _ = session::update_integrations(IntegrationChange::SetOAuthClientId {
            id: conn.id.clone(),
            oauth_client_id: Some(client_id.clone()),
        });
        self.integrations.upsert_local(conn.clone());

        let generation = self.integrations.begin_operation(
            &conn.id,
            text(
                cx,
                "Starting GitHub Device Flow...",
                "正在向 GitHub 取得裝置驗證碼...",
            )
            .into(),
        );
        cx.notify();

        let start_client_id = client_id.clone();
        let start_http = http_config_for(&conn);
        let start_task = cx.background_spawn(async move {
            let client = GitHubClient::default_public(&start_http)?;
            client.start_device_flow(&start_client_id, DEFAULT_GITHUB_DEVICE_SCOPE)
        });

        cx.spawn(async move |this, cx| {
            let started = start_task.await;
            let _ = this.update(cx, |this, cx| {
                if this.integrations.op_generation != generation {
                    return;
                }
                let lang = Language::current(cx);
                let device = match started {
                    Ok(device) => device,
                    Err(err) => {
                        this.integrations.finish_operation(generation);
                        this.integrations.status = Some(IntegrationStatusBanner {
                            is_error: true,
                            message: sanitize_error_for_ui(&err, lang),
                        });
                        cx.notify();
                        return;
                    }
                };

                crate::view::platform_open::open_url_later(&device.verification_uri, cx);
                this.integrations.busy_message = Some(
                    lang.text(
                        "Waiting for GitHub authorization...",
                        "正在等待您在瀏覽器完成 GitHub 授權...",
                    )
                    .into(),
                );

                let poll_conn = conn.clone();
                let poll_client_id = client_id.clone();
                let poll_device = device.clone();
                let poll_task = cx.spawn(async move |this, cx| {
                    let mut interval = poll_device.interval.max(5);
                    let deadline = std::time::Instant::now()
                        + Duration::from_secs(poll_device.expires_in.min(900));
                    loop {
                        smol::Timer::after(Duration::from_secs(interval)).await;
                        if std::time::Instant::now() >= deadline {
                            let _ = this.update(cx, |this, cx| {
                                this.integrations.device_flow = None;
                                this.integrations.finish_operation(generation);
                                this.integrations.status = Some(IntegrationStatusBanner {
                                    is_error: true,
                                    message: sanitize_error_for_ui(
                                        &IntegrationError::DeviceFlowExpired,
                                        Language::current(cx),
                                    ),
                                });
                                cx.notify();
                            });
                            return;
                        }

                        let cid = poll_client_id.clone();
                        let dcode = poll_device.device_code.clone();
                        let conn_snapshot = poll_conn.clone();
                        let step = cx
                            .background_spawn(async move {
                                let http = http_config_for(&conn_snapshot);
                                let client = GitHubClient::default_public(&http)?;
                                let token = client.poll_device_flow_once(&cid, &dcode)?;
                                let user = client.verify_token(&token)?;
                                let store = OsKeychainStore::for_current_product();
                                store.store_secret(&conn_snapshot.id, &token)?;
                                match session::update_integrations(
                                    IntegrationChange::SetConnected {
                                        id: conn_snapshot.id.clone(),
                                        auth_method: IntegrationAuthMethod::GitHubDeviceFlow,
                                        username: user.username,
                                        display_name: user.display_name,
                                        email: user.email,
                                        avatar_url: user.avatar_url,
                                    },
                                ) {
                                    Ok(config) => Ok(config),
                                    Err(err) => {
                                        let _ = store.delete_secret(&conn_snapshot.id);
                                        Err(IntegrationError::Io(err.to_string()))
                                    }
                                }
                            })
                            .await;

                        match step {
                            Ok(config) => {
                                let _ = this.update(cx, |this, cx| {
                                    this.integrations.device_flow = None;
                                    this.integrations.finish_operation(generation);
                                    this.integrations.replace_connections(config.connections);
                                    this.integrations.status = Some(IntegrationStatusBanner {
                                        is_error: false,
                                        message: Language::current(cx)
                                            .text(
                                                "Connected to GitHub via Device Flow.",
                                                "已透過裝置驗證成功連線 GitHub。",
                                            )
                                            .into(),
                                    });
                                    cx.notify();
                                });
                                return;
                            }
                            Err(IntegrationError::DeviceFlowPending) => continue,
                            Err(IntegrationError::DeviceFlowSlowDown { interval_secs }) => {
                                interval = interval_secs.max(interval + 5);
                                continue;
                            }
                            Err(err) => {
                                let _ = this.update(cx, |this, cx| {
                                    this.integrations.device_flow = None;
                                    this.integrations.finish_operation(generation);
                                    this.integrations.status = Some(IntegrationStatusBanner {
                                        is_error: true,
                                        message: sanitize_error_for_ui(&err, Language::current(cx)),
                                    });
                                    cx.notify();
                                });
                                return;
                            }
                        }
                    }
                });

                this.integrations.device_flow = Some(ActiveDeviceFlow {
                    connection_id: conn.id,
                    user_code: device.user_code,
                    verification_uri: device.verification_uri,
                    _task: poll_task,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn start_gitlab_pkce_flow(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        let Some(mut conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        let client_id = self
            .integrations
            .gitlab_oauth_client_id_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        if client_id.is_empty() {
            self.integrations.status = Some(IntegrationStatusBanner {
                is_error: true,
                message: text(
                    cx,
                    "Enter the GitLab OAuth Application ID first.",
                    "請先輸入 GitLab OAuth Application ID。",
                )
                .into(),
            });
            cx.notify();
            return;
        }
        conn.oauth_client_id = Some(client_id.clone());
        let _ = session::update_integrations(IntegrationChange::SetOAuthClientId {
            id: conn.id.clone(),
            oauth_client_id: Some(client_id.clone()),
        });
        self.integrations.upsert_local(conn.clone());

        let http = http_config_for(&conn);
        let client = match GitLabClient::new(&conn.base_url, &http, false) {
            Ok(client) => client,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };
        let pkce_session = match client.start_pkce_loopback(&client_id, DEFAULT_GITLAB_OAUTH_SCOPE)
        {
            Ok(session) => session,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };

        let auth_url = pkce_session.flow.authorization_url.clone();
        let verifier = pkce_session.flow.code_verifier.clone();
        let redirect_uri = pkce_session.flow.redirect_uri.clone();
        crate::view::platform_open::open_url_later(&auth_url, cx);

        let generation = self.integrations.begin_operation(
            &conn.id,
            text(
                cx,
                "Waiting for GitLab browser sign-in...",
                "正在等待 GitLab 瀏覽器授權完成...",
            )
            .into(),
        );

        let cancel = Arc::new(AtomicBool::new(false));
        let bg_cancel = Arc::clone(&cancel);
        let wait_conn = conn.clone();
        let bg_task = cx.background_spawn(async move {
            let code = pkce_session.wait_for_code(Duration::from_secs(180), &bg_cancel)?;
            if bg_cancel.load(Ordering::SeqCst) {
                return Err(IntegrationError::DeviceFlowAccessDenied);
            }
            let token = client.exchange_pkce_code(&client_id, &code, &verifier, &redirect_uri)?;
            if bg_cancel.load(Ordering::SeqCst) {
                return Err(IntegrationError::DeviceFlowAccessDenied);
            }
            let user = client.verify_token(&token, AuthMethod::GitLabOAuthPkce)?;
            if bg_cancel.load(Ordering::SeqCst) {
                return Err(IntegrationError::DeviceFlowAccessDenied);
            }
            let store = OsKeychainStore::for_current_product();
            store.store_secret(&wait_conn.id, &token)?;
            match session::update_integrations(IntegrationChange::SetConnected {
                id: wait_conn.id.clone(),
                auth_method: IntegrationAuthMethod::GitLabOAuthPkce,
                username: user.username,
                display_name: user.display_name,
                email: user.email,
                avatar_url: user.avatar_url,
            }) {
                Ok(config) => Ok(config),
                Err(err) => {
                    let _ = store.delete_secret(&wait_conn.id);
                    Err(IntegrationError::Io(err.to_string()))
                }
            }
        });

        let ui_task = cx.spawn(async move |this, cx| {
            let result = bg_task.await;
            let _ = this.update(cx, |this, cx| {
                this.integrations.pkce_flow = None;
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok(config) => {
                        this.integrations.replace_connections(config.connections);
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: false,
                                message: lang
                                    .text(
                                        "Connected to GitLab via OAuth PKCE.",
                                        "已透過 OAuth PKCE 成功連線 GitLab。",
                                    )
                                    .into(),
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        });

        self.integrations.pkce_flow = Some(ActivePkceFlow {
            connection_id: conn.id,
            authorization_url: auth_url,
            cancel,
            _task: ui_task,
        });
        cx.notify();
    }

    fn disconnect_integration(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        self.integrations.device_flow = None;
        self.integrations.pkce_flow = None;
        let generation = self.integrations.begin_operation(
            &conn_id,
            text(cx, "Disconnecting...", "正在中斷連線...").into(),
        );
        cx.notify();
        let task = cx.background_spawn(async move {
            let store = OsKeychainStore::for_current_product();
            let keychain_err = store.delete_secret(&conn_id).err();
            let config =
                session::update_integrations(IntegrationChange::Disconnect { id: conn_id })
                    .map_err(|err| IntegrationError::Io(err.to_string()))?;
            Ok::<(session::IntegrationsConfig, Option<IntegrationError>), IntegrationError>((
                config,
                keychain_err,
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok((config, keychain_err)) => {
                        this.integrations.replace_connections(config.connections);
                        if is_current {
                            this.integrations.status = Some(match keychain_err {
                                None => IntegrationStatusBanner {
                                    is_error: false,
                                    message: lang
                                        .text(
                                            "Disconnected and removed token from OS Keychain.",
                                            "已中斷連線並清除系統鑰匙圈權杖。",
                                        )
                                        .into(),
                                },
                                Some(err) => IntegrationStatusBanner {
                                    is_error: true,
                                    message: format!(
                                        "{} ({err})",
                                        lang.text(
                                            "Disconnected, but could not delete token from OS Keychain; remove it manually.",
                                            "已中斷連線，但無法從系統鑰匙圈刪除權杖，請手動移除。",
                                        )
                                    )
                                    .into(),
                                },
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_integration_connection(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        if conn_id == DEFAULT_GITHUB_CONNECTION_ID {
            return;
        }
        if self
            .integrations
            .device_flow
            .as_ref()
            .is_some_and(|f| f.connection_id == conn_id)
        {
            self.integrations.device_flow = None;
        }
        if self
            .integrations
            .pkce_flow
            .as_ref()
            .is_some_and(|f| f.connection_id == conn_id)
        {
            self.integrations.pkce_flow = None;
        }
        let generation = self.integrations.begin_operation(
            &conn_id,
            text(cx, "Removing instance...", "正在移除主機設定...").into(),
        );
        cx.notify();
        let task = cx.background_spawn(async move {
            let store = OsKeychainStore::for_current_product();
            let keychain_err = store.delete_secret(&conn_id).err();
            let config = session::update_integrations(IntegrationChange::Remove { id: conn_id })
                .map_err(|err| IntegrationError::Io(err.to_string()))?;
            Ok::<(session::IntegrationsConfig, Option<IntegrationError>), IntegrationError>((
                config,
                keychain_err,
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok((config, keychain_err)) => {
                        this.integrations.replace_connections(config.connections);
                        this.integrations.selected_id = DEFAULT_GITHUB_CONNECTION_ID.to_string();
                        if is_current {
                            this.integrations.status = Some(match keychain_err {
                                None => IntegrationStatusBanner {
                                    is_error: false,
                                    message: lang.text("Instance removed.", "已移除主機設定。").into(),
                                },
                                Some(err) => IntegrationStatusBanner {
                                    is_error: true,
                                    message: format!(
                                        "{} ({err})",
                                        lang.text(
                                            "Instance removed, but its Keychain token could not be deleted.",
                                            "已移除主機設定，但無法刪除系統鑰匙圈中的權杖。",
                                        )
                                    )
                                    .into(),
                                },
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn generate_and_apply_ssh_key(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        let Some(conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        let title_input = self
            .integrations
            .ssh_key_title_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let passphrase = self
            .integrations
            .ssh_key_passphrase_input
            .read(cx)
            .text()
            .to_string();
        let title = if title_input.is_empty() {
            default_key_title(&conn)
        } else {
            title_input
        };

        let generation = self.integrations.begin_operation(
            &conn.id,
            text(
                cx,
                "Generating Ed25519 SSH key...",
                "正在產生 Ed25519 SSH 金鑰...",
            )
            .into(),
        );
        cx.notify();

        let target_id = conn.id.clone();
        let task = cx.background_spawn(async move {
            let ssh_dir = default_ssh_directory().ok_or_else(|| {
                IntegrationError::Io("Could not determine ~/.ssh directory.".to_string())
            })?;
            let comment = conn
                .email
                .clone()
                .or_else(|| conn.username.clone())
                .unwrap_or_else(|| title.clone());
            let pair = generate_ed25519_keypair(
                &ssh_dir,
                &key_stem_for_connection(&conn),
                &comment,
                &passphrase,
            )?;

            let mut remote_key_id = None;
            if conn.connected {
                let store = OsKeychainStore::for_current_product();
                let token = store
                    .load_secret(&conn.id)?
                    .ok_or(IntegrationError::Unauthorized)?;
                let http = http_config_for(&conn);
                let uploaded = match conn.provider {
                    IntegrationProviderKind::GitHub => {
                        let client = GitHubClient::default_public(&http)?;
                        client.add_ssh_key(&token, &title, &pair.public_key_content)?
                    }
                    IntegrationProviderKind::GitLabSelfManaged => {
                        let client = GitLabClient::new(&conn.base_url, &http, false)?;
                        client.add_ssh_key(
                            &token,
                            to_integration_auth_method(conn.auth_method),
                            &title,
                            &pair.public_key_content,
                        )?
                    }
                };
                remote_key_id = Some(uploaded.id);
            }

            let uploaded = remote_key_id.is_some();
            let config = session::update_integrations(IntegrationChange::SetSshConfig {
                id: conn.id.clone(),
                ssh_key_mode: IntegrationSshKeyMode::CustomKey,
                ssh_private_key_path: Some(pair.private_key_path),
                ssh_public_key_path: Some(pair.public_key_path),
                ssh_remote_key_id: remote_key_id,
                ssh_remote_key_title: Some(title),
            })
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
            Ok::<(session::IntegrationsConfig, bool), IntegrationError>((config, uploaded))
        });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok((config, uploaded)) => {
                        if this.integrations.selected_id == target_id {
                            this.integrations
                                .ssh_key_passphrase_input
                                .update(cx, |i, cx| i.set_text("", cx));
                        }
                        this.integrations.replace_connections(config.connections);
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: false,
                                message: if uploaded {
                                    lang.text(
                                        "SSH key generated, uploaded, and automatically applied to Git.",
                                        "已產生 SSH 金鑰、上傳至帳號，並自動套用於 Git 操作。",
                                    )
                                } else {
                                    lang.text(
                                        "Local SSH key generated and applied to Git.",
                                        "已於本機產生 SSH 金鑰並自動套用於 Git 操作。",
                                    )
                                }
                                .into(),
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn browse_existing_ssh_private_key(
        &mut self,
        conn_id: String,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let view = cx.weak_entity();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                Language::current(cx)
                    .text("Select Private SSH Key", "選擇私鑰檔案")
                    .into(),
            ),
            directory: default_ssh_directory(),
        });
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.apply_existing_ssh_private_key(conn_id, path, cx);
                });
            })
            .detach();
    }

    fn apply_existing_ssh_private_key(
        &mut self,
        conn_id: String,
        private_path: PathBuf,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        if let Err(err) = validate_private_key_file(&private_path) {
            self.integrations.status = Some(IntegrationStatusBanner {
                is_error: true,
                message: err.to_string().into(),
            });
            cx.notify();
            return;
        }
        let mut sibling_pub = private_path.as_os_str().to_os_string();
        sibling_pub.push(".pub");
        let sibling_pub_path = PathBuf::from(sibling_pub);
        let next_pub_path = sibling_pub_path.is_file().then_some(sibling_pub_path);
        match session::update_integrations(IntegrationChange::SetSshConfig {
            id: conn.id.clone(),
            ssh_key_mode: IntegrationSshKeyMode::CustomKey,
            ssh_private_key_path: Some(private_path),
            ssh_public_key_path: next_pub_path,
            ssh_remote_key_id: conn.ssh_remote_key_id.clone(),
            ssh_remote_key_title: conn.ssh_remote_key_title.clone(),
        }) {
            Ok(config) => {
                self.integrations.replace_connections(config.connections);
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: false,
                    message: text(
                        cx,
                        "Private SSH key selected and automatically applied to Git.",
                        "已綁定既有私鑰並自動套用於 Git 操作。",
                    )
                    .into(),
                });
            }
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
            }
        }
        cx.notify();
    }

    fn browse_existing_ssh_public_key(
        &mut self,
        conn_id: String,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let view = cx.weak_entity();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                Language::current(cx)
                    .text("Select Public SSH Key (.pub)", "選擇公鑰檔案 (.pub)")
                    .into(),
            ),
            directory: default_ssh_directory(),
        });
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.apply_existing_ssh_public_key(conn_id, path, cx);
                });
            })
            .detach();
    }

    fn apply_existing_ssh_public_key(
        &mut self,
        conn_id: String,
        public_path: PathBuf,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        let pub_content = match read_and_validate_public_key(&public_path) {
            Ok(content) => content,
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
                cx.notify();
                return;
            }
        };
        let title_input = self
            .integrations
            .ssh_key_title_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let title = if title_input.is_empty() {
            default_key_title(&conn)
        } else {
            title_input
        };

        let generation = self.integrations.begin_operation(
            &conn.id,
            text(cx, "Saving SSH public key...", "正在儲存並上傳公鑰...").into(),
        );
        cx.notify();

        let task = cx.background_spawn(async move {
            let mut remote_key_id = conn.ssh_remote_key_id.clone();
            if conn.connected {
                let store = OsKeychainStore::for_current_product();
                let token = store
                    .load_secret(&conn.id)?
                    .ok_or(IntegrationError::Unauthorized)?;
                let http = http_config_for(&conn);
                let uploaded = match conn.provider {
                    IntegrationProviderKind::GitHub => {
                        let client = GitHubClient::default_public(&http)?;
                        client.add_ssh_key(&token, &title, &pub_content)?
                    }
                    IntegrationProviderKind::GitLabSelfManaged => {
                        let client = GitLabClient::new(&conn.base_url, &http, false)?;
                        client.add_ssh_key(
                            &token,
                            to_integration_auth_method(conn.auth_method),
                            &title,
                            &pub_content,
                        )?
                    }
                };
                remote_key_id = Some(uploaded.id);
            }
            let config = session::update_integrations(IntegrationChange::SetSshConfig {
                id: conn.id.clone(),
                ssh_key_mode: conn.ssh_key_mode,
                ssh_private_key_path: conn.ssh_private_key_path.clone(),
                ssh_public_key_path: Some(public_path),
                ssh_remote_key_id: remote_key_id,
                ssh_remote_key_title: Some(title),
            })
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
            Ok::<session::IntegrationsConfig, IntegrationError>(config)
        });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let is_current = this.integrations.finish_operation(generation);
                let lang = Language::current(cx);
                match result {
                    Ok(config) => {
                        this.integrations.replace_connections(config.connections);
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: false,
                                message: lang
                                    .text(
                                        "Public SSH key saved and uploaded.",
                                        "已儲存並上傳 SSH 公鑰。",
                                    )
                                    .into(),
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.integrations.status = Some(IntegrationStatusBanner {
                                is_error: true,
                                message: sanitize_error_for_ui(&err, lang),
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_integration_ssh_to_default(&mut self, conn_id: String, cx: &mut gpui::Context<Self>) {
        let Some(conn) = self
            .integrations
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .cloned()
        else {
            return;
        };
        match session::update_integrations(IntegrationChange::SetSshConfig {
            id: conn.id.clone(),
            ssh_key_mode: IntegrationSshKeyMode::SystemDefault,
            ssh_private_key_path: None,
            ssh_public_key_path: None,
            ssh_remote_key_id: conn.ssh_remote_key_id.clone(),
            ssh_remote_key_title: conn.ssh_remote_key_title.clone(),
        }) {
            Ok(config) => {
                self.integrations.replace_connections(config.connections);
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: false,
                    message: text(
                        cx,
                        "Reverted to system default SSH configuration.",
                        "已改回使用系統預設 SSH 設定。",
                    )
                    .into(),
                });
            }
            Err(err) => {
                self.integrations.status = Some(IntegrationStatusBanner {
                    is_error: true,
                    message: err.to_string().into(),
                });
            }
        }
        cx.notify();
    }
}
