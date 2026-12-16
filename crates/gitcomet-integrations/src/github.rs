//! GitHub REST API and OAuth Device Flow client.

use crate::http::{self, HttpConfig, HttpTransport};
use crate::{
    IntegrationError, IntegrationUser, ProviderKind, RemoteRepository, SecretToken, UploadedSshKey,
    normalize_base_url,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::Arc;
use url::Url;

pub const DEFAULT_GITHUB_WEB_BASE: &str = "https://github.com";
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
pub const DEFAULT_GITHUB_DEVICE_SCOPE: &str = "repo read:user admin:public_key";
pub const GITHUB_CLIENT_ID_ENV: &str = "REVWEAVE_GITHUB_OAUTH_CLIENT_ID";

/// Returns the configured GitHub OAuth App `client_id` if provided via environment.
pub fn default_github_client_id() -> Option<String> {
    std::env::var(GITHUB_CLIENT_ID_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[derive(Clone, Eq, PartialEq, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "default_poll_interval")]
    pub interval: u64,
}

impl std::fmt::Debug for DeviceCodeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceCodeResponse")
            .field("device_code", &"<redacted>")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

fn default_poll_interval() -> u64 {
    5
}

#[derive(Deserialize)]
struct DeviceTokenPayload {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
    interval: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GitHubUserPayload {
    id: u64,
    login: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubSshKeyPayload {
    id: u64,
    title: String,
    key: String,
}

#[derive(Debug, Deserialize)]
struct GitHubRepoPayload {
    id: u64,
    name: String,
    full_name: String,
    description: Option<String>,
    ssh_url: String,
    clone_url: String,
    html_url: String,
    private: bool,
    default_branch: Option<String>,
    updated_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubSearchReposPayload {
    items: Vec<GitHubRepoPayload>,
}

#[derive(Clone)]
pub struct GitHubClient {
    web_base: Url,
    api_base: Url,
    transport: Arc<dyn HttpTransport>,
}

impl GitHubClient {
    pub fn default_public(http_config: &HttpConfig) -> Result<Self, IntegrationError> {
        Self::new(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            http_config,
            false,
        )
    }

    pub fn new(
        web_base: &str,
        api_base: &str,
        http_config: &HttpConfig,
        allow_http_loopback: bool,
    ) -> Result<Self, IntegrationError> {
        let web_base = normalize_base_url(web_base, allow_http_loopback)?;
        let api_base = normalize_base_url(api_base, allow_http_loopback)?;
        let bypass_proxy = web_base.host_str().is_some_and(crate::is_loopback_host)
            || api_base.host_str().is_some_and(crate::is_loopback_host);
        let transport = http::default_transport(http_config, bypass_proxy)?;
        Ok(Self {
            web_base,
            api_base,
            transport,
        })
    }

    pub fn with_transport(
        web_base: &str,
        api_base: &str,
        transport: Arc<dyn HttpTransport>,
        allow_http_loopback: bool,
    ) -> Result<Self, IntegrationError> {
        let web_base = normalize_base_url(web_base, allow_http_loopback)?;
        let api_base = normalize_base_url(api_base, allow_http_loopback)?;
        Ok(Self {
            web_base,
            api_base,
            transport,
        })
    }

    fn web_url(&self, suffix: &str) -> String {
        format!(
            "{}/{}",
            self.web_base.as_str().trim_end_matches('/'),
            suffix.trim_start_matches('/')
        )
    }

    fn api_url(&self, suffix: &str) -> String {
        format!(
            "{}/{}",
            self.api_base.as_str().trim_end_matches('/'),
            suffix.trim_start_matches('/')
        )
    }

    fn host_name(&self) -> String {
        self.web_base
            .host_str()
            .unwrap_or("github.com")
            .to_ascii_lowercase()
    }

    pub fn start_device_flow(
        &self,
        client_id: &str,
        scope: &str,
    ) -> Result<DeviceCodeResponse, IntegrationError> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "GitHub OAuth Client ID is required for Device Flow.".to_string(),
            ));
        }
        let url = self.web_url("login/device/code");
        let resp =
            self.transport
                .post_form(&url, &[], &[("client_id", client_id), ("scope", scope)])?;
        http::map_status_error(&resp)?;
        let parsed: DeviceCodeResponse = resp.json()?;
        self.validate_verification_uri(&parsed.verification_uri)?;
        Ok(parsed)
    }

    fn validate_verification_uri(&self, raw: &str) -> Result<(), IntegrationError> {
        let uri = Url::parse(raw.trim()).map_err(|err| {
            IntegrationError::InvalidUrl(format!("Invalid GitHub verification URI: {err}"))
        })?;
        if !uri.username().is_empty() || uri.password().is_some() {
            return Err(IntegrationError::InvalidUrl(
                "GitHub verification URI must not contain credentials.".to_string(),
            ));
        }
        let same_origin = uri.scheme() == self.web_base.scheme()
            && uri.host_str().map(|h| h.to_ascii_lowercase())
                == self.web_base.host_str().map(|h| h.to_ascii_lowercase())
            && uri.port_or_known_default() == self.web_base.port_or_known_default();
        if !same_origin {
            return Err(IntegrationError::InvalidUrl(
                "GitHub verification URI origin does not match configured GitHub host.".to_string(),
            ));
        }
        Ok(())
    }

    pub fn poll_device_flow_once(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<SecretToken, IntegrationError> {
        let url = self.web_url("login/oauth/access_token");
        let resp = self.transport.post_form(
            &url,
            &[],
            &[
                ("client_id", client_id.trim()),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        http::map_status_error(&resp)?;
        let payload: DeviceTokenPayload = resp.json()?;
        if let Some(token) = payload.access_token {
            return SecretToken::new(token);
        }
        match payload.error.as_deref() {
            Some("authorization_pending") => Err(IntegrationError::DeviceFlowPending),
            Some("slow_down") => Err(IntegrationError::DeviceFlowSlowDown {
                interval_secs: payload.interval.unwrap_or(10),
            }),
            Some("expired_token") => Err(IntegrationError::DeviceFlowExpired),
            Some("access_denied") => Err(IntegrationError::DeviceFlowAccessDenied),
            Some(other) => {
                let desc = payload
                    .error_description
                    .unwrap_or_else(|| other.to_string());
                Err(IntegrationError::Http(desc))
            }
            None => Err(IntegrationError::Json(
                "GitHub device token response contained neither access_token nor error."
                    .to_string(),
            )),
        }
    }

    fn auth_headers(auth_header: &str) -> [(&'static str, &str); 2] {
        [
            ("Authorization", auth_header),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ]
    }

    pub fn verify_token(&self, token: &SecretToken) -> Result<IntegrationUser, IntegrationError> {
        let auth = format!("Bearer {}", token.expose_secret());
        let url = self.api_url("user");
        let resp = self.transport.get_json(&url, &Self::auth_headers(&auth))?;
        http::map_status_error(&resp)?;
        let user: GitHubUserPayload = resp.json()?;
        Ok(IntegrationUser {
            id: user.id.to_string(),
            username: user.login,
            display_name: user.name,
            email: user.email,
            avatar_url: user.avatar_url,
            profile_url: user.html_url,
        })
    }

    pub fn add_ssh_key(
        &self,
        token: &SecretToken,
        title: &str,
        public_key: &str,
    ) -> Result<UploadedSshKey, IntegrationError> {
        let title = title.trim();
        let public_key = public_key.trim();
        if title.is_empty() || public_key.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "SSH key title and public key content are required.".to_string(),
            ));
        }
        let auth = format!("Bearer {}", token.expose_secret());
        let url = self.api_url("user/keys");
        let body = serde_json::json!({
            "title": title,
            "key": public_key,
        });
        let resp = self
            .transport
            .post_json(&url, &Self::auth_headers(&auth), &body)?;
        http::map_status_error(&resp)?;
        let key: GitHubSshKeyPayload = resp.json()?;
        Ok(UploadedSshKey {
            id: key.id.to_string(),
            title: key.title,
            key: key.key,
        })
    }

    pub fn list_ssh_keys(
        &self,
        token: &SecretToken,
    ) -> Result<Vec<UploadedSshKey>, IntegrationError> {
        let auth = format!("Bearer {}", token.expose_secret());
        let url = self.api_url("user/keys?per_page=100");
        let resp = self.transport.get_json(&url, &Self::auth_headers(&auth))?;
        http::map_status_error(&resp)?;
        let keys: Vec<GitHubSshKeyPayload> = resp.json()?;
        Ok(keys
            .into_iter()
            .map(|k| UploadedSshKey {
                id: k.id.to_string(),
                title: k.title,
                key: k.key,
            })
            .collect())
    }

    pub fn search_repositories(
        &self,
        token: &SecretToken,
        connection_id: &str,
        query: &str,
        per_page: usize,
    ) -> Result<Vec<RemoteRepository>, IntegrationError> {
        let per_page = per_page.clamp(1, 100);
        let auth = format!("Bearer {}", token.expose_secret());
        let headers = Self::auth_headers(&auth);
        let host = self.host_name();
        let trimmed = query.trim();

        let user_repos_url = self.api_url(&format!(
            "user/repos?sort=updated&direction=desc&per_page={per_page}&affiliation=owner,collaborator,organization_member"
        ));
        let user_resp = self.transport.get_json(&user_repos_url, &headers)?;
        http::map_status_error(&user_resp)?;
        let user_repos: Vec<GitHubRepoPayload> = user_resp.json()?;

        let map_repo = |repo: GitHubRepoPayload| RemoteRepository {
            id: repo.id.to_string(),
            name: repo.name,
            full_name: repo.full_name,
            description: repo.description,
            ssh_url: repo.ssh_url,
            https_url: repo.clone_url,
            web_url: repo.html_url,
            private: repo.private,
            default_branch: repo.default_branch,
            updated_at: repo.updated_at,
            provider: ProviderKind::GitHub,
            connection_id: connection_id.to_string(),
            host: host.clone(),
        };

        if trimmed.is_empty() {
            return Ok(user_repos.into_iter().map(map_repo).collect());
        }

        let needle = trimmed.to_ascii_lowercase();
        let mut seen_ids = HashSet::new();
        let mut results: Vec<RemoteRepository> = user_repos
            .into_iter()
            .filter(|repo| {
                repo.full_name.to_ascii_lowercase().contains(&needle)
                    || repo
                        .description
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(&needle))
            })
            .map(map_repo)
            .filter(|repo| seen_ids.insert(repo.id.clone()))
            .collect();

        // Also query GitHub's search endpoint so repositories outside the most
        // recently updated page are discoverable.
        let encoded = utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string();
        let search_url = self.api_url(&format!(
            "search/repositories?q={encoded}&sort=updated&per_page={per_page}"
        ));
        if let Ok(search_resp) = self.transport.get_json(&search_url, &headers)
            && http::map_status_error(&search_resp).is_ok()
            && let Ok(parsed) = search_resp.json::<GitHubSearchReposPayload>()
        {
            for repo in parsed.items {
                let mapped = map_repo(repo);
                if seen_ids.insert(mapped.id.clone()) {
                    results.push(mapped);
                }
            }
        }

        results.truncate(per_page);
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::ApiResponse;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        method: &'static str,
        url: String,
        headers: Vec<(String, String)>,
    }

    struct FakeTransport {
        responses: Mutex<VecDeque<ApiResponse>>,
        requests: Mutex<Vec<RecordedRequest>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<(u16, &str)>) -> Arc<Self> {
            Arc::new(Self {
                responses: Mutex::new(
                    responses
                        .into_iter()
                        .map(|(status, body)| ApiResponse {
                            status,
                            body: body.as_bytes().to_vec(),
                        })
                        .collect(),
                ),
                requests: Mutex::new(Vec::new()),
            })
        }

        fn record_and_pop(
            &self,
            method: &'static str,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.requests.lock().unwrap().push(RecordedRequest {
                method,
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
            });
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| IntegrationError::Http("unexpected extra request".to_string()))
        }
    }

    impl HttpTransport for FakeTransport {
        fn get_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.record_and_pop("GET", url, headers)
        }

        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _body: &serde_json::Value,
        ) -> Result<ApiResponse, IntegrationError> {
            self.record_and_pop("POST_JSON", url, headers)
        }

        fn post_form(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _fields: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.record_and_pop("POST_FORM", url, headers)
        }
    }

    #[test]
    fn device_flow_handles_pending_slowdown_expired_denied_and_success() {
        let transport = FakeTransport::new(vec![
            (
                200,
                r#"{"device_code":"dev-1","user_code":"ABCD-1234","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
            ),
            (200, r#"{"error":"authorization_pending"}"#),
            (200, r#"{"error":"slow_down","interval":10}"#),
            (200, r#"{"error":"expired_token"}"#),
            (200, r#"{"error":"access_denied"}"#),
            (200, r#"{"access_token":"gho_test_token_123"}"#),
        ]);

        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport,
            false,
        )
        .unwrap();
        let started = client
            .start_device_flow("client-123", DEFAULT_GITHUB_DEVICE_SCOPE)
            .unwrap();
        assert_eq!(started.user_code, "ABCD-1234");
        assert!(!format!("{started:?}").contains("dev-1"));

        assert_eq!(
            client.poll_device_flow_once("client-123", &started.device_code),
            Err(IntegrationError::DeviceFlowPending)
        );
        assert_eq!(
            client.poll_device_flow_once("client-123", &started.device_code),
            Err(IntegrationError::DeviceFlowSlowDown { interval_secs: 10 })
        );
        assert_eq!(
            client.poll_device_flow_once("client-123", &started.device_code),
            Err(IntegrationError::DeviceFlowExpired)
        );
        assert_eq!(
            client.poll_device_flow_once("client-123", &started.device_code),
            Err(IntegrationError::DeviceFlowAccessDenied)
        );
        let token = client
            .poll_device_flow_once("client-123", &started.device_code)
            .unwrap();
        assert_eq!(token.expose_secret(), "gho_test_token_123");
    }

    #[test]
    fn verifies_user_uploads_ssh_key_and_searches_repos_with_auth_headers() {
        let transport = FakeTransport::new(vec![
            (
                200,
                r#"{"id":42,"login":"rocker027","name":"Coors","email":"c@example.com","avatar_url":"https://avatars.example/1","html_url":"https://github.com/rocker027"}"#,
            ),
            (
                201,
                r#"{"id":77,"title":"RevWeave","key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest"}"#,
            ),
            (
                200,
                r#"[{"id":1,"name":"RevWeave","full_name":"rocker027/RevWeave","description":"Git client","ssh_url":"git@github.com:rocker027/RevWeave.git","clone_url":"https://github.com/rocker027/RevWeave.git","html_url":"https://github.com/rocker027/RevWeave","private":false,"default_branch":"master","updated_at":"2026-12-16T00:00:00Z"}]"#,
            ),
            (200, r#"{"items":[]}"#),
        ]);

        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport.clone(),
            false,
        )
        .unwrap();
        let token = SecretToken::new("ghp_valid_token").unwrap();

        let user = client.verify_token(&token).unwrap();
        assert_eq!(user.username, "rocker027");

        let uploaded = client
            .add_ssh_key(
                &token,
                "RevWeave",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest",
            )
            .unwrap();
        assert_eq!(uploaded.id, "77");

        let repos = client
            .search_repositories(&token, "gh-1", "revweave", 20)
            .unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].full_name, "rocker027/RevWeave");
        assert_eq!(repos[0].ssh_url, "git@github.com:rocker027/RevWeave.git");

        let recorded = transport.requests.lock().unwrap();
        assert_eq!(recorded[0].method, "GET");
        assert_eq!(recorded[0].url, "https://api.github.com/user");
        assert!(
            recorded[0]
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer ghp_valid_token")
        );
    }

    #[test]
    fn refuses_redirects_and_maps_unauthorized_and_rate_limit() {
        let transport = FakeTransport::new(vec![
            (302, ""),
            (401, r#"{"message":"Bad credentials"}"#),
            (403, r#"{"message":"API rate limit exceeded"}"#),
        ]);
        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport,
            false,
        )
        .unwrap();
        let token = SecretToken::new("ghp_secret").unwrap();

        let redirect_err = client.verify_token(&token).unwrap_err();
        assert!(matches!(redirect_err, IntegrationError::Http(msg) if msg.contains("redirect")));
        assert_eq!(
            client.verify_token(&token),
            Err(IntegrationError::Unauthorized)
        );
        assert_eq!(
            client.verify_token(&token),
            Err(IntegrationError::RateLimited)
        );
    }

    #[test]
    fn rejects_cross_origin_device_verification_uri() {
        let transport = FakeTransport::new(vec![(
            200,
            r#"{"device_code":"dev-1","user_code":"ABCD-1234","verification_uri":"https://evil.example/phish","expires_in":900,"interval":5}"#,
        )]);
        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport,
            false,
        )
        .unwrap();
        assert!(matches!(
            client.start_device_flow("client-123", DEFAULT_GITHUB_DEVICE_SCOPE),
            Err(IntegrationError::InvalidUrl(_))
        ));
    }
}
