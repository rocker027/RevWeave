//! A Finish target is ours only while its private receipt and its Git
//! registration still agree. Never infer ownership from a directory name.
use super::{AppStore, finish_windows, mutation_gate, repair_gate};
use crate::model::{AppState, RepoId};
use crate::msg::Msg;
use gitcomet_core::domain::{CommitId, Worktree};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::path_utils::{canonicalize_or_original, strip_windows_verbatim_prefix};
use gitcomet_core::services::{CancellationToken, GitRepository};
use gitcomet_core::worktree_finish::FinishSnapshot;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MARKER: &str = "revweave-finish-id";
const STALE: &str =
    "The temporary checkout, its registration or its owner changed. Refresh and check again.";
const MAX_RECEIPT: u64 = 32 * 1024;

/// Shared with the retention prompt so it can localize these two failures
/// without inspecting any diagnostic text from the Orca CLI.
pub const ORCA_SESSION_ACTIVE: &str = "An Orca session is still using this worktree. Wait for the session to finish, then refresh the worktree list and try again.";
pub const ORCA_SESSION_UNVERIFIED: &str = "Could not verify whether Orca is using this worktree. Check that Orca is running and can find the worktree, then refresh the worktree list and try again.";

fn fail(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Backend(message.into()))
}

pub(super) fn root() -> PathBuf {
    let base = gitcomet_base::platform::dirs::state_dir().unwrap_or_else(|| {
        std::env::temp_dir().join(gitcomet_core::identity::current().directory_name())
    });
    canonicalize_or_original(base).join("worktree-finish-temp")
}

fn real(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path)
        .ok()
        .map(strip_windows_verbatim_prefix)
}

fn direct_child(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((prefix, nonce)) = name.rsplit_once('-') else {
        return false;
    };
    prefix.starts_with("run-")
        && nonce.len() == 32
        && Uuid::parse_str(nonce).is_ok()
        && path == root().join(name)
}

fn regular_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) && real(path).as_deref() == Some(path)
}

pub(super) fn reserve(path: &Path) -> Result<(), Error> {
    if !direct_child(path) {
        return Err(fail(STALE));
    }
    let dir = path.parent().ok_or_else(|| fail(STALE))?;
    gitcomet_base::fs_utils::ensure_private_dir(dir)
        .map_err(|e| Error::new(ErrorKind::Io(e.kind())))?;
    if !regular_dir(dir) {
        return Err(fail(STALE));
    }
    // Git accepts existing empty directories. Reserve this exact name first,
    // so a previous run, an empty folder or a symlink can never be reused.
    fs::create_dir(path).map_err(|e| fail(format!(
        "Cannot reserve a new temporary checkout at {}: {e}. Re-preview to choose a fresh path.", path.display()
    )))?;
    if !regular_dir(path) {
        return Err(fail(STALE));
    }
    Ok(())
}

fn registration(common: &Path, path: &Path) -> Option<PathBuf> {
    if !direct_child(path)
        || !regular_dir(path.parent()?)
        || !regular_dir(path)
        || !fs::symlink_metadata(path.join(".git")).ok()?.is_file()
    {
        return None;
    }
    let tree = Worktree {
        path: path.to_owned(),
        head: None,
        bare: false,
        branch: None,
        detached: false,
    };
    let dir = gitcomet_core::worktree_identity::registered_git_dir(common, &tree)
        .map(strip_windows_verbatim_prefix)?;
    (dir.parent()? == common.join("worktrees") && regular_dir(&dir)).then_some(dir)
}

fn record_path(path: &Path) -> PathBuf {
    path.with_extension("revweave.json")
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_RECEIPT {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_RECEIPT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_RECEIPT).then_some(bytes)
}

fn create_private(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    opts.open(path)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .map_err(|e| {
            fail(format!(
                "Cannot record temporary checkout {}: {e}",
                path.display()
            ))
        })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    version: u8,
    registration_id: String,
    path: PathBuf,
    common: PathBuf,
    admin: PathBuf,
    branch: String,
    head: String,
    require_orca: bool,
}

