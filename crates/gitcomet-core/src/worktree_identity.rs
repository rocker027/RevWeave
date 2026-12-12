use crate::domain::Worktree;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Verify a worktree registration before opening its path. Run on a worker:
/// the checkout or the shared administrative directory may be on a network mount.
pub fn is_registered_worktree(common_dir: &Path, tree: &Worktree) -> bool {
    registered_git_dir(common_dir, tree).is_some()
}

pub fn registered_git_dir(common_dir: &Path, tree: &Worktree) -> Option<PathBuf> {
    let common = fs::canonicalize(common_dir).ok()?;
    let root = fs::canonicalize(&tree.path).ok()?;
    let git_dir = if tree.bare {
        root.clone()
    } else {
        let marker = root.join(".git");
        if marker.is_dir() {
            fs::canonicalize(marker).ok()?
        } else {
            fs::canonicalize(root.join(pointer(&marker, b"gitdir: ")?)).ok()?
        }
    };
    if !git_dir.join("HEAD").is_file() {
        return None;
    }
    if git_dir == common {
        return Some(git_dir);
    }
    if tree.bare || git_dir.parent()? != fs::canonicalize(common.join("worktrees")).ok()? {
        return None;
    }
    let shared = git_dir.join(pointer(&git_dir.join("commondir"), b"")?);
    let checkout_marker = git_dir.join(pointer(&git_dir.join("gitdir"), b"")?);
    (fs::canonicalize(shared).ok()? == common
        && checkout_marker.file_name()? == ".git"
        && fs::canonicalize(checkout_marker.parent()?).ok()? == root)
        .then_some(git_dir)
}

/// These one-path files may contain non-UTF-8 bytes or embedded newlines on Unix.
fn pointer(file: &Path, prefix: &[u8]) -> Option<PathBuf> {
    const LIMIT: u64 = 1024 * 1024;
    if !fs::metadata(file).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    #[cfg(windows)]
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    let bytes = bytes.strip_prefix(prefix)?;
    if bytes.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        Some(PathBuf::from(std::str::from_utf8(bytes).ok()?))
    }
}
