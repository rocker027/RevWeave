//! Shared OAuth 2.0 Authorization Code + PKCE loopback helpers.

use crate::IntegrationError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

#[derive(Clone, Eq, PartialEq)]
pub struct PkceFlow {
    pub authorization_url: String,
    pub state: String,
    pub code_verifier: String,
    pub redirect_uri: String,
}

impl std::fmt::Debug for PkceFlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PkceFlow")
            .field("authorization_url", &"<redacted>")
            .field("state", &"<redacted>")
            .field("code_verifier", &"<redacted>")
            .field("redirect_uri", &self.redirect_uri)
            .finish()
    }
}

pub struct PkceSession {
    pub flow: PkceFlow,
    listener: TcpListener,
}

impl PkceSession {
    pub fn from_parts(flow: PkceFlow, listener: TcpListener) -> Self {
        Self { flow, listener }
    }

    pub fn wait_for_code(
        self,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<String, IntegrationError> {
        wait_for_pkce_callback(self.listener, &self.flow.state, timeout, cancel)
    }
}

pub fn bind_loopback_callback() -> Result<(TcpListener, String), IntegrationError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|err| IntegrationError::Io(format!("Failed to bind loopback port: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| IntegrationError::Io(err.to_string()))?
        .port();
    Ok((listener, format!("http://127.0.0.1:{port}/callback")))
}

pub fn new_pkce_secrets() -> (String, String, String) {
    let state = random_pkce_secret();
    let code_verifier = random_pkce_secret();
    let code_challenge = build_pkce_challenge(&code_verifier);
    (state, code_verifier, code_challenge)
}

pub fn validate_loopback_redirect_uri(raw: &str) -> Result<(), IntegrationError> {
    let uri = Url::parse(raw.trim()).map_err(|err| {
        IntegrationError::InvalidUrl(format!("Invalid OAuth redirect URI: {err}"))
    })?;
    if uri.scheme() != "http"
        || uri.host_str() != Some("127.0.0.1")
        || uri.path() != "/callback"
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.query().is_some()
        || uri.fragment().is_some()
        || uri.port().is_none()
    {
        return Err(IntegrationError::InvalidUrl(
            "OAuth redirect URI must be http://127.0.0.1:<port>/callback.".to_string(),
        ));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_redirect_uri_rejects_non_loopback_and_localhost() {
        assert!(validate_loopback_redirect_uri("http://127.0.0.1:4321/callback").is_ok());
        assert!(validate_loopback_redirect_uri("http://localhost:4321/callback").is_err());
        assert!(validate_loopback_redirect_uri("https://127.0.0.1:4321/callback").is_err());
        assert!(validate_loopback_redirect_uri("http://evil.example/callback").is_err());
        assert!(validate_loopback_redirect_uri("http://127.0.0.1:4321/callback?next=x").is_err());
        assert!(
            validate_loopback_redirect_uri("http://user:pass@127.0.0.1:4321/callback").is_err()
        );
    }
}
