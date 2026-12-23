//! Per-host OpenSSH key bindings for Git network commands.
//!
//! Instead of modifying the user's `~/.ssh/config`, RevWeave writes a short-lived
//! OpenSSH configuration file with owner-only (`0600`) permissions, injects it via
//! `GIT_SSH_COMMAND` when neither the environment nor the command overrides SSH,
//! and appends `Include ~/.ssh/config` so existing host aliases and options keep
//! working.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostSshKeyBinding {
    pub host: String,
    pub port: Option<u16>,
    pub private_key_path: PathBuf,
}

impl HostSshKeyBinding {
    pub fn new(
        host: impl Into<String>,
        port: Option<u16>,
        private_key_path: impl Into<PathBuf>,
    ) -> Result<Self, SshConfigError> {
        let host = normalize_and_validate_ssh_host(&host.into())?;
        if matches!(port, Some(0)) {
            return Err(SshConfigError::InvalidPort);
        }
        let private_key_path = private_key_path.into();
        validate_ssh_key_path(&private_key_path)?;
        Ok(Self {
            host,
            port,
            private_key_path,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SshConfigError {
    #[error("SSH host is empty or contains disallowed characters")]
    InvalidHost,
    #[error("SSH port must be between 1 and 65535")]
    InvalidPort,
    #[error("SSH key path is empty, non-UTF-8, or contains disallowed characters")]
    InvalidKeyPath,
}

/// Guard owning the temporary directory and ephemeral OpenSSH config file.
/// Drop only after the Git subprocess finishes.
pub struct IntegrationSshConfigGuard {
    _dir: tempfile::TempDir,
    config_path: PathBuf,
}

impl IntegrationSshConfigGuard {
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }
}

fn bindings_slot() -> &'static Mutex<Vec<HostSshKeyBinding>> {
    static SLOT: OnceLock<Mutex<Vec<HostSshKeyBinding>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(Vec::new()))
}

fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Replaces the process-wide host → SSH key bindings synced from integration settings.
pub fn set_integration_ssh_bindings(bindings: Vec<HostSshKeyBinding>) {
    let mut guard = lock_or_recover(bindings_slot());
    *guard = bindings;
}

/// Clears all process-wide integration SSH key bindings.
pub fn clear_integration_ssh_bindings() {
    let mut guard = lock_or_recover(bindings_slot());
    guard.clear();
}

/// Returns a snapshot of the currently active integration SSH key bindings.
pub fn integration_ssh_bindings() -> Vec<HostSshKeyBinding> {
    lock_or_recover(bindings_slot()).clone()
}

pub fn normalize_and_validate_ssh_host(raw: &str) -> Result<String, SshConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(SshConfigError::InvalidHost);
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') {
        return Err(SshConfigError::InvalidHost);
    }
    let normalized = trimmed.to_ascii_lowercase();
    let valid_chars = normalized
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
    if !valid_chars {
        return Err(SshConfigError::InvalidHost);
    }
    // Reject empty DNS labels such as `a..b` (except valid IPv6 `::` shorthand).
    if !normalized.contains(':') && normalized.contains("..") {
        return Err(SshConfigError::InvalidHost);
    }
    Ok(normalized)
}

pub fn validate_ssh_key_path(path: &Path) -> Result<(), SshConfigError> {
    let Some(raw) = path.to_str() else {
        return Err(SshConfigError::InvalidKeyPath);
    };
    if raw.trim().is_empty() {
        return Err(SshConfigError::InvalidKeyPath);
    }
    if raw.chars().any(|c| c.is_control() || c == '"') || raw.ends_with('\\') {
        return Err(SshConfigError::InvalidKeyPath);
    }
    Ok(())
}

fn escape_openssh_identity_file(path: &Path) -> Result<String, SshConfigError> {
    validate_ssh_key_path(path)?;
    let raw = path.to_str().ok_or(SshConfigError::InvalidKeyPath)?;
    // OpenSSH expands `%` tokens inside IdentityFile unless escaped as `%%`.
    Ok(raw.replace('%', "%%"))
}

