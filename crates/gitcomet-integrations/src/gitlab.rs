//! Self-managed GitLab REST API v4, PAT, and optional OAuth 2.0 PKCE client.

use crate::http::{self, HttpConfig, HttpTransport};
use crate::{
    AuthMethod, IntegrationError, IntegrationUser, ProviderKind, RemoteRepository, SecretToken,
    UploadedSshKey, normalize_base_url,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

pub const DEFAULT_GITLAB_OAUTH_SCOPE: &str = "api read_user";

#[derive(Debug, Deserialize)]
struct GitLabUserPayload {
    id: u64,
    username: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    web_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitLabSshKeyPayload {
    id: u64,
    title: String,
    key: String,
}

#[derive(Debug, Deserialize)]
struct GitLabProjectPayload {
    id: u64,
    name: String,
    path_with_namespace: String,
    description: Option<String>,
    ssh_url_to_repo: String,
    http_url_to_repo: String,
    web_url: String,
    #[serde(default)]
    visibility: Option<String>,
    default_branch: Option<String>,
    last_activity_at: Option<String>,
}

#[derive(Deserialize)]
struct GitLabOAuthTokenPayload {
    access_token: String,
}

#[derive(Clone, Eq, PartialEq)]
pub struct GitLabPkceFlow {
    pub authorization_url: String,
    pub state: String,
    pub code_verifier: String,
    pub redirect_uri: String,
}

impl std::fmt::Debug for GitLabPkceFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLabPkceFlow")
            .field("authorization_url", &"<redacted>")
            .field("state", &"<redacted>")
            .field("code_verifier", &"<redacted>")
            .field("redirect_uri", &self.redirect_uri)
            .finish()
    }
}

pub struct GitLabPkceSession {
    pub flow: GitLabPkceFlow,
    listener: TcpListener,
}

