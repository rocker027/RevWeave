//! OS keychain secret storage abstraction for integration tokens.
//!
//! Secrets are never written into `session.json`. Production code uses
//! [`OsKeychainStore`], which passes secrets over stdin (never command-line
//! arguments) to the platform's native keychain utility. Tests use
//! [`InMemorySecretStore`].

use crate::{IntegrationError, SecretToken};
use std::collections::BTreeMap;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
    fn store_secret(&self, account_key: &str, secret: &SecretToken)
    -> Result<(), IntegrationError>;
    fn load_secret(&self, account_key: &str) -> Result<Option<SecretToken>, IntegrationError>;
    fn delete_secret(&self, account_key: &str) -> Result<(), IntegrationError>;
}

pub fn validate_account_key(account_key: &str) -> Result<(), IntegrationError> {
    if account_key.is_empty() || account_key.len() > 128 || account_key.starts_with('-') {
        return Err(IntegrationError::InvalidInput(
            "Secret account key must be 1 to 128 characters and must not start with `-`."
                .to_string(),
        ));
    }
    let valid = account_key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'/' | b'-'));
    if !valid {
        return Err(IntegrationError::InvalidInput(
            "Secret account key contains disallowed characters.".to_string(),
        ));
    }
    Ok(())
}

#[derive(Default)]
pub struct InMemorySecretStore {
    entries: Mutex<BTreeMap<String, SecretToken>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn store_secret(
        &self,
        account_key: &str,
        secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        validate_account_key(account_key)?;
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(account_key.to_string(), secret.clone());
        Ok(())
    }

    fn load_secret(&self, account_key: &str) -> Result<Option<SecretToken>, IntegrationError> {
        validate_account_key(account_key)?;
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.get(account_key).cloned())
    }

    fn delete_secret(&self, account_key: &str) -> Result<(), IntegrationError> {
        validate_account_key(account_key)?;
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(account_key);
        Ok(())
    }
}

/// Platform-native keychain store.
#[derive(Clone, Debug)]
pub struct OsKeychainStore {
    service_name: String,
}

impl Default for OsKeychainStore {
    fn default() -> Self {
        Self::for_current_product()
    }
}

impl OsKeychainStore {
    pub fn for_current_product() -> Self {
        let dir_name = gitcomet_base::identity::current().directory_name();
        Self {
            service_name: format!("{dir_name}-integrations"),
        }
    }

    pub fn with_service_name(service_name: impl Into<String>) -> Result<Self, IntegrationError> {
        let service_name = service_name.into();
        validate_account_key(&service_name)?;
        Ok(Self { service_name })
    }

