//! Non-secret integration metadata persisted in `session.json`.
//!
//! Access tokens and PATs are NEVER stored here; they live exclusively in the
//! OS keychain via `gitcomet-integrations`.

use super::{
    SessionUpdate, UnreadableSession, default_session_file_path, update_session_file_with_policy,
};
use gitcomet_core::auth::ssh_config::{
    HostSshKeyBinding, normalize_and_validate_ssh_host, set_integration_ssh_bindings,
    validate_ssh_key_path,
};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_GITHUB_CONNECTION_ID: &str = "github:default";

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationProviderKind {
    GitHub,
    GitLabSelfManaged,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationAuthMethod {
    GitHubDeviceFlow,
    GitHubOAuthPkce,
    PersonalAccessToken,
    GitLabOAuthPkce,
}

#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationSshKeyMode {
    #[default]
    SystemDefault,
    CustomKey,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct IntegrationConnection {
    pub id: String,
    pub provider: IntegrationProviderKind,
    pub label: String,
    pub base_url: String,
    pub ssh_host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_cert_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<IntegrationAuthMethod>,
    #[serde(default)]
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub ssh_key_mode: IntegrationSshKeyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_private_key_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_public_key_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_remote_key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_remote_key_title: Option<String>,
}

impl IntegrationConnection {
    pub fn default_github() -> Self {
        Self {
            id: DEFAULT_GITHUB_CONNECTION_ID.to_string(),
            provider: IntegrationProviderKind::GitHub,
            label: "GitHub".to_string(),
            base_url: "https://github.com".to_string(),
            ssh_host: "github.com".to_string(),
            ssh_port: None,
            ca_cert_path: None,
            oauth_client_id: None,
            auth_method: None,
            connected: false,
            username: None,
            display_name: None,
            email: None,
            avatar_url: None,
            ssh_key_mode: IntegrationSshKeyMode::SystemDefault,
            ssh_private_key_path: None,
            ssh_public_key_path: None,
            ssh_remote_key_id: None,
            ssh_remote_key_title: None,
        }
    }

    pub fn new_gitlab_self_managed(
        id: String,
        label: String,
        base_url: String,
        ssh_host: String,
        ssh_port: Option<u16>,
    ) -> Self {
        Self {
            id,
            provider: IntegrationProviderKind::GitLabSelfManaged,
            label,
            base_url,
            ssh_host,
            ssh_port,
            ca_cert_path: None,
            oauth_client_id: None,
            auth_method: None,
            connected: false,
            username: None,
            display_name: None,
            email: None,
            avatar_url: None,
            ssh_key_mode: IntegrationSshKeyMode::SystemDefault,
            ssh_private_key_path: None,
            ssh_public_key_path: None,
            ssh_remote_key_id: None,
            ssh_remote_key_title: None,
        }
    }

    pub fn ssh_binding(&self) -> Option<HostSshKeyBinding> {
        if self.ssh_key_mode != IntegrationSshKeyMode::CustomKey {
            return None;
        }
        let key_path = self.ssh_private_key_path.as_ref()?;
        HostSshKeyBinding::new(self.ssh_host.clone(), self.ssh_port, key_path.clone()).ok()
    }

    fn validate(&self) -> io::Result<()> {
        let id_valid = !self.id.is_empty()
            && self.id.len() <= 128
            && !self.id.starts_with('-')
            && self.id.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'/' | b'-')
            });
        if !id_valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Integration connection ID is invalid.",
            ));
        }
        if self.label.trim().is_empty() || self.label.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Integration label cannot be empty.",
            ));
        }
        validate_https_base_url(&self.base_url)?;
        normalize_and_validate_ssh_host(&self.ssh_host)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
        if matches!(self.ssh_port, Some(0)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SSH port must be between 1 and 65535.",
            ));
        }
        if let Some(key_path) = self.ssh_private_key_path.as_deref() {
            validate_ssh_key_path(key_path)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
        }
        Ok(())
    }
}

fn validate_https_base_url(raw: &str) -> io::Result<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Integration base URL contains disallowed characters.",
        ));
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Integration base URL must use https://.",
        ));
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Integration base URL must specify a host without embedded credentials.",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    #[serde(deserialize_with = "read_connections")]
    pub connections: Vec<IntegrationConnection>,
}