/// Renders an OpenSSH configuration file for the supplied bindings.
///
/// Entries are re-validated before emission so untrusted or mutated bindings
/// cannot inject extra directives into the config file.
pub fn render_openssh_config(bindings: &[HostSshKeyBinding]) -> Result<String, SshConfigError> {
    let mut out = String::new();
    out.push_str("# Managed by RevWeave integrations (ephemeral)\n");
    for binding in bindings {
        let host = normalize_and_validate_ssh_host(&binding.host)?;
        if matches!(binding.port, Some(0)) {
            return Err(SshConfigError::InvalidPort);
        }
        let identity_file = escape_openssh_identity_file(&binding.private_key_path)?;
        if let Some(port) = binding.port {
            out.push_str(&format!("Match host {host} port {port}\n"));
        } else {
            out.push_str(&format!("Host {host}\n"));
        }
        out.push_str(&format!("    IdentityFile \"{identity_file}\"\n"));
        out.push_str("    IdentitiesOnly yes\n\n");
    }
    out.push_str("Host *\n    Include ~/.ssh/config\n");
    Ok(out)
}

fn command_overrides_ssh(cmd: &Command) -> bool {
    let env_overridden = cmd.get_envs().any(|(key, value)| {
        (key == OsStr::new("GIT_SSH_COMMAND") || key == OsStr::new("GIT_SSH"))
            && value.is_some_and(|v| !v.is_empty())
    });
    if env_overridden {
        return true;
    }
    if std::env::var_os("GIT_SSH_COMMAND").is_some_and(|v| !v.is_empty())
        || std::env::var_os("GIT_SSH").is_some_and(|v| !v.is_empty())
    {
        return true;
    }
    let mut args = cmd.get_args().peekable();
    while let Some(arg) = args.next() {
        if arg == OsStr::new("-c")
            && let Some(next) = args.peek().and_then(|value| value.to_str())
            && next.to_ascii_lowercase().starts_with("core.sshcommand=")
        {
            return true;
        }
    }
    false
}

fn format_git_ssh_command(config_path: &Path) -> io::Result<String> {
    let raw = config_path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "temporary SSH config path is not valid UTF-8",
        )
    })?;
    let normalized = if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw.to_string()
    };
    let quoted = format!("'{}'", normalized.replace('\'', "'\\''"));
    Ok(format!("ssh -F {quoted}"))
}