impl GitLabPkceSession {
    /// Waits on the ephemeral loopback listener for the OAuth redirect callback,
    /// validates the CSRF `state` token strictly, ignores stray browser probes
    /// (empty preconnects, `/favicon.ico`, forged states), and returns once a
    /// matching callback arrives, `cancel` is tripped, or `timeout` elapses.
    pub fn wait_for_code(
        self,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<String, IntegrationError> {
        wait_for_pkce_callback(self.listener, &self.flow.state, timeout, cancel)
    }
}

fn base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut idx = 0;
    while idx + 3 <= bytes.len() {
        let n =
            ((bytes[idx] as u32) << 16) | ((bytes[idx + 1] as u32) << 8) | (bytes[idx + 2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
        idx += 3;
    }
    match bytes.len() - idx {
        1 => {
            let n = (bytes[idx] as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        }
        2 => {
            let n = ((bytes[idx] as u32) << 16) | ((bytes[idx + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
    out
}

/// Computes the RFC 7636 S256 PKCE code challenge from `code_verifier`.
pub fn build_pkce_challenge(code_verifier: &str) -> String {
    let digest = Sha256::digest(code_verifier.as_bytes());
    base64url_no_pad(&digest)
}

fn random_pkce_secret() -> String {
    let mut raw = Vec::with_capacity(32);
    raw.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    raw.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    base64url_no_pad(&raw)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Eq, PartialEq)]
enum CallbackDisposition {
    Ignored,
    StateMismatch,
    Complete(Result<String, IntegrationError>),
}

#[cfg(test)]
pub(crate) fn parse_callback_request(
    request_line: &str,
    expected_state: &str,
) -> Result<String, IntegrationError> {
    match classify_callback_request(request_line, expected_state) {
        CallbackDisposition::Complete(res) => res,
        CallbackDisposition::StateMismatch => Err(IntegrationError::OAuthStateMismatch),
        CallbackDisposition::Ignored => Err(IntegrationError::Http(
            "Unexpected OAuth callback request.".to_string(),
        )),
    }
}

fn classify_callback_request(request_line: &str, expected_state: &str) -> CallbackDisposition {
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if method != "GET" || target.is_empty() {
        return CallbackDisposition::Ignored;
    }
    let Ok(parsed) = Url::parse(&format!("http://127.0.0.1{target}")) else {
        return CallbackDisposition::Ignored;
    };
    if parsed.path() != "/callback" {
        return CallbackDisposition::Ignored;
    }
    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            _ => {}
        }
    }
    // Always verify CSRF `state` BEFORE inspecting `error` or `code` so a
    // third-party page cannot abort a sign-in via `?error=access_denied`.
    let Some(received_state) = state else {
        return CallbackDisposition::StateMismatch;
    };
    if !constant_time_eq(&received_state, expected_state) {
        return CallbackDisposition::StateMismatch;
    }
    if let Some(err) = error {
        if err == "access_denied" {
            return CallbackDisposition::Complete(Err(IntegrationError::DeviceFlowAccessDenied));
        }
        return CallbackDisposition::Complete(Err(IntegrationError::Http(format!(
            "OAuth error: {err}"
        ))));
    }
    match code.filter(|c| !c.is_empty()) {
        Some(code) => CallbackDisposition::Complete(Ok(code)),
        None => CallbackDisposition::Complete(Err(IntegrationError::Http(
            "OAuth callback did not include an authorization code.".to_string(),
        ))),
    }
}

fn read_request_line(stream: &mut std::net::TcpStream) -> String {
    const MAX_LINE_BYTES: usize = 8192;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while buf.len() < MAX_LINE_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(MAX_LINE_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
                if buf.windows(2).any(|w| w == b"\r\n") || buf.contains(&b'\n') {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn wait_for_pkce_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<String, IntegrationError> {
    listener
        .set_nonblocking(true)
        .map_err(|err| IntegrationError::Io(err.to_string()))?;
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(IntegrationError::DeviceFlowAccessDenied);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let request_line = read_request_line(&mut stream);
                if request_line.is_empty() {
                    // Ignore browser preconnect sockets without aborting login.
                    continue;
                }
                let disposition = classify_callback_request(&request_line, expected_state);
                let (status, body) = match &disposition {
                    CallbackDisposition::Complete(Ok(_)) => (
                        "200 OK",
                        "<html><body><h3>RevWeave</h3><p>Authorization received. You may close this tab.</p></body></html>",
                    ),
                    CallbackDisposition::Ignored => (
                        "404 Not Found",
                        "<html><body><p>Not found.</p></body></html>",
                    ),
                    CallbackDisposition::StateMismatch | CallbackDisposition::Complete(Err(_)) => (
                        "400 Bad Request",
                        "<html><body><h3>RevWeave</h3><p>Authorization failed. Return to RevWeave for details.</p></body></html>",
                    ),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.flush();
                if let CallbackDisposition::Complete(result) = disposition {
                    return result;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(IntegrationError::DeviceFlowExpired);
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(err) => return Err(IntegrationError::Io(err.to_string())),
        }
    }
}

#[derive(Clone)]
pub struct GitLabClient {
    base_url: Url,
    transport: Arc<dyn HttpTransport>,
}

impl GitLabClient {
    pub fn new(
        base_url: &str,
        http_config: &HttpConfig,
        allow_http_loopback: bool,
    ) -> Result<Self, IntegrationError> {
        let base_url = normalize_base_url(base_url, allow_http_loopback)?;
        let bypass_proxy = base_url.host_str().is_some_and(crate::is_loopback_host);
        let transport = http::default_transport(http_config, bypass_proxy)?;
        Ok(Self {
            base_url,
            transport,
        })
    }

    pub fn with_transport(
        base_url: &str,
        transport: Arc<dyn HttpTransport>,
        allow_http_loopback: bool,
    ) -> Result<Self, IntegrationError> {
        let base_url = normalize_base_url(base_url, allow_http_loopback)?;
        Ok(Self {
            base_url,
            transport,
        })
    }

    pub fn base_url(&self) -> &str {
        self.base_url.as_str().trim_end_matches('/')
    }

    fn api_url(&self, suffix: &str) -> String {
        format!(
            "{}/api/v4/{}",
            self.base_url(),
            suffix.trim_start_matches('/')
        )
    }

    fn host_name(&self) -> String {
        self.base_url
            .host_str()
            .unwrap_or("gitlab.local")
            .to_ascii_lowercase()
    }

    fn auth_header(token: &SecretToken, auth_method: AuthMethod) -> (&'static str, String) {
        match auth_method {
            AuthMethod::GitLabOAuthPkce | AuthMethod::GitHubDeviceFlow => {
                ("Authorization", format!("Bearer {}", token.expose_secret()))
            }
            AuthMethod::PersonalAccessToken => ("PRIVATE-TOKEN", token.expose_secret().to_string()),
        }
    }

    pub fn start_pkce_loopback(
        &self,
        client_id: &str,
        scope: &str,
    ) -> Result<GitLabPkceSession, IntegrationError> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(IntegrationError::InvalidInput(
                "GitLab OAuth Application ID is required for PKCE sign-in.".to_string(),
            ));
        }
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|err| IntegrationError::Io(format!("Failed to bind loopback port: {err}")))?;
        let port = listener
            .local_addr()
            .map_err(|err| IntegrationError::Io(err.to_string()))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let state = random_pkce_secret();
        let code_verifier = random_pkce_secret();
        let code_challenge = build_pkce_challenge(&code_verifier);

        let mut auth_url = Url::parse(&format!("{}/oauth/authorize", self.base_url()))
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

        Ok(GitLabPkceSession {
            flow: GitLabPkceFlow {
                authorization_url: auth_url.into(),
                state,
                code_verifier,
                redirect_uri,
            },
            listener,
        })
    }

    pub fn exchange_pkce_code(
        &self,
        client_id: &str,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<SecretToken, IntegrationError> {
        let url = format!("{}/oauth/token", self.base_url());
        let resp = self.transport.post_form(
            &url,
            &[],
            &[
                ("client_id", client_id.trim()),
                ("code", code),
                ("grant_type", "authorization_code"),
                ("redirect_uri", redirect_uri),
                ("code_verifier", code_verifier),
            ],
        )?;
        http::map_status_error(&resp)?;
        let payload: GitLabOAuthTokenPayload = resp.json()?;
        SecretToken::new(payload.access_token)
    }

    pub fn verify_token(
        &self,
        token: &SecretToken,
        auth_method: AuthMethod,
    ) -> Result<IntegrationUser, IntegrationError> {
        let (header_name, header_val) = Self::auth_header(token, auth_method);
        let url = self.api_url("user");
        let resp = self
            .transport
            .get_json(&url, &[(header_name, &header_val)])?;
        http::map_status_error(&resp)?;
        let user: GitLabUserPayload = resp.json()?;
        Ok(IntegrationUser {
            id: user.id.to_string(),
            username: user.username,
            display_name: user.name,
            email: user.email,
            avatar_url: user.avatar_url,
            profile_url: user.web_url,
        })
    }

    pub fn add_ssh_key(
        &self,
        token: &SecretToken,
        auth_method: AuthMethod,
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
        let (header_name, header_val) = Self::auth_header(token, auth_method);
        let url = self.api_url("user/keys");
        let body = serde_json::json!({
            "title": title,
            "key": public_key,
        });
        let resp = self
            .transport
            .post_json(&url, &[(header_name, &header_val)], &body)?;
        http::map_status_error(&resp)?;
        let key: GitLabSshKeyPayload = resp.json()?;
        Ok(UploadedSshKey {
            id: key.id.to_string(),
            title: key.title,
            key: key.key,
        })
    }

    pub fn list_ssh_keys(
        &self,
        token: &SecretToken,
        auth_method: AuthMethod,
    ) -> Result<Vec<UploadedSshKey>, IntegrationError> {
        let (header_name, header_val) = Self::auth_header(token, auth_method);
        let url = self.api_url("user/keys?per_page=100");
        let resp = self
            .transport
            .get_json(&url, &[(header_name, &header_val)])?;
        http::map_status_error(&resp)?;
        let keys: Vec<GitLabSshKeyPayload> = resp.json()?;
        Ok(keys
            .into_iter()
            .map(|k| UploadedSshKey {
                id: k.id.to_string(),
                title: k.title,
                key: k.key,
            })
            .collect())
    }

    pub fn search_projects(
        &self,
        token: &SecretToken,
        auth_method: AuthMethod,
        connection_id: &str,
        query: &str,
        per_page: usize,
    ) -> Result<Vec<RemoteRepository>, IntegrationError> {
        let per_page = per_page.clamp(1, 100);
        let (header_name, header_val) = Self::auth_header(token, auth_method);
        let trimmed = query.trim();
        let url = if trimmed.is_empty() {
            self.api_url(&format!(
                "projects?membership=true&simple=true&order_by=last_activity_at&sort=desc&per_page={per_page}"
            ))
        } else {
            let encoded = utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string();
            self.api_url(&format!(
                "projects?membership=true&simple=true&order_by=last_activity_at&sort=desc&per_page={per_page}&search={encoded}"
            ))
        };
        let resp = self
            .transport
            .get_json(&url, &[(header_name, &header_val)])?;
        http::map_status_error(&resp)?;
        let projects: Vec<GitLabProjectPayload> = resp.json()?;
        let host = self.host_name();
        Ok(projects
            .into_iter()
            .map(|p| RemoteRepository {
                id: p.id.to_string(),
                name: p.name,
                full_name: p.path_with_namespace,
                description: p.description,
                ssh_url: p.ssh_url_to_repo,
                https_url: p.http_url_to_repo,
                web_url: p.web_url,
                private: p.visibility.as_deref() != Some("public"),
                default_branch: p.default_branch,
                updated_at: p.last_activity_at,
                provider: ProviderKind::GitLabSelfManaged,
                connection_id: connection_id.to_string(),
                host: host.clone(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::ApiResponse;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct FakeTransport {
        responses: Mutex<VecDeque<ApiResponse>>,
        headers: Mutex<Vec<Vec<(String, String)>>>,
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
                headers: Mutex::new(Vec::new()),
            })
        }

        fn pop(&self, headers: &[(&str, &str)]) -> Result<ApiResponse, IntegrationError> {
            self.headers.lock().unwrap().push(
                headers
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect(),
            );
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
            _url: &str,
            headers: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.pop(headers)
        }

        fn post_json(
            &self,
            _url: &str,
            headers: &[(&str, &str)],
            _body: &serde_json::Value,
        ) -> Result<ApiResponse, IntegrationError> {
            self.pop(headers)
        }

        fn post_form(
            &self,
            _url: &str,
            headers: &[(&str, &str)],
            _fields: &[(&str, &str)],
        ) -> Result<ApiResponse, IntegrationError> {
            self.pop(headers)
        }
    }

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        // RFC 7636 Appendix B test vector.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(build_pkce_challenge(verifier), expected);
    }

    #[test]
    fn pkce_callback_parser_enforces_csrf_state_and_method() {
        assert_eq!(
            parse_callback_request("GET /callback?code=abc&state=forged HTTP/1.1", "expected"),
            Err(IntegrationError::OAuthStateMismatch)
        );
        assert_eq!(
            parse_callback_request("GET /callback?error=access_denied HTTP/1.1", "expected"),
            Err(IntegrationError::OAuthStateMismatch)
        );
        assert_eq!(
            parse_callback_request(
                "GET /callback?error=access_denied&state=forged HTTP/1.1",
                "expected"
            ),
            Err(IntegrationError::OAuthStateMismatch)
        );
        assert!(
            parse_callback_request(
                "GET /callback-evil?code=a&state=expected HTTP/1.1",
                "expected"
            )
            .is_err()
        );
        assert_eq!(
            parse_callback_request("GET /callback?code=abc HTTP/1.1", "expected"),
            Err(IntegrationError::OAuthStateMismatch)
        );
        assert_eq!(
            parse_callback_request(
                "GET /callback?error=access_denied&state=expected HTTP/1.1",
                "expected"
            ),
            Err(IntegrationError::DeviceFlowAccessDenied)
        );
        assert!(
            parse_callback_request(
                "POST /callback?code=abc&state=expected HTTP/1.1",
                "expected"
            )
            .is_err()
        );
        assert_eq!(
            parse_callback_request(
                "GET /callback?code=good_code_99&state=expected HTTP/1.1",
                "expected"
            )
            .unwrap(),
            "good_code_99"
        );
    }

    #[test]
    fn pat_verifies_user_uploads_key_and_searches_projects() {
        let transport = FakeTransport::new(vec![
            (
                200,
                r#"{"id":7,"username":"devrune","name":"Dev Rune","email":"dev@corp.local","avatar_url":null,"web_url":"https://gitlab.corp.local/devrune"}"#,
            ),
            (
                201,
                r#"{"id":99,"title":"RevWeave","key":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGitLab"}"#,
            ),
            (
                200,
                r#"[{"id":101,"name":"mobile-app","path_with_namespace":"team/mobile-app","description":"Android client","ssh_url_to_repo":"git@gitlab.corp.local:team/mobile-app.git","http_url_to_repo":"https://gitlab.corp.local/team/mobile-app.git","web_url":"https://gitlab.corp.local/team/mobile-app","visibility":"private","default_branch":"main","last_activity_at":"2026-12-16T01:00:00Z"}]"#,
            ),
        ]);

        let client =
            GitLabClient::with_transport("https://gitlab.corp.local", transport.clone(), false)
                .unwrap();
        let token = SecretToken::new("glpat-corp-secret").unwrap();

        let user = client
            .verify_token(&token, AuthMethod::PersonalAccessToken)
            .unwrap();
        assert_eq!(user.username, "devrune");

        let key = client
            .add_ssh_key(
                &token,
                AuthMethod::PersonalAccessToken,
                "RevWeave",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGitLab",
            )
            .unwrap();
        assert_eq!(key.id, "99");

        let projects = client
            .search_projects(
                &token,
                AuthMethod::PersonalAccessToken,
                "gl-1",
                "mobile",
                20,
            )
            .unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].full_name, "team/mobile-app");
        assert!(projects[0].private);

        let recorded_headers = transport.headers.lock().unwrap();
        assert!(
            recorded_headers[0]
                .iter()
                .any(|(k, v)| k == "PRIVATE-TOKEN" && v == "glpat-corp-secret")
        );
    }

    #[test]
    fn oauth_pkce_exchanges_code_and_uses_bearer_header() {
        let transport = FakeTransport::new(vec![
            (200, r#"{"access_token":"gl_oauth_tok_77"}"#),
            (
                200,
                r#"{"id":8,"username":"alice","name":"Alice","email":null,"avatar_url":null,"web_url":null}"#,
            ),
        ]);
        let client =
            GitLabClient::with_transport("https://gitlab.corp.local", transport.clone(), false)
                .unwrap();

        let token = client
            .exchange_pkce_code(
                "app-1",
                "code-123",
                "verifier-123",
                "http://127.0.0.1:4321/callback",
            )
            .unwrap();
        assert_eq!(token.expose_secret(), "gl_oauth_tok_77");

        let user = client
            .verify_token(&token, AuthMethod::GitLabOAuthPkce)
            .unwrap();
        assert_eq!(user.username, "alice");

        let recorded_headers = transport.headers.lock().unwrap();
        assert!(
            recorded_headers[1]
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer gl_oauth_tok_77")
        );
    }
}
