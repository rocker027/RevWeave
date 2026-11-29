//! Admission for an external AI writer and Git workers in every window.
//! A Git worker holds its lease through the actual backend call, including redirects.
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::path_utils::canonicalize_or_original;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Copy)]
enum Hold {
    Git(usize),
    Repair,
}

static WORKTREES: LazyLock<Mutex<HashMap<PathBuf, Hold>>> = LazyLock::new(Mutex::default);

pub(super) struct Lease(Vec<PathBuf>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut held = WORKTREES.lock().unwrap_or_else(|e| e.into_inner());
        for path in &self.0 {
            if let Some(Hold::Git(count)) = held.get_mut(path)
                && *count > 1
            {
                *count -= 1;
            } else {
                held.remove(path);
            }
        }
    }
}

fn reserve<'a>(paths: impl IntoIterator<Item = &'a Path>, kind: Hold) -> Result<Lease, String> {
    let mut paths: Vec<_> = paths
        .into_iter()
        .map(|p| canonicalize_or_original(p.to_owned()))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let mut held = WORKTREES.lock().unwrap_or_else(|e| e.into_inner());
    for path in &paths {
        match (held.get(path), kind) {
            (Some(Hold::Repair), _) => {
                return Err(format!(
                    "{} 正在等待 AI 修復完成，請稍後再試。",
                    path.display()
                ));
            }
            (Some(Hold::Git(_)), Hold::Repair) => {
                return Err(format!(
                    "{} 的 Git 操作仍在執行，請稍後再試。",
                    path.display()
                ));
            }
            _ => {}
        }
    }
    for path in &paths {
        match held.get_mut(path) {
            Some(Hold::Git(count)) => *count += 1,
            _ => {
                held.insert(path.clone(), kind);
            }
        }
    }
    Ok(Lease(paths))
}

pub(super) fn repair(origin: &Path, workdir: &Path) -> Result<Lease, String> {
    let lease = reserve([origin, workdir], Hold::Repair)?;
    // A redirected request may resume the target receipt, never a different
    // unfinished turn that belongs to its origin.
    if lease.0.len() > 1 {
        super::orca_merge_repair::ensure_repair_idle(origin)?;
    }
    Ok(lease)
}

/// A timed-out AI turn may still edit files after its window or process closes.
/// Reconcile its persisted receipt before allowing a subsequent Git write.
pub(super) fn git(workdir: &Path) -> Result<Lease, Error> {
    let lease =
        reserve([workdir], Hold::Git(1)).map_err(|msg| Error::new(ErrorKind::Backend(msg)))?;
    let path = &lease.0[0];
    super::orca_merge_repair::ensure_repair_idle(path)
        .map_err(|msg| Error::pending_repair(path, msg))?;
    Ok(lease)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_excludes_git_in_the_origin_and_redirected_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        let target = tmp.path().join("target");
        let other = tmp.path().join("other");
        let running = repair(&origin, &target).unwrap();
        assert!(git(&origin).is_err());
        assert!(git(&target).is_err());
        assert!(repair(&target, &target).is_err());
        assert!(git(&other).is_ok());
        drop(running);
        assert!(git(&target).is_ok());
    }

    #[test]
    fn repair_waits_for_every_running_git_worker_without_partially_reserving() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin");
        let target = tmp.path().join("target");
        let first = git(&target).unwrap();
        let second = git(&target).unwrap();
        assert!(repair(&origin, &target).is_err());
        assert!(repair(&origin, &origin).is_ok());
        drop(first);
        assert!(repair(&origin, &target).is_err());
        drop(second);
        assert!(repair(&origin, &target).is_ok());
    }
}