fn read_connections<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<IntegrationConnection>, D::Error> {
    let serde_json::Value::Array(entries) = serde_json::Value::deserialize(d)? else {
        return Ok(Vec::new());
    };
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

pub enum IntegrationChange {
    Upsert(Box<IntegrationConnection>),
    SetOAuthClientId {
        id: String,
        oauth_client_id: Option<String>,
    },
    SetConnected {
        id: String,
        auth_method: IntegrationAuthMethod,
        username: String,
        display_name: Option<String>,
        email: Option<String>,
        avatar_url: Option<String>,
    },
    SetSshConfig {
        id: String,
        ssh_key_mode: IntegrationSshKeyMode,
        ssh_private_key_path: Option<PathBuf>,
        ssh_public_key_path: Option<PathBuf>,
        ssh_remote_key_id: Option<String>,
        ssh_remote_key_title: Option<String>,
    },
    Disconnect {
        id: String,
    },
    Remove {
        id: String,
    },
}

impl IntegrationsConfig {
    pub(super) fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    pub fn find(&self, id: &str) -> Option<&IntegrationConnection> {
        self.connections.iter().find(|conn| conn.id == id)
    }

    pub fn connected_connections(&self) -> impl Iterator<Item = &IntegrationConnection> {
        self.connections.iter().filter(|conn| conn.connected)
    }

    pub fn active_ssh_bindings(&self) -> Vec<HostSshKeyBinding> {
        self.connections
            .iter()
            .filter_map(IntegrationConnection::ssh_binding)
            .collect()
    }

    /// Synchronizes all active custom SSH key bindings into `gitcomet-core` so
    /// Git network commands (`clone`, `fetch`, `pull`, `push`, `submodule`) use them.
    pub fn sync_runtime_ssh_bindings(&self) {
        set_integration_ssh_bindings(self.active_ssh_bindings());
    }

    fn find_or_ensure_default_github_mut(
        &mut self,
        id: &str,
    ) -> io::Result<&mut IntegrationConnection> {
        if !self.connections.iter().any(|c| c.id == id) && id == DEFAULT_GITHUB_CONNECTION_ID {
            self.connections
                .insert(0, IntegrationConnection::default_github());
        }
        self.connections
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Integration connection no longer exists.",
                )
            })
    }

    pub fn apply(&mut self, change: IntegrationChange) -> io::Result<()> {
        match change {
            IntegrationChange::Upsert(conn) => {
                conn.validate()?;
                if let Some(existing) = self.connections.iter_mut().find(|c| c.id == conn.id) {
                    *existing = *conn;
                } else {
                    self.connections.push(*conn);
                }
            }
            IntegrationChange::SetOAuthClientId {
                id,
                oauth_client_id,
            } => {
                let existing = self.find_or_ensure_default_github_mut(&id)?;
                existing.oauth_client_id = oauth_client_id;
                existing.validate()?;
            }
            IntegrationChange::SetConnected {
                id,
                auth_method,
                username,
                display_name,
                email,
                avatar_url,
            } => {
                let existing = self.find_or_ensure_default_github_mut(&id)?;
                existing.connected = true;
                existing.auth_method = Some(auth_method);
                existing.username = Some(username);
                existing.display_name = display_name;
                existing.email = email;
                existing.avatar_url = avatar_url;
                existing.validate()?;
            }
            IntegrationChange::SetSshConfig {
                id,
                ssh_key_mode,
                ssh_private_key_path,
                ssh_public_key_path,
                ssh_remote_key_id,
                ssh_remote_key_title,
            } => {
                let existing = self.find_or_ensure_default_github_mut(&id)?;
                existing.ssh_key_mode = ssh_key_mode;
                existing.ssh_private_key_path = ssh_private_key_path;
                existing.ssh_public_key_path = ssh_public_key_path;
                existing.ssh_remote_key_id = ssh_remote_key_id;
                existing.ssh_remote_key_title = ssh_remote_key_title;
                existing.validate()?;
            }
            IntegrationChange::Disconnect { id } => {
                let Some(existing) = self.connections.iter_mut().find(|c| c.id == id) else {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Integration connection not found.",
                    ));
                };
                existing.connected = false;
                existing.auth_method = None;
                existing.username = None;
                existing.display_name = None;
                existing.email = None;
                existing.avatar_url = None;
            }
            IntegrationChange::Remove { id } => {
                let before = self.connections.len();
                self.connections.retain(|c| c.id != id);
                if self.connections.len() == before {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Integration connection not found.",
                    ));
                }
            }
        }
        Ok(())
    }
}

pub fn update_integrations(change: IntegrationChange) -> io::Result<IntegrationsConfig> {
    let path = default_session_file_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "The RevWeave session file is unavailable.",
        )
    })?;
    let updated = update_integrations_to_path(change, &path)?;
    updated.sync_runtime_ssh_bindings();
    Ok(updated)
}