impl Receipt {
    fn bytes(&self) -> Result<Vec<u8>, Error> {
        let bytes = serde_json::to_vec(self).map_err(|e| fail(e.to_string()))?;
        if bytes.len() as u64 > MAX_RECEIPT {
            return Err(fail(STALE));
        }
        Ok(bytes)
    }

    pub(super) fn create(
        common: &Path,
        path: &Path,
        branch: &str,
        head: &CommitId,
        snapshot: &FinishSnapshot,
    ) -> Result<(), Error> {
        let admin = registration(common, path).ok_or_else(|| fail(STALE))?;
        if snapshot.is_primary_worktree
            || snapshot.is_bare
            || snapshot.detached
            || snapshot.branch.as_deref() != Some(branch)
            || snapshot.head.as_ref() != Some(head)
        {
            return Err(fail(STALE));
        }
        let record = Self {
            version: 1,
            registration_id: Uuid::new_v4().to_string(),
            path: path.to_owned(),
            common: common.to_owned(),
            admin,
            branch: branch.to_owned(),
            head: head.as_ref().to_owned(),
            // Until a run reports that it never dispatched an agent, require
            // successful session discovery, including after an interrupted run.
            require_orca: true,
        };
        let bytes = record.bytes()?;
        create_private(
            &record.admin.join(MARKER),
            record.registration_id.as_bytes(),
        )?;
        create_private(&record_path(path), &bytes)
    }

    fn load(common: &Path, path: &Path) -> Option<Self> {
        let admin = registration(common, path)?;
        let record: Self = serde_json::from_slice(&read_file(&record_path(path))?).ok()?;
        (record.version == 1
            && record.path == path
            && record.common == common
            && record.admin == admin
            && Uuid::parse_str(&record.registration_id).is_ok()
            && read_file(&admin.join(MARKER))? == record.registration_id.as_bytes())
        .then_some(record)
    }

    /// Only the live Finish owner may advance the saved HEAD, and only to the
    /// result already authorized by that run, never to an arbitrary new tip.
    pub(super) fn completed(
        common: &Path,
        path: &Path,
        branch: &str,
        head: &CommitId,
        require_orca: bool,
    ) -> Result<Self, Error> {
        let mut record = Self::load(common, path).ok_or_else(|| fail(STALE))?;
        if record.branch != branch {
            return Err(fail(STALE));
        }
        record.head = head.as_ref().to_owned();
        record.require_orca = require_orca;
        gitcomet_base::fs_utils::write_private_file(&record_path(path), &record.bytes()?)
            .map_err(|e| fail(e.to_string()))?;
        Ok(record)
    }

    pub(super) fn matches_disk(&self) -> bool {
        Self::load(&self.common, &self.path).as_ref() == Some(self)
    }

    pub(super) fn forget_removed(&self) {
        let file = record_path(&self.path);
        if !self.path.exists()
            && regular_dir(&root())
            && self
                .bytes()
                .is_ok_and(|bytes| read_file(&file) == Some(bytes))
        {
            let _ = fs::remove_file(file);
        }
    }
}

/// An opaque candidate from a registered worktree and a matching private
/// receipt. The UI cannot pass an arbitrary path or choose a replacement tip.
#[derive(Clone, Debug)]
pub struct RetainedTarget {
    receipt: Receipt,
    source: (RepoId, u64),
    active: (RepoId, u64),
    window: u64,
    changed: bool,
}

fn active_key(state: &AppState) -> Option<(RepoId, u64)> {
    let id = state.active_repo?;
    state
        .repos
        .iter()
        .find(|r| r.id == id)
        .map(|r| (r.id, r.lifetime()))
}

impl RetainedTarget {
    pub fn changed(&self) -> bool {
        self.changed
    }
    pub fn path(&self) -> &Path {
        &self.receipt.path
    }
    pub fn branch(&self) -> &str {
        &self.receipt.branch
    }
    pub fn head(&self) -> &str {
        &self.receipt.head
    }

