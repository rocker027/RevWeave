//! Git hosting provider integrations (GitHub and self-managed GitLab).
//!
//! Keeps OAuth/PAT flows, OS keychain secret storage, SSH key generation,
//! and remote repository search decoupled from GPUI and app state.

pub mod github;
pub mod gitlab;
pub mod http;
pub mod oauth_pkce;
pub mod secret_store;
pub mod ssh_keygen;

use serde::{Deserialize, Serialize};
use std::fmt;
use url::Url;

pub use github::{
    DEFAULT_GITHUB_API_BASE, DEFAULT_GITHUB_OAUTH_SCOPE, DEFAULT_GITHUB_WEB_BASE,
    GITHUB_CLIENT_ID_ENV, GITHUB_CLIENT_SECRET_ENV, GitHubClient, default_github_client_id,
    default_github_client_secret,
};
pub use gitlab::{
    DEFAULT_GITLAB_OAUTH_SCOPE, GitLabClient, GitLabPkceFlow, GitLabPkceSession,
    build_pkce_challenge,
};
pub use http::HttpConfig;
pub use oauth_pkce::{PkceFlow, PkceSession};
pub use secret_store::{InMemorySecretStore, OsKeychainStore, SecretStore};
pub use ssh_keygen::{
    GeneratedSshKeyPair, default_ssh_directory, generate_ed25519_keypair,
    read_and_validate_public_key, validate_private_key_file,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    GitHub,
    GitLabSelfManaged,
}

impl ProviderKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLabSelfManaged => "gitlab_self_managed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    GitHubDeviceFlow,
    GitHubOAuthPkce,
    PersonalAccessToken,
    GitLabOAuthPkce,
}

/// Wrapper for bearer/PAT secrets that redacts itself in `Debug` output and does
/// not implement `Display` or `Serialize`.
#[derive(Clone, Eq, PartialEq)]
pub struct SecretToken(String);

impl SecretToken {
    pub fn new(raw: impl Into<String>) -> Result<Self, IntegrationError> {
        let trimmed = raw.into().trim().to_string();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(IntegrationError::InvalidInput(
                "Token must be non-empty and must not contain control characters.".to_string(),
            ));
        }
        Ok(Self(trimmed))
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken(<redacted>)")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct IntegrationUser {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub profile_url: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct RemoteRepository {
    pub id: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub ssh_url: String,
    pub https_url: String,
    pub web_url: String,
    pub private: bool,
    pub default_branch: Option<String>,
    pub updated_at: Option<String>,
    pub provider: ProviderKind,
    pub connection_id: String,
    pub host: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct UploadedSshKey {
    pub id: String,
    pub title: String,
    pub key: String,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum IntegrationError {
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Authentication failed or token expired.")]
    Unauthorized,
    #[error("Access forbidden. Check the token scopes and permissions.")]
    Forbidden,
    #[error("Requested resource was not found.")]
    NotFound,
    #[error("Provider rate limit exceeded. Please try again shortly.")]
    RateLimited,
    #[error("Authorization is still pending.")]
    DeviceFlowPending,
    #[error("Provider requested slower polling ({interval_secs}s).")]
    DeviceFlowSlowDown { interval_secs: u64 },
    #[error("Device authorization code expired. Please start again.")]
    DeviceFlowExpired,
    #[error("Authorization was denied by the user.")]
    DeviceFlowAccessDenied,
    #[error("OAuth callback state did not match the active sign-in session.")]
    OAuthStateMismatch,
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("Invalid JSON response: {0}")]
    Json(String),
    #[error("Secret storage error: {0}")]
    SecretStore(String),
    #[error("SSH key operation failed: {0}")]
    SshKeygen(String),
    #[error("I/O error: {0}")]
    Io(String),
}

pub fn is_loopback_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "localhost" || lower == "127.0.0.1" || lower == "::1" || lower == "[::1]"
}

/// Validates and normalizes a provider base URL.
///
/// Enforces `https://` for remote hosts (allowing `http://` only for loopback
/// hosts when `allow_http_loopback` is true), rejects embedded credentials, and
/// strips trailing slashes.
pub fn normalize_base_url(raw: &str, allow_http_loopback: bool) -> Result<Url, IntegrationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IntegrationError::InvalidUrl(
            "Host URL cannot be empty.".to_string(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|err| IntegrationError::InvalidUrl(format!("Could not parse URL: {err}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(IntegrationError::InvalidUrl(
            "Host URL must not embed credentials.".to_string(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(IntegrationError::InvalidUrl(
            "Host URL must not contain query parameters or fragments.".to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| IntegrationError::InvalidUrl("Host URL must include a host.".to_string()))?;
    match parsed.scheme() {
        "https" => {}
        "http" if allow_http_loopback && is_loopback_host(host) => {}
        "http" => {
            return Err(IntegrationError::InvalidUrl(
                "Only HTTPS URLs are allowed for remote hosts.".to_string(),
            ));
        }
        other => {
            return Err(IntegrationError::InvalidUrl(format!(
                "Unsupported URL scheme `{other}`."
            )));
        }
    }

    let mut normalized = parsed;
    let trimmed_path = normalized.path().trim_end_matches('/').to_string();
    normalized.set_path(&trimmed_path);
    Ok(normalized)
}

/// Generates a unique, keychain-safe connection ID for a self-managed GitLab instance.
pub fn new_gitlab_connection_id() -> String {
    format!("gitlab:{}", uuid::Uuid::new_v4().simple())
}

/// Extracts and validates the SSH hostname from an HTTPS provider base URL.
pub fn extract_ssh_host(base_url: &str) -> Result<String, IntegrationError> {
    let url = normalize_base_url(base_url, false)?;
    let host = url
        .host_str()
        .ok_or_else(|| IntegrationError::InvalidUrl("Missing host.".to_string()))?;
    let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    gitcomet_core::auth::ssh_config::normalize_and_validate_ssh_host(unbracketed)
        .map_err(|err| IntegrationError::InvalidUrl(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_token_redacts_in_debug() {
        let token = SecretToken::new("ghp_super_secret_value_12345").unwrap();
        let debug = format!("{token:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("ghp_super_secret_value_12345"));
    }

    #[test]
    fn normalize_base_url_rejects_insecure_and_credentialed_urls() {
        assert!(normalize_base_url("http://gitlab.example.com", false).is_err());
        assert!(normalize_base_url("http://gitlab.example.com", true).is_err());
        assert!(normalize_base_url("file:///etc/passwd", true).is_err());
        assert!(normalize_base_url("https://user:pass@gitlab.example.com", false).is_err());
        assert!(normalize_base_url("https://gitlab.example.com?foo=bar", false).is_err());

        let https = normalize_base_url("https://gitlab.example.com///", false).unwrap();
        assert_eq!(https.as_str(), "https://gitlab.example.com/");

        let loopback = normalize_base_url("http://127.0.0.1:8080/", true).unwrap();
        assert_eq!(loopback.as_str(), "http://127.0.0.1:8080/");
    }
}