    pub fn service_name(&self) -> &str {
        &self.service_name
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    const SECURITY_BIN: &str = "/usr/bin/security";
    const ERR_SEC_ITEM_NOT_FOUND: i32 = 44;

    fn hex_encode(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn hex_decode(hex: &str) -> Option<Vec<u8>> {
        let (chunks, remainder) = hex.as_bytes().as_chunks::<2>();
        if !remainder.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let hi = (chunk[0] as char).to_digit(16)?;
            let lo = (chunk[1] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
        }
        Some(out)
    }

    /// Decodes `security find-generic-password -w` output.
    ///
    /// macOS `security` prints printable ASCII secrets verbatim, and only
    /// emits hex when the underlying bytes contain non-printable / non-ASCII
    /// bytes. Therefore we only adopt hex decoding when the decoded bytes
    /// actually contain at least one non-printable ASCII byte — preserving
    /// legitimate all-hex tokens (such as GitLab OAuth 64-char hex tokens).
    pub(crate) fn decode_macos_security_output(raw: &str) -> String {
        if raw.len() >= 2
            && raw.len().is_multiple_of(2)
            && raw.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some(bytes) = hex_decode(raw)
            && bytes.iter().any(|&b| !(0x20..=0x7e).contains(&b))
            && let Ok(candidate) = String::from_utf8(bytes)
            && !candidate.chars().any(char::is_control)
        {
            return candidate;
        }
        raw.to_string()
    }

    pub(super) fn store(
        service: &str,
        account_key: &str,
        secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        // Use interactive mode over stdin (`-i`) with hex-encoded `-X` so the
        // secret never appears in process arguments (`ps`) and arbitrary
        // characters cannot break command parsing.
        let mut child = Command::new(SECURITY_BIN)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                IntegrationError::SecretStore(format!(
                    "Failed to start macOS Keychain helper: {err}"
                ))
            })?;

        let hex_secret = hex_encode(secret.expose_secret().as_bytes());
        let line = format!(
            "add-generic-password -U -a \"{account_key}\" -s \"{service}\" -X {hex_secret}\n"
        );
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(line.as_bytes()).map_err(|err| {
                IntegrationError::SecretStore(format!(
                    "Failed to write to macOS Keychain helper: {err}"
                ))
            })?;
        }
        let output = child.wait_with_output().map_err(|err| {
            IntegrationError::SecretStore(format!("macOS Keychain helper failed: {err}"))
        })?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(IntegrationError::SecretStore(if detail.is_empty() {
                "Failed to save token in macOS Keychain.".to_string()
            } else {
                format!("Failed to save token in macOS Keychain: {detail}")
            }));
        }
        Ok(())
    }

    pub(super) fn load(
        service: &str,
        account_key: &str,
    ) -> Result<Option<SecretToken>, IntegrationError> {
        let output = Command::new(SECURITY_BIN)
            .args([
                "find-generic-password",
                "-a",
                account_key,
                "-s",
                service,
                "-w",
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|err| {
                IntegrationError::SecretStore(format!("Failed to read from macOS Keychain: {err}"))
            })?;

        if !output.status.success() {
            if output.status.code() == Some(ERR_SEC_ITEM_NOT_FOUND) {
                return Ok(None);
            }
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if detail.contains("could not be found") {
                return Ok(None);
            }
            return Err(IntegrationError::SecretStore(
                "Failed to read token from macOS Keychain.".to_string(),
            ));
        }

        let raw = String::from_utf8(output.stdout)
            .map_err(|_| {
                IntegrationError::SecretStore(
                    "macOS Keychain returned non-UTF-8 secret data.".to_string(),
                )
            })?
            .trim()
            .to_string();
        if raw.is_empty() {
            return Ok(None);
        }

        let decoded = decode_macos_security_output(&raw);
        SecretToken::new(decoded).map(Some)
    }

    pub(super) fn delete(service: &str, account_key: &str) -> Result<(), IntegrationError> {
        let output = Command::new(SECURITY_BIN)
            .args(["delete-generic-password", "-a", account_key, "-s", service])
            .stdin(Stdio::null())
            .output()
            .map_err(|err| {
                IntegrationError::SecretStore(format!(
                    "Failed to remove token from macOS Keychain: {err}"
                ))
            })?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if output.status.code() == Some(ERR_SEC_ITEM_NOT_FOUND)
                || detail.contains("could not be found")
            {
                return Ok(());
            }
            return Err(IntegrationError::SecretStore(
                "Failed to remove token from macOS Keychain.".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub(super) fn store(
        service: &str,
        account_key: &str,
        secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label=RevWeave Integration Token",
                "service",
                service,
                "account",
                account_key,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                IntegrationError::SecretStore(format!(
                    "Failed to run `secret-tool` (install libsecret-tools and ensure Secret Service is running): {err}"
                ))
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(secret.expose_secret().as_bytes())
                .map_err(|err| {
                    IntegrationError::SecretStore(format!(
                        "Failed to pass secret to `secret-tool`: {err}"
                    ))
                })?;
        }
        let output = child
            .wait_with_output()
            .map_err(|err| IntegrationError::SecretStore(format!("`secret-tool` failed: {err}")))?;
        if !output.status.success() {
            return Err(IntegrationError::SecretStore(
                "Failed to store token in Linux Secret Service.".to_string(),
            ));
        }
        Ok(())
    }

    pub(super) fn load(
        service: &str,
        account_key: &str,
    ) -> Result<Option<SecretToken>, IntegrationError> {
        let output = Command::new("secret-tool")
            .args(["lookup", "service", service, "account", account_key])
            .stdin(Stdio::null())
            .output()
            .map_err(|err| {
                IntegrationError::SecretStore(format!("Failed to run `secret-tool`: {err}"))
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr.is_empty() && output.stdout.is_empty() {
                return Ok(None);
            }
            return Err(IntegrationError::SecretStore(format!(
                "Linux Secret Service lookup failed: {stderr}"
            )));
        }
        let raw = String::from_utf8(output.stdout)
            .map_err(|_| {
                IntegrationError::SecretStore(
                    "Linux Secret Service returned non-UTF-8 secret.".to_string(),
                )
            })?
            .trim()
            .to_string();
        if raw.is_empty() {
            return Ok(None);
        }
        SecretToken::new(raw).map(Some)
    }

    pub(super) fn delete(service: &str, account_key: &str) -> Result<(), IntegrationError> {
        let output = Command::new("secret-tool")
            .args(["clear", "service", service, "account", account_key])
            .stdin(Stdio::null())
            .output()
            .map_err(|err| {
                IntegrationError::SecretStore(format!("Failed to run `secret-tool`: {err}"))
            })?;
        if !output.status.success() {
            return Err(IntegrationError::SecretStore(
                "Failed to clear token from Linux Secret Service.".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::Stdio;

    fn blob_path(service: &str, account_key: &str) -> Result<PathBuf, IntegrationError> {
        let dir = gitcomet_base::platform::dirs::state_dir()
            .ok_or_else(|| {
                IntegrationError::SecretStore("Could not resolve state directory.".to_string())
            })?
            .join("credentials");
        std::fs::create_dir_all(&dir).map_err(|err| IntegrationError::Io(err.to_string()))?;
        let mut hasher = Sha256::new();
        hasher.update(service.as_bytes());
        hasher.update(b"\0");
        hasher.update(account_key.as_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for b in digest {
            hex.push_str(&format!("{b:02x}"));
        }
        Ok(dir.join(format!("{hex}.dpapi")))
    }

    fn powershell_path() -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe")
    }

    fn dpapi_entropy_hex(service: &str, account_key: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(service.as_bytes());
        hasher.update(b"\0");
        hasher.update(account_key.as_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for b in digest {
            hex.push_str(&format!("{b:02x}"));
        }
        hex
    }

    pub(super) fn store(
        service: &str,
        account_key: &str,
        secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        let path = blob_path(service, account_key)?;
        let tmp_path = path.with_extension(format!("dpapi.{}.tmp", uuid::Uuid::new_v4().simple()));
        let entropy = dpapi_entropy_hex(service, account_key);
        let script = r#"
$ErrorActionPreference = 'Stop'
try {
    [Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
    $secret = [Console]::In.ReadToEnd()
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($secret)
    $entropy = [System.Text.Encoding]::UTF8.GetBytes($env:REVWEAVE_CRED_ENTROPY)
    Add-Type -AssemblyName System.Security
    $enc = [System.Security.Cryptography.ProtectedData]::Protect($bytes, $entropy, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)
    [System.IO.File]::WriteAllBytes($env:REVWEAVE_CRED_TMP_PATH, $enc)
    Move-Item -LiteralPath $env:REVWEAVE_CRED_TMP_PATH -Destination $env:REVWEAVE_CRED_PATH -Force
} catch {
    if (Test-Path -LiteralPath $env:REVWEAVE_CRED_TMP_PATH) { Remove-Item -LiteralPath $env:REVWEAVE_CRED_TMP_PATH -Force -ErrorAction SilentlyContinue }
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;
        let mut child = gitcomet_core::process::background_command(powershell_path());
        child
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("REVWEAVE_CRED_PATH", &path)
            .env("REVWEAVE_CRED_TMP_PATH", &tmp_path)
            .env("REVWEAVE_CRED_ENTROPY", &entropy)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut spawned = child.spawn().map_err(|err| {
            IntegrationError::SecretStore(format!("Failed to launch DPAPI helper: {err}"))
        })?;
        if let Some(mut stdin) = spawned.stdin.take() {
            stdin
                .write_all(secret.expose_secret().as_bytes())
                .map_err(|err| IntegrationError::SecretStore(err.to_string()))?;
        }
        let output = spawned
            .wait_with_output()
            .map_err(|err| IntegrationError::SecretStore(err.to_string()))?;
        if !output.status.success() {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(IntegrationError::SecretStore(
                "Failed to protect token with Windows DPAPI.".to_string(),
            ));
        }
        Ok(())
    }

    pub(super) fn load(
        service: &str,
        account_key: &str,
    ) -> Result<Option<SecretToken>, IntegrationError> {
        let path = blob_path(service, account_key)?;
        if !path.exists() {
            return Ok(None);
        }
        let entropy = dpapi_entropy_hex(service, account_key);
        let script = r#"
$ErrorActionPreference = 'Stop'
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    Add-Type -AssemblyName System.Security
    $enc = [System.IO.File]::ReadAllBytes($env:REVWEAVE_CRED_PATH)
    $entropy = [System.Text.Encoding]::UTF8.GetBytes($env:REVWEAVE_CRED_ENTROPY)
    $dec = [System.Security.Cryptography.ProtectedData]::Unprotect($enc, $entropy, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)
    [Console]::Out.Write([System.Text.Encoding]::UTF8.GetString($dec))
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;
        let mut cmd = gitcomet_core::process::background_command(powershell_path());
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("REVWEAVE_CRED_PATH", &path)
            .env("REVWEAVE_CRED_ENTROPY", &entropy)
            .stdin(Stdio::null());
        let output = cmd
            .output()
            .map_err(|err| IntegrationError::SecretStore(err.to_string()))?;
        if !output.status.success() {
            return Err(IntegrationError::SecretStore(
                "Failed to unprotect token with Windows DPAPI.".to_string(),
            ));
        }
        let raw = String::from_utf8(output.stdout)
            .map_err(|_| {
                IntegrationError::SecretStore("DPAPI returned non-UTF-8 secret.".to_string())
            })?
            .trim()
            .to_string();
        if raw.is_empty() {
            return Ok(None);
        }
        SecretToken::new(raw).map(Some)
    }

    pub(super) fn delete(service: &str, account_key: &str) -> Result<(), IntegrationError> {
        let path = blob_path(service, account_key)?;
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(IntegrationError::Io(err.to_string())),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub(super) fn store(
        _service: &str,
        _account_key: &str,
        _secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        Err(IntegrationError::SecretStore(
            "OS keychain is unavailable on this platform.".to_string(),
        ))
    }

    pub(super) fn load(
        _service: &str,
        _account_key: &str,
    ) -> Result<Option<SecretToken>, IntegrationError> {
        Err(IntegrationError::SecretStore(
            "OS keychain is unavailable on this platform.".to_string(),
        ))
    }

    pub(super) fn delete(_service: &str, _account_key: &str) -> Result<(), IntegrationError> {
        Err(IntegrationError::SecretStore(
            "OS keychain is unavailable on this platform.".to_string(),
        ))
    }
}

impl SecretStore for OsKeychainStore {
    fn store_secret(
        &self,
        account_key: &str,
        secret: &SecretToken,
    ) -> Result<(), IntegrationError> {
        validate_account_key(account_key)?;
        platform::store(&self.service_name, account_key, secret)
    }

    fn load_secret(&self, account_key: &str) -> Result<Option<SecretToken>, IntegrationError> {
        validate_account_key(account_key)?;
        platform::load(&self.service_name, account_key)
    }

    fn delete_secret(&self, account_key: &str) -> Result<(), IntegrationError> {
        validate_account_key(account_key)?;
        platform::delete(&self.service_name, account_key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_disallowed_account_keys() {
        for bad in [
            "",
            "-leading-dash",
            "has space",
            "quote\"key",
            "newline\nkey",
            "semi;colon",
            "dollar$var",
        ] {
            assert!(
                validate_account_key(bad).is_err(),
                "expected invalid key for {bad:?}"
            );
        }
        assert!(validate_account_key("github:default").is_ok());
        assert!(validate_account_key("gitlab:gitlab.corp.local/1").is_ok());
    }

    #[test]
    fn in_memory_store_round_trips_and_deletes() {
        let store = InMemorySecretStore::new();
        let token = SecretToken::new("glpat-test-token-123").unwrap();
        assert_eq!(store.load_secret("gitlab:corp").unwrap(), None);

        store.store_secret("gitlab:corp", &token).unwrap();
        assert_eq!(store.load_secret("gitlab:corp").unwrap(), Some(token));

        store.delete_secret("gitlab:corp").unwrap();
        assert_eq!(store.load_secret("gitlab:corp").unwrap(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_hex_decoder_preserves_legitimate_hex_tokens() {
        // 64-char hex GitLab OAuth token & ASCII-decodable hex string must NOT be corrupted.
        let gitlab_oauth = "6162636465666768696a6b6c6d6e6f707172737475767778797a303132333435";
        assert_eq!(
            platform::decode_macos_security_output(gitlab_oauth),
            gitlab_oauth
        );
        assert_eq!(
            platform::decode_macos_security_output("61626364"),
            "61626364"
        );
        // Non-ASCII UTF-8 hex ("café" -> 63 61 66 c3 a9) SHOULD decode properly.
        assert_eq!(platform::decode_macos_security_output("636166c3a9"), "café");
    }
}