    fn check(&self, store: &AppStore, cancel: &CancellationToken) -> Result<(), Error> {
        cancel.check_cancelled()?;
        let state = store.snapshot();
        let record = &self.receipt;
        if self.changed
            || state.finish_window_id != self.window
            || active_key(&state) != Some(self.active)
            || !state.repos.iter().any(|r| {
                (r.id, r.lifetime()) == self.source
                    && r.common_dir.as_ref().and_then(|d| real(d)).as_ref() == Some(&record.common)
            })
            || !record.matches_disk()
        {
            return Err(fail(STALE));
        }
        if finish_windows::lookup(&record.common).is_some()
            || state.has_active_worktree_finish_run(self.source.0)
            || state.git_blocks_ai_repair(self.source.0, self.path(), Some(self.branch()))
        {
            return Err(fail("Finish or another Git operation is still active."));
        }
        finish_windows::check_temporary_occupancy(self.path())
    }
}

impl AppStore {
    /// Off the UI thread, while scanning the registered entries for the overview.
    pub fn retained_finish_target(
        &self,
        id: RepoId,
        lifetime: u64,
        tree: &Worktree,
    ) -> Option<RetainedTarget> {
        if tree.bare || !direct_child(&tree.path) {
            return None;
        }
        let state = self.snapshot();
        let active = active_key(&state)?;
        let source = state
            .repos
            .iter()
            .find(|r| r.id == id && r.lifetime() == lifetime)?;
        let common = real(source.common_dir.as_ref()?)?;
        if finish_windows::lookup(&common).is_some() {
            return None;
        }
        let receipt = Receipt::load(&common, &tree.path)?;
        let changed = tree.detached
            || tree.branch.as_deref() != Some(&receipt.branch)
            || tree.head.as_ref().map(CommitId::as_ref) != Some(&receipt.head);
        Some(RetainedTarget {
            receipt,
            window: state.finish_window_id,
            source: (id, lifetime),
            active,
            changed,
        })
    }

    /// Blocking. Only after confirming the displayed path, branch and HEAD.
    pub fn remove_retained_finish_target(
        &self,
        target: &RetainedTarget,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let attempt = || -> Result<(), Error> {
            target.check(self, cancel)?;
            let repo = self
                .repository(target.source.0, target.source.1)
                .ok_or_else(|| fail(STALE))?;
            let gate = mutation_gate::for_repo(repo.as_ref());
            let _write = gate.write().unwrap_or_else(|e| e.into_inner());
            target.check(self, cancel)?;
            let _origin = repair_gate::git(&repo.spec().workdir)?;
            let _temp = repair_gate::git(target.path())?;
            let _operation = repo.acquire_operation_lease()?;
            if repo.common_dir().as_deref().and_then(real).as_ref() != Some(&target.receipt.common)
            {
                return Err(fail(STALE));
            }
            let tree = repo
                .list_worktrees(cancel)?
                .into_iter()
                .find(|w| w.path == target.path())
                .ok_or_else(|| fail(STALE))?;
            if tree.detached
                || tree.bare
                || tree.branch.as_deref() != Some(target.branch())
                || tree.head.as_ref().map(CommitId::as_ref) != Some(target.head())
            {
                return Err(fail(STALE));
            }
            super::effects::worktree_finish::ensure_cleanup_site_unoccupied(
                target.path(),
                &self.msg_tx.running_terminal_paths,
                self.msg_tx.agent_dispatcher.as_ref(),
                target.receipt.require_orca,
            )?;
            target.check(self, cancel)?;
            target
                .receipt
                .remove(repo.as_ref(), &|| target.check(self, cancel))?;
            Ok(())
        };
        let result = attempt().map_err(|e| e.to_string());
        let snapshot = self.snapshot();
        if snapshot
            .repos
            .iter()
            .any(|r| (r.id, r.lifetime()) == target.source)
        {
            self.dispatch(Msg::LoadWorktrees {
                repo_id: target.source.0,
            });
        }
        result
    }
}

impl Receipt {
    pub(super) fn remove(
        &self,
        repo: &dyn GitRepository,
        check: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        repo.remove_finish_target_checked(
            &self.path,
            &CommitId(self.head.clone().into()),
            &self.branch,
            &|| {
                if !self.matches_disk() {
                    return Err(fail(STALE));
                }
                finish_windows::check_temporary_occupancy(&self.path)?;
                check()
            },
        )?;
        self.forget_removed();
        Ok(())
    }
}
