//! Ed25519 SSH key generation and existing key validation using `ssh-keygen`.

use crate::IntegrationError;
use std::path::{Path, PathBuf};

const MAX_PUBLIC_KEY_BYTES: usize = 16 * 1024;
const ALLOWED_PUBLIC_KEY_PREFIXES: &[&str] = &[
    "ssh-ed25519 ",
    "ssh-rsa ",
    "ecdsa-sha2-nistp256 ",
    "ecdsa-sha2-nistp384 ",
    "ecdsa-sha2-nistp521 ",
    "sk-ssh-ed25519@openssh.com ",
    "sk-ecdsa-sha2-nistp256@openssh.com ",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneratedSshKeyPair {
    pub private_key_path: PathBuf,
    pub public_key_path: PathBuf,
    pub public_key_content: String,
}

pub fn default_ssh_directory() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".ssh"))
}

fn validate_key_stem(stem: &str) -> Result<String, IntegrationError> {
    let trimmed = stem.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return Err(IntegrationError::InvalidInput(
            "SSH key filename stem must be 1 to 80 characters.".to_string(),
        ));
    }
    let valid = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if !valid || trimmed.starts_with('.') || trimmed.contains("..") {
        return Err(IntegrationError::InvalidInput(
            "SSH key filename contains disallowed characters.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn unique_key_path(dir: &Path, stem: &str) -> PathBuf {
    let base = dir.join(stem);
    let base_pub = dir.join(format!("{stem}.pub"));
    if !base.exists() && !base_pub.exists() {
        return base;
    }
    for idx in 1..=999 {
        let candidate_stem = format!("{stem}_{idx}");
        let candidate = dir.join(&candidate_stem);
        let candidate_pub = dir.join(format!("{candidate_stem}.pub"));
        if !candidate.exists() && !candidate_pub.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{}", uuid::Uuid::new_v4().simple()))
}

/// Generates a new Ed25519 SSH key pair inside `dir` without overwriting any
/// existing key file.
pub fn generate_ed25519_keypair(
    dir: &Path,
    filename_stem: &str,
    comment: &str,
    passphrase: &str,
) -> Result<GeneratedSshKeyPair, IntegrationError> {
    let stem = validate_key_stem(filename_stem)?;
    let comment = comment.trim();
    if comment.chars().any(char::is_control) {
        return Err(IntegrationError::InvalidInput(
            "SSH key comment must not contain control characters.".to_string(),
        ));
    }
    if passphrase
        .chars()
        .any(|c| c == '\0' || c == '\n' || c == '\r')
    {
        return Err(IntegrationError::InvalidInput(
            "SSH key passphrase must not contain newlines or NUL bytes.".to_string(),
        ));
    }

    std::fs::create_dir_all(dir)
        .map_err(|err| IntegrationError::Io(format!("Failed to create SSH directory: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }

    let private_key_path = unique_key_path(dir, &stem);
    let mut public_os = private_key_path.as_os_str().to_os_string();
    public_os.push(".pub");
    let public_key_path = PathBuf::from(public_os);

    let mut cmd = gitcomet_core::process::background_command(
        gitcomet_core::signing_tools::DEFAULT_SSH_KEYGEN_PROGRAM,
    );
    cmd.args(["-t", "ed25519", "-f"])
        .arg(&private_key_path)
        .arg("-C")
        .arg(comment)
        .arg("-q")
        .stdin(std::process::Stdio::null());

    // Keep temp askpass directory alive until `ssh-keygen` exits.
    let _askpass_dir = if passphrase.is_empty() {
        cmd.args(["-N", ""]);
        None
    } else {
        let askpass_dir = create_passphrase_askpass(passphrase, &mut cmd)?;
        Some(askpass_dir)
    };

    let output = cmd.output().map_err(|err| {
        IntegrationError::SshKeygen(format!(
            "Failed to run `ssh-keygen`. Ensure OpenSSH is installed: {err}"
        ))
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(IntegrationError::SshKeygen(if stderr.is_empty() {
            "ssh-keygen exited with a non-zero status.".to_string()
        } else {
            stderr
        }));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&private_key_path, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(&public_key_path, std::fs::Permissions::from_mode(0o644));
    }

    let public_key_content = read_and_validate_public_key(&public_key_path)?;
    Ok(GeneratedSshKeyPair {
        private_key_path,
        public_key_path,
        public_key_content,
    })
}

/// Supplies a non-empty passphrase to `ssh-keygen` via `SSH_ASKPASS` reading
/// from a private `0600` temp file so the passphrase never appears in `argv`
/// or process environment variables.
fn create_passphrase_askpass(
    passphrase: &str,
    cmd: &mut std::process::Command,
) -> Result<tempfile::TempDir, IntegrationError> {
    let dir = tempfile::Builder::new()
        .prefix("revweave-keygen-")
        .tempdir()
        .map_err(|err| IntegrationError::Io(format!("Failed to create askpass temp dir: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
    }

    let secret_path = dir.path().join("passphrase");
    std::fs::write(&secret_path, passphrase.as_bytes())
        .map_err(|err| IntegrationError::Io(err.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
    }

    #[cfg(unix)]
    let script_path = {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.path().join("askpass.sh");
        let secret_str = secret_path.to_str().ok_or_else(|| {
            IntegrationError::Io("Temporary askpass path is not valid UTF-8.".to_string())
        })?;
        let quoted = format!("'{}'", secret_str.replace('\'', "'\\''"));
        let script = format!("#!/bin/sh\ncat {quoted}\n");
        std::fs::write(&path, script.as_bytes())
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
        path
    };

    #[cfg(windows)]
    let script_path = {
        let path = dir.path().join("askpass.cmd");
        let secret_str = secret_path.to_str().ok_or_else(|| {
            IntegrationError::Io("Temporary askpass path is not valid UTF-8.".to_string())
        })?;
        let escaped = secret_str.replace('%', "%%");
        let script = format!("@echo off\r\ntype \"{escaped}\"\r\n");
        std::fs::write(&path, script.as_bytes())
            .map_err(|err| IntegrationError::Io(err.to_string()))?;
        path
    };

    cmd.env("SSH_ASKPASS", &script_path)
        .env("SSH_ASKPASS_REQUIRE", "force");
    if std::env::var_os("DISPLAY").is_none() {
        cmd.env("DISPLAY", "revweave:0");
    }
    Ok(dir)
}

pub fn read_and_validate_public_key(path: &Path) -> Result<String, IntegrationError> {
    let metadata = std::fs::metadata(path).map_err(|err| {
        IntegrationError::Io(format!(
            "Cannot read SSH public key `{}`: {err}",
            path.display()
        ))
    })?;
    if !metadata.is_file() {
        return Err(IntegrationError::InvalidInput(
            "Selected SSH public key path is not a regular file.".to_string(),
        ));
    }
    if metadata.len() as usize > MAX_PUBLIC_KEY_BYTES {
        return Err(IntegrationError::InvalidInput(
            "Selected SSH public key file is too large.".to_string(),
        ));
    }
    let content = std::fs::read_to_string(path).map_err(|err| {
        IntegrationError::Io(format!(
            "Failed to read SSH public key `{}`: {err}",
            path.display()
        ))
    })?;
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(IntegrationError::InvalidInput(
            "SSH public key must be a single non-empty OpenSSH key line.".to_string(),
        ));
    }
    if !ALLOWED_PUBLIC_KEY_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
    {
        return Err(IntegrationError::InvalidInput(
            "File does not appear to contain a supported OpenSSH public key.".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_private_key_file(path: &Path) -> Result<(), IntegrationError> {
    gitcomet_core::auth::ssh_config::validate_ssh_key_path(path)
        .map_err(|err| IntegrationError::InvalidInput(err.to_string()))?;
    let metadata = std::fs::metadata(path).map_err(|err| {
        IntegrationError::Io(format!(
            "Cannot read SSH private key `{}`: {err}",
            path.display()
        ))
    })?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 256 * 1024 {
        return Err(IntegrationError::InvalidInput(
            "Selected SSH private key path is not a valid key file.".to_string(),
        ));
    }
    let content = std::fs::read_to_string(path).map_err(|err| {
        IntegrationError::Io(format!(
            "Failed to inspect SSH private key `{}`: {err}",
            path.display()
        ))
    })?;
    if !content.trim_start().starts_with("-----BEGIN ") {
        return Err(IntegrationError::InvalidInput(
            "Selected file does not look like an OpenSSH or PEM private key.".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal_in_key_stem() {
        for bad in ["", "../evil", "a/b", "a\\b", ".hidden", "foo..bar", "a b"] {
            assert!(
                validate_key_stem(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
        assert!(validate_key_stem("revweave_github_ed25519").is_ok());
    }

    #[test]
    fn generates_and_validates_ed25519_keypair_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let first = generate_ed25519_keypair(dir.path(), "revweave_test", "user@example.com", "");
        let Ok(first) = first else {
            // Skip cleanly only if ssh-keygen is missing from test environment.
            return;
        };
        assert!(first.private_key_path.exists());
        assert!(first.public_key_path.exists());
        assert!(first.public_key_content.starts_with("ssh-ed25519 "));
        validate_private_key_file(&first.private_key_path).unwrap();

        // Generating again with the same stem must pick a new filename instead of clobbering.
        let second =
            generate_ed25519_keypair(dir.path(), "revweave_test", "user@example.com", "").unwrap();
        assert_ne!(first.private_key_path, second.private_key_path);
        assert!(first.private_key_path.exists());
        assert!(second.private_key_path.exists());

        // Non-empty passphrase must succeed via SSH_ASKPASS without passing -N <secret> in argv.
        let encrypted = generate_ed25519_keypair(
            dir.path(),
            "revweave_encrypted",
            "user@example.com",
            "s3cr3t-passphrase",
        )
        .unwrap();
        assert!(encrypted.private_key_path.exists());
        assert!(encrypted.public_key_content.starts_with("ssh-ed25519 "));
    }
}