pub fn update_integrations_to_path(
    change: IntegrationChange,
    path: &Path,
) -> io::Result<IntegrationsConfig> {
    let mut result = Ok(IntegrationsConfig::default());
    update_session_file_with_policy(path, UnreadableSession::Reject, |file| {
        let old = &file.integrations;
        let mut updated = old.clone();
        match updated.apply(change) {
            Ok(()) => {
                let changed = &updated != old;
                result = Ok(updated.clone());
                if changed {
                    file.integrations = updated;
                    SessionUpdate::Write
                } else {
                    SessionUpdate::Unchanged
                }
            }
            Err(err) => {
                result = Err(err);
                SessionUpdate::Unchanged
            }
        }
    })?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::load_from_path;

    #[test]
    fn integrations_round_trip_never_persists_secrets_and_builds_ssh_bindings() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session.json");

        let mut gh = IntegrationConnection::default_github();
        gh.connected = true;
        gh.auth_method = Some(IntegrationAuthMethod::GitHubDeviceFlow);
        gh.username = Some("rocker027".to_string());
        gh.ssh_key_mode = IntegrationSshKeyMode::CustomKey;
        gh.ssh_private_key_path = Some(PathBuf::from("/tmp/id_gh_ed25519"));
        gh.ssh_public_key_path = Some(PathBuf::from("/tmp/id_gh_ed25519.pub"));

        let saved =
            update_integrations_to_path(IntegrationChange::Upsert(Box::new(gh)), &file).unwrap();
        assert_eq!(saved.connections.len(), 1);
        let bindings = saved.active_ssh_bindings();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].host, "github.com");
        assert_eq!(
            bindings[0].private_key_path,
            PathBuf::from("/tmp/id_gh_ed25519")
        );

        let raw_json = std::fs::read_to_string(&file).unwrap();
        assert!(!raw_json.contains("token"));
        assert!(!raw_json.contains("secret"));

        let loaded = load_from_path(&file).integrations;
        assert_eq!(loaded, saved);
        assert_eq!(
            loaded.connections[0].auth_method,
            Some(IntegrationAuthMethod::GitHubDeviceFlow)
        );

        let mut gh_pkce = loaded.connections[0].clone();
        gh_pkce.auth_method = Some(IntegrationAuthMethod::GitHubOAuthPkce);
        let saved_pkce =
            update_integrations_to_path(IntegrationChange::Upsert(Box::new(gh_pkce)), &file)
                .unwrap();
        let pkce_json = std::fs::read_to_string(&file).unwrap();
        assert!(!pkce_json.contains("gho_"));
        assert!(!pkce_json.contains("client_secret"));
        assert_eq!(
            saved_pkce.connections[0].auth_method,
            Some(IntegrationAuthMethod::GitHubOAuthPkce)
        );

        let disconnected = update_integrations_to_path(
            IntegrationChange::Disconnect {
                id: DEFAULT_GITHUB_CONNECTION_ID.to_string(),
            },
            &file,
        )
        .unwrap();
        assert!(!disconnected.connections[0].connected);
        assert!(disconnected.connections[0].username.is_none());
    }

    #[test]
    fn integrations_preserve_valid_entries_when_one_is_malformed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session.json");
        let gl = IntegrationConnection::new_gitlab_self_managed(
            "gitlab:corp".to_string(),
            "Corp GitLab".to_string(),
            "https://gitlab.corp.local".to_string(),
            "gitlab.corp.local".to_string(),
            Some(2222),
        );
        let saved =
            update_integrations_to_path(IntegrationChange::Upsert(Box::new(gl)), &file).unwrap();

        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        json["integrations"]["connections"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id": "broken", "provider": "unknown_provider"}));
        std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();

        assert_eq!(load_from_path(&file).integrations, saved);
    }

    #[test]
    fn rejects_insecure_base_url_and_prevents_zombie_resurrection() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session.json");

        let bad_http = IntegrationConnection::new_gitlab_self_managed(
            "gitlab:bad".to_string(),
            "Bad".to_string(),
            "http://127.0.0.1:8080".to_string(),
            "127.0.0.1".to_string(),
            None,
        );
        assert!(
            update_integrations_to_path(IntegrationChange::Upsert(Box::new(bad_http)), &file)
                .is_err()
        );

        let gl = IntegrationConnection::new_gitlab_self_managed(
            "gitlab:corp".to_string(),
            "Corp".to_string(),
            "https://gitlab.corp.local".to_string(),
            "gitlab.corp.local".to_string(),
            None,
        );
        update_integrations_to_path(IntegrationChange::Upsert(Box::new(gl)), &file).unwrap();
        update_integrations_to_path(
            IntegrationChange::Remove {
                id: "gitlab:corp".to_string(),
            },
            &file,
        )
        .unwrap();

        // Stale background SetConnected must NOT resurrect a removed instance.
        let err = update_integrations_to_path(
            IntegrationChange::SetConnected {
                id: "gitlab:corp".to_string(),
                auth_method: IntegrationAuthMethod::PersonalAccessToken,
                username: "alice".to_string(),
                display_name: None,
                email: None,
                avatar_url: None,
            },
            &file,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
