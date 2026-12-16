//! Hardened HTTP client helper for GitHub and self-managed GitLab APIs.
//!
//! Disables automatic redirect following so bearer/PAT credentials are never
//! forwarded to a redirected third-party host, bounds response body sizes, and
//! supports optional per-connection custom CA PEM files for corporate
//! self-managed GitLab instances.

use crate::IntegrationError;
use serde::de::DeserializeOwned;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_API_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HttpConfig {
    pub ca_cert_path: Option<PathBuf>,
    pub timeout: Duration,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            ca_cert_path: None,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl ApiResponse {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, IntegrationError> {
        serde_json::from_slice(&self.body)
            .map_err(|err| IntegrationError::Json(format!("Failed to decode API JSON: {err}")))
    }

    pub fn error_message(&self) -> String {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&self.body) {
            if let Some(msg) = value.get("message").and_then(|v| v.as_str()) {
                return msg.to_string();
            }
            if let Some(msg) = value.get("error_description").and_then(|v| v.as_str()) {
                return msg.to_string();
            }
            if let Some(msg) = value.get("error").and_then(|v| v.as_str()) {
                return msg.to_string();
            }
        }
        format!("HTTP status {}", self.status)
    }
}

pub trait HttpTransport: Send + Sync {
    fn get_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<ApiResponse, IntegrationError>;

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &serde_json::Value,
    ) -> Result<ApiResponse, IntegrationError>;

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        fields: &[(&str, &str)],
    ) -> Result<ApiResponse, IntegrationError>;
}

pub(crate) fn user_agent() -> String {
    format!(
        "{}/{} ({}; {})",
        gitcomet_base::identity::current().display_name(),
        gitcomet_base::identity::current().version(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn resolve_ca_cert_path(explicit: Option<&Path>) -> Option<PathBuf> {
    explicit
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn load_pem_certs(path: &Path) -> Result<Vec<ureq::tls::Certificate<'static>>, IntegrationError> {
    let pem = std::fs::read(path).map_err(|err| {
        IntegrationError::Io(format!(
            "Failed to read custom CA certificate `{}`: {err}",
            path.display()
        ))
    })?;
    let mut certs = Vec::new();
    for item in ureq::tls::parse_pem(&pem) {
        let item = item.map_err(|err| {
            IntegrationError::InvalidInput(format!(
                "Invalid PEM certificate in `{}`: {err}",
                path.display()
            ))
        })?;
        if let ureq::tls::PemItem::Certificate(cert) = item {
            certs.push(cert.to_owned());
        }
    }
    if certs.is_empty() {
        return Err(IntegrationError::InvalidInput(format!(
            "No X.509 certificates found in `{}`.",
            path.display()
        )));
    }
    Ok(certs)
}

#[derive(Clone)]
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new(config: &HttpConfig, bypass_proxy: bool) -> Result<Self, IntegrationError> {
        let mut builder = ureq::Agent::config_builder()
            .timeout_global(Some(config.timeout))
            // Authenticated API requests must never automatically follow redirects
            // so credentials cannot leak to a different origin.
            .max_redirects(0)
            .http_status_as_error(false);

        if bypass_proxy {
            builder = builder.proxy(None);
        }

        if let Some(ca_path) = resolve_ca_cert_path(config.ca_cert_path.as_deref()) {
            let certs = load_pem_certs(&ca_path)?;
            let tls = ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::new_with_certs(&certs))
                .build();
            builder = builder.tls_config(tls);
        }

        Ok(Self {
            agent: builder.build().into(),
        })
    }
}

impl HttpTransport for UreqTransport {
    fn get_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<ApiResponse, IntegrationError> {
        let mut req = self
            .agent
            .get(url)
            .header("User-Agent", &user_agent())
            .header("Accept", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        execute_request(req.call())
    }

    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &serde_json::Value,
    ) -> Result<ApiResponse, IntegrationError> {
        let mut req = self
            .agent
            .post(url)
            .header("User-Agent", &user_agent())
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let payload = serde_json::to_vec(body)
            .map_err(|err| IntegrationError::Json(format!("Failed to encode JSON body: {err}")))?;
        execute_request(req.send(payload.as_slice()))
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        fields: &[(&str, &str)],
    ) -> Result<ApiResponse, IntegrationError> {
        let mut req = self
            .agent
            .post(url)
            .header("User-Agent", &user_agent())
            .header("Accept", "application/json");
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        execute_request(req.send_form(fields.iter().copied()))
    }
}

pub(crate) fn default_transport(
    config: &HttpConfig,
    bypass_proxy: bool,
) -> Result<Arc<dyn HttpTransport>, IntegrationError> {
    Ok(Arc::new(UreqTransport::new(config, bypass_proxy)?))
}

fn execute_request(
    call_result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<ApiResponse, IntegrationError> {
    let response = call_result.map_err(|err| IntegrationError::Http(err.to_string()))?;
    let status = response.status().as_u16();
    let body = read_bounded(response.into_body().into_reader(), MAX_API_RESPONSE_BYTES)?;
    Ok(ApiResponse { status, body })
}

fn read_bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>, IntegrationError> {
    let mut out = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|err| IntegrationError::Http(format!("Failed to read HTTP body: {err}")))?;
    if out.len() as u64 > limit {
        return Err(IntegrationError::Http(format!(
            "Response body exceeded the {limit} byte limit."
        )));
    }
    Ok(out)
}

pub(crate) fn map_status_error(response: &ApiResponse) -> Result<(), IntegrationError> {
    match response.status {
        200..=299 => Ok(()),
        401 => Err(IntegrationError::Unauthorized),
        403 => {
            let msg = response.error_message().to_ascii_lowercase();
            if msg.contains("rate limit") {
                Err(IntegrationError::RateLimited)
            } else {
                Err(IntegrationError::Forbidden)
            }
        }
        404 => Err(IntegrationError::NotFound),
        429 => Err(IntegrationError::RateLimited),
        300..=399 => Err(IntegrationError::Http(format!(
            "Refused redirect (HTTP {}) on authenticated API request.",
            response.status
        ))),
        _ => Err(IntegrationError::Http(response.error_message())),
    }
}
