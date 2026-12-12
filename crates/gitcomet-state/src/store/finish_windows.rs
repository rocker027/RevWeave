//! Process-local Finish ownership. Never acquire a blocking store lock here:
//! a reducer enters with its own state write-locked. The common Git directory,
//! not window-local repository or run numbers, identifies sibling checkouts.
use crate::model::{AppState, RepoId, WorktreeFinishRun, WorktreeFinishRunId};
use gitcomet_core::path_utils::canonicalize_or_original as canonical;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock, Weak};

#[derive(Debug)]
pub(crate) struct Claim {
    pub window: u64,
    pub origin: RepoId,
    pub run: WorktreeFinishRunId,
    pub branches: Vec<String>,
    paths: Vec<PathBuf>,
}

struct Peer {
    state: Weak<RwLock<Arc<AppState>>>,
    terminals: Weak<RwLock<Vec<PathBuf>>>,
    roots: Vec<(Option<Arc<Path>>, PathBuf)>,
}
struct Entry {
    claim: Arc<Claim>,
    in_flight: usize,
    retiring: bool,
}

#[derive(Default)]
struct Registry {
    states: HashMap<u64, Peer>,
    claims: HashMap<PathBuf, Entry>,
}
static WINDOWS: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn register(
    id: u64,
    state: &Arc<RwLock<Arc<AppState>>>,
    terminals: &Arc<RwLock<Vec<PathBuf>>>,
) {
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .states
        .insert(
            id,
            Peer {
                state: Arc::downgrade(state),
                terminals: Arc::downgrade(terminals),
                roots: Vec::new(),
            },
        );
}