fn write_ephemeral_config(bindings: &[HostSshKeyBinding]) -> io::Result<IntegrationSshConfigGuard> {
    let content = render_openssh_config(bindings)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
    let dir = tempfile::Builder::new().prefix("revweave-ssh-").tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let config_path = dir.path().join("ssh_config");
    std::fs::write(&config_path, content.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(IntegrationSshConfigGuard {
        _dir: dir,
        config_path,
    })
}

/// Applies the process-wide integration SSH key bindings to `cmd` via an ephemeral
/// OpenSSH config passed in `GIT_SSH_COMMAND`.
///
/// Returns `Ok(None)` without modifying `cmd` when there are no active bindings or
/// when `cmd` / the environment already specifies `GIT_SSH_COMMAND` or `-c core.sshCommand=...`.
pub fn configure_integration_ssh_command(
    cmd: &mut Command,
) -> io::Result<Option<IntegrationSshConfigGuard>> {
    let bindings = integration_ssh_bindings();
    configure_integration_ssh_command_with_bindings(cmd, &bindings)
}

pub fn configure_integration_ssh_command_with_bindings(
    cmd: &mut Command,
    bindings: &[HostSshKeyBinding],
) -> io::Result<Option<IntegrationSshConfigGuard>> {
    if bindings.is_empty() || command_overrides_ssh(cmd) {
        return Ok(None);
    }
    let guard = write_ephemeral_config(bindings)?;
    let ssh_command = format_git_ssh_command(guard.config_path())?;
    cmd.env("GIT_SSH_COMMAND", ssh_command);
    Ok(Some(guard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_host_injection_attempts() {
        for bad in [
            "",
            "   ",
            "github.com\nProxyCommand sh -c id",
            "github.com -o ProxyCommand=evil",
            "*",
            "*.github.com",
            "!github.com",
            "github.com?foo",
            "-github.com",
            ".github.com",
            "git..hub.com",
            "github.com#comment",
            "github.com/owner",
            "github.com\"foo",
        ] {
            assert_eq!(
                normalize_and_validate_ssh_host(bad),
                Err(SshConfigError::InvalidHost),
                "expected invalid host for {bad:?}"
            );
        }
    }

    #[test]
    fn rejects_key_path_injection_and_zero_port() {
        assert_eq!(
            HostSshKeyBinding::new("github.com", Some(0), "/tmp/id_ed25519"),
            Err(SshConfigError::InvalidPort)
        );
        for bad_path in [
            "",
            "   ",
            "/tmp/key\nProxyCommand evil",
            "/tmp/key\rfoo",
            "/tmp/key\"foo",
            "/tmp/key\\",
        ] {
            assert_eq!(
                HostSshKeyBinding::new("github.com", None, bad_path),
                Err(SshConfigError::InvalidKeyPath),
                "expected invalid key path for {bad_path:?}"
            );
        }
    }

    #[test]
    fn renders_host_and_port_match_and_escapes_percent_tokens() {
        let bindings = vec![
            HostSshKeyBinding::new("GitHub.COM", None, "/Users/me/.ssh/id_gh%u").unwrap(),
            HostSshKeyBinding::new("gitlab.corp.local", Some(2222), "/Users/me/.ssh/id_gl")
                .unwrap(),
        ];

        let rendered = render_openssh_config(&bindings).unwrap();
        assert!(rendered.contains("Host github.com\n"));
        assert!(rendered.contains("    IdentityFile \"/Users/me/.ssh/id_gh%%u\"\n"));
        assert!(rendered.contains("    IdentitiesOnly yes\n"));
        assert!(rendered.contains("Match host gitlab.corp.local port 2222\n"));
        assert!(rendered.contains("Host *\n    Include ~/.ssh/config\n"));
    }

    #[test]
    fn respects_git_ssh_env_override() {
        let binding = HostSshKeyBinding::new("github.com", None, "/tmp/test_id_ed25519").unwrap();
        let mut overridden = Command::new("git");
        overridden.env("GIT_SSH", "/usr/local/bin/custom-ssh");
        assert!(
            configure_integration_ssh_command_with_bindings(&mut overridden, &[binding])
                .expect("skip GIT_SSH override")
                .is_none()
        );
    }

    #[test]
    fn configures_git_ssh_command_with_owner_only_permissions_and_respects_override() {
        let binding = HostSshKeyBinding::new("github.com", None, "/tmp/test_id_ed25519").unwrap();

        let mut cmd = Command::new("git");
        cmd.arg("fetch");
        let guard = configure_integration_ssh_command_with_bindings(
            &mut cmd,
            std::slice::from_ref(&binding),
        )
        .expect("write config")
        .expect("expected SSH config guard");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(guard.config_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let ssh_cmd = cmd
            .get_envs()
            .find(|(k, _)| *k == OsStr::new("GIT_SSH_COMMAND"))
            .and_then(|(_, v)| v)
            .and_then(|v| v.to_str())
            .expect("GIT_SSH_COMMAND should be set");
        assert!(ssh_cmd.starts_with("ssh -F '"));
        assert!(ssh_cmd.contains("ssh_config"));

        // Explicit GIT_SSH_COMMAND on cmd must not be overwritten.
        let mut overridden = Command::new("git");
        overridden.env("GIT_SSH_COMMAND", "ssh -i /custom/key");
        let skipped = configure_integration_ssh_command_with_bindings(&mut overridden, &[binding])
            .expect("skip override");
        assert!(skipped.is_none());
    }
}
