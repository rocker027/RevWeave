//! GitHub REST API and OAuth Authorization Code + PKCE client.

use crate::http::{self, HttpConfig, HttpTransport};
use crate::oauth_pkce::{self, PkceFlow, PkceSession};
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
pub const DEFAULT_GITHUB_OAUTH_SCOPE: &str = "repo read:user admin:public_key";
pub const GITHUB_CLIENT_ID_ENV: &str = "REVWEAVE_GITHUB_OAUTH_CLIENT_ID";
pub const GITHUB_CLIENT_SECRET_ENV: &str = "REVWEAVE_GITHUB_OAUTH_CLIENT_SECRET";

pub fn default_github_client_id() -> Option<String> {
    std::env::var(GITHUB_CLIENT_ID_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn default_github_client_secret() -> Option<String> {
    std::env::var(GITHUB_CLIENT_SECRET_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[derive(Deserialize)]
struct GitHubOAuthTokenPayload {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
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

    pub fn start_pkce_loopback(
        &self,
        client_id: &str,
        scope: &str,
    ) -> Result<PkceSession, IntegrationError> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "GitHub OAuth Client ID is required for browser sign-in.".to_string(),
            ));
        }
        let (listener, redirect_uri) = oauth_pkce::bind_loopback_callback()?;
        let (state, code_verifier, code_challenge) = oauth_pkce::new_pkce_secrets();

        let mut auth_url = Url::parse(&self.web_url("login/oauth/authorize"))
            .map_err(|err| IntegrationError::InvalidUrl(err.to_string()))?;
        auth_url
            .query_pairs_mut()
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("state", &state)
            .append_pair("scope", scope)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        Ok(PkceSession::from_parts(
            PkceFlow {
                authorization_url: auth_url.into(),
                state,
                code_verifier,
                redirect_uri,
            },
            listener,
        ))
    }

    pub fn exchange_pkce_code(
        &self,
        client_id: &str,
        client_secret: &SecretToken,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<SecretToken, IntegrationError> {
        let client_id = client_id.trim();
        let code = code.trim();
        let code_verifier = code_verifier.trim();
        if client_id.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "GitHub OAuth Client ID is required for browser sign-in.".to_string(),
            ));
        }
        if code.is_empty() || code_verifier.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "GitHub OAuth authorization code and PKCE verifier are required.".to_string(),
            ));
        }
        oauth_pkce::validate_loopback_redirect_uri(redirect_uri)?;
        let url = self.web_url("login/oauth/access_token");
        let resp = self.transport.post_form(
            &url,
            &[],
            &[
                ("client_id", client_id),
                ("client_secret", client_secret.expose_secret()),
                ("code", code),
                ("grant_type", "authorization_code"),
                ("redirect_uri", redirect_uri),
                ("code_verifier", code_verifier),
            ],
        )?;
        http::map_status_error(&resp)?;
        let payload: GitHubOAuthTokenPayload = resp.json()?;
        if let Some(token) = payload.access_token {
            return SecretToken::new(token);
        }
        match payload.error.as_deref() {
            Some("incorrect_client_credentials") | Some("bad_verification_code") => {
                Err(IntegrationError::Unauthorized)
            }
            Some(other) => {
                let desc = payload
                    .error_description
                    .unwrap_or_else(|| other.to_string());
                Err(IntegrationError::Http(desc))
            }
            None => Err(IntegrationError::Json(
                "GitHub token response contained neither access_token nor error.".to_string(),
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
        fields: Vec<(String, String)>,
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
            fields: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.requests.lock().unwrap().push(RecordedRequest {
                method,
                url: url.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
                fields: fields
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
            self.record_and_pop("GET", url, headers, &[])
        }

        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            _body: &serde_json::Value,
        ) -> Result<ApiResponse, IntegrationError> {
            self.record_and_pop("POST_JSON", url, headers, &[])
        }

        fn post_form(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            fields: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.record_and_pop("POST_FORM", url, headers, fields)
        }
    }

    #[test]
    fn pkce_loopback_builds_github_authorize_url_and_redacts_debug() {
        let transport = FakeTransport::new(vec![]);
        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport,
            false,
        )
        .unwrap();
        let session = client
            .start_pkce_loopback("client-123", DEFAULT_GITHUB_OAUTH_SCOPE)
            .unwrap();
        let auth = Url::parse(&session.flow.authorization_url).unwrap();
        assert_eq!(auth.scheme(), "https");
        assert_eq!(auth.host_str(), Some("github.com"));
        assert_eq!(auth.path(), "/login/oauth/authorize");
        let pairs: Vec<(String, String)> = auth
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(
            pairs
                .iter()
                .any(|(k, v)| k == "client_id" && v == "client-123")
        );
        assert!(
            pairs
                .iter()
                .any(|(k, v)| k == "code_challenge_method" && v == "S256")
        );
        assert!(pairs.iter().any(|(k, _)| k == "code_challenge"));
        assert!(pairs.iter().any(|(k, v)| k == "redirect_uri"
            && v.starts_with("http://127.0.0.1:")
            && v.ends_with("/callback")));
        let debug = format!("{:?}", session.flow);
        assert!(!debug.contains(&session.flow.state));
        assert!(!debug.contains(&session.flow.code_verifier));
        assert!(
            client
                .start_pkce_loopback("  ", DEFAULT_GITHUB_OAUTH_SCOPE)
                .is_err()
        );
    }

    #[test]
    fn pkce_exchange_requires_secret_loopback_redirect_and_posts_verifier() {
        let transport = FakeTransport::new(vec![
            (200, r#"{"access_token":"gho_test_token_123"}"#),
            (200, r#"{"error":"incorrect_client_credentials"}"#),
            (302, ""),
        ]);
        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport.clone(),
            false,
        )
        .unwrap();
        let secret = SecretToken::new("gh_oauth_app_secret").unwrap();
        let debug = format!("{secret:?}");
        assert!(!debug.contains("gh_oauth_app_secret"));

        assert!(
            client
                .exchange_pkce_code(
                    "client-123",
                    &secret,
                    "code-1",
                    "verifier-1",
                    "http://evil.example/callback",
                )
                .is_err()
        );
        assert!(transport.requests.lock().unwrap().is_empty());

        let token = client
            .exchange_pkce_code(
                "client-123",
                &secret,
                "code-1",
                "verifier-1",
                "http://127.0.0.1:4321/callback",
            )
            .unwrap();
        assert_eq!(token.expose_secret(), "gho_test_token_123");
        assert!(!format!("{token:?}").contains("gho_test_token_123"));

        let recorded = transport.requests.lock().unwrap();
        assert_eq!(
            recorded[0].url,
            "https://github.com/login/oauth/access_token"
        );
        assert!(
            recorded[0]
                .fields
                .iter()
                .any(|(k, v)| k == "client_secret" && v == "gh_oauth_app_secret")
        );
        assert!(
            recorded[0]
                .fields
                .iter()
                .any(|(k, v)| k == "code_verifier" && v == "verifier-1")
        );
        assert!(
            recorded[0]
                .fields
                .iter()
                .any(|(k, v)| k == "grant_type" && v == "authorization_code")
        );
        drop(recorded);

        assert_eq!(
            client.exchange_pkce_code(
                "client-123",
                &secret,
                "code-2",
                "verifier-1",
                "http://127.0.0.1:4321/callback",
            ),
            Err(IntegrationError::Unauthorized)
        );
        let redirect_err = client
            .exchange_pkce_code(
                "client-123",
                &secret,
                "code-3",
                "verifier-1",
                "http://127.0.0.1:4321/callback",
            )
            .unwrap_err();
        assert!(matches!(redirect_err, IntegrationError::Http(msg) if msg.contains("redirect")));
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
    fn pkce_exchange_rejects_empty_code_without_http() {
        let transport = FakeTransport::new(vec![]);
        let client = GitHubClient::with_transport(
            DEFAULT_GITHUB_WEB_BASE,
            DEFAULT_GITHUB_API_BASE,
            transport.clone(),
            false,
        )
        .unwrap();
        let secret = SecretToken::new("gh_oauth_app_secret").unwrap();
        assert!(
            client
                .exchange_pkce_code(
                    "client-123",
                    &secret,
                    "",
                    "verifier-1",
                    "http://127.0.0.1:4321/callback",
                )
                .is_err()
        );
        assert!(transport.requests.lock().unwrap().is_empty());
    }
}