/// Copy the live handles under the registry mutex. File-system reads and
/// acquiring a snapshot must never block a reducer holding its state lock.
pub(super) fn check_temporary_occupancy(path: &Path) -> Result<(), gitcomet_core::error::Error> {
    use gitcomet_core::error::{Error, ErrorKind};
    let blocked = |reason: &str| Error::new(ErrorKind::Backend(reason.to_owned()));
    let peers: Vec<_> = WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .states
        .values()
        .filter_map(|p| Some((p.state.upgrade()?, p.terminals.upgrade()?)))
        .collect();
    for (state, terminals) in peers {
        let repos = state.read().unwrap_or_else(|e| e.into_inner()).clone();
        if repos
            .repos
            .iter()
            .any(|r| canonical(r.spec.workdir.clone()).starts_with(path))
        {
            return Err(blocked(
                "The temporary checkout is open in a repository tab.",
            ));
        }
        let paths = terminals.read().unwrap_or_else(|e| e.into_inner()).clone();
        if paths
            .into_iter()
            .any(|root| canonical(root).starts_with(path))
        {
            return Err(blocked(
                "A built-in terminal is still running in the temporary checkout.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire) != 0
}

pub(crate) fn lookup(common: &Path) -> Option<Arc<Claim>> {
    if !active() {
        return None;
    }
    let key = canonical(common.to_owned());
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .claims
        .get(&key)
        .map(|entry| entry.claim.clone())
}

pub(crate) fn owns_elsewhere(window: u64, path: &Path) -> bool {
    active()
        && WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .claims
            .values()
            .any(|entry| {
                entry.claim.window != window && entry.claim.paths.iter().any(|p| p == path)
            })
}

fn notify_others(owner: u64) {
    for (id, sender) in super::repository_registry::subscribers() {
        if owner != id {
            let _ = sender.send(super::worker_channel::StoreWorkerCommand::FinishChanged);
        }
    }
}

pub(super) fn reserve(window: u64, run: &WorktreeFinishRun) -> Result<(), String> {
    if window == 0 {
        return Ok(());
    } // Standalone reducer without a window.
    let common = canonical(run.common_dir.clone());
    let claim = Claim {
        window,
        origin: run.origin_repo_id,
        run: run.id,
        branches: std::iter::once(run.target.branch.clone())
            .chain(run.sources.iter().map(|s| s.branch.clone()))
            .collect(),
        paths: run
            .target
            .host
            .path()
            .map(Path::to_path_buf)
            .into_iter()
            .chain(run.sources.iter().map(|s| s.path.clone()))
            .map(canonical)
            .collect(),
    };
    let gate = super::mutation_gate::for_common_dir(common.clone());
    let _admission = gate
        .try_write()
        .map_err(|_| "A Git operation is active. Refresh the preview and try again.".to_string())?;
    let mut registry = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = registry.claims.get(&common) {
        let held = &entry.claim;
        if !entry.retiring && (held.window, held.run) == (window, run.id) {
            return Ok(());
        }
        return Err(format!(
            "Finish is active in window {}. Reopen Finish after it ends.",
            held.window
        ));
    }
    if !registry.states.contains_key(&window) {
        return Err("The window is closing.".into());
    }
    // Commands already accepted by a peer carry an in-flight count until their
    // completion message. A concurrently reducing peer must never wait on us.
    for (&id, peer) in &registry.states {
        if id == window {
            continue;
        }
        let Some(lock) = peer.state.upgrade() else {
            continue;
        };
        let Ok(state) = lock.try_read() else {
            if peer.roots.iter().any(|(dir, root)| {
                dir.as_ref()
                    .is_some_and(|p| canonical(p.to_path_buf()) == common)
                    || claim.paths.contains(&canonical(root.clone()))
            }) {
                return Err(format!(
                    "Another window ({id}) is updating. Refresh the preview and try again."
                ));
            }
            continue;
        };
        if state.repos.iter().any(|repo| {
            (repo.local_actions_in_flight > 0
                || repo.pull_in_flight > 0
                || repo.worktrees_in_flight > 0
                || repo.git_operation_in_flight()
                || repo.bisect_actions_in_flight > 0)
                && (repo
                    .common_dir
                    .as_ref()
                    .is_some_and(|p| canonical(p.to_path_buf()) == common)
                    || claim.paths.contains(&canonical(repo.spec.workdir.clone())))
        }) {
            return Err(format!(
                "Git work is pending in window {id}. Refresh the preview and try again."
            ));
        }
    }
    registry.claims.insert(
        common,
        Entry {
            claim: Arc::new(claim),
            in_flight: 0,
            retiring: false,
        },
    );
    ACTIVE.store(registry.claims.len(), Ordering::Release);
    drop(registry);
    notify_others(window);
    Ok(())
}

pub(super) fn reconcile(window: u64, state: Option<&AppState>) {
    let mut registry = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = state {
        if let Some(peer) = registry.states.get_mut(&window)
            && (peer.roots.len() != state.repos.len()
                || peer
                    .roots
                    .iter()
                    .zip(&state.repos)
                    .any(|((dir, root), r)| dir != &r.common_dir || root != &r.spec.workdir))
        {
            peer.roots = state
                .repos
                .iter()
                .map(|r| (r.common_dir.clone(), r.spec.workdir.clone()))
                .collect();
        }
    } else {
        registry.states.remove(&window);
    }
    let count = registry.claims.len();
    registry.claims.retain(|_, entry| {
        let claim = &entry.claim;
        if claim.window == window
            && !state.is_some_and(|state| {
                state
                    .worktree_finish_runs
                    .iter()
                    .any(|r| r.id == claim.run && r.is_active() && !r.is_initial_draft())
            })
        {
            entry.retiring = true;
        }
        !entry.retiring || entry.in_flight > 0
    });
    if registry.claims.len() != count {
        ACTIVE.store(registry.claims.len(), Ordering::Release);
        drop(registry);
        notify_others(window);
    }
}

/// Taken inside the executor, never at enqueue time. After shutdown queued
/// writes cannot start, and admitted writes retain their claim through exit.
pub(super) struct TaskLease(Option<Arc<Claim>>);

pub(super) fn enter(window: u64, run: WorktreeFinishRunId) -> Option<TaskLease> {
    #[cfg(test)]
    if window == 0 {
        return Some(TaskLease(None));
    }
    let mut registry = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = registry
        .claims
        .values_mut()
        .find(|e| !e.retiring && e.claim.window == window && e.claim.run == run)?;
    entry.in_flight += 1;
    Some(TaskLease(Some(entry.claim.clone())))
}

impl Drop for TaskLease {
    fn drop(&mut self) {
        let Some(owner) = &self.0 else {
            return;
        };
        let mut registry = WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
        let count = registry.claims.len();
        registry.claims.retain(|_, entry| {
            if !Arc::ptr_eq(&entry.claim, owner) {
                return true;
            }
            entry.in_flight -= 1;
            !entry.retiring || entry.in_flight > 0
        });
        if registry.claims.len() != count {
            ACTIVE.store(registry.claims.len(), Ordering::Release);
            drop(registry);
            notify_others(owner.window);
        }
    }
}
