//! The preflight here mirrors the path categories in gitcomet-git-gix's discard.
//! Always keep the paths sent to Git separate from the escaped display strings.
use super::*;
use crate::view::status_position_cache::status_entry_for_path;
use gitcomet_core::domain::{DiscardTarget, FileConflictKind, FileStatus, Submodule};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Action {
    RemoveUntracked,
    RemoveAdded,
    RemoveConflict,
    ResetSubmodule,
    ResolveOurs,
    Restore,
}

impl Action {
    pub(super) fn deletes(self) -> bool {
        matches!(
            self,
            Self::RemoveUntracked | Self::RemoveAdded | Self::RemoveConflict
        )
    }

    fn worktree(entry: &FileStatus, submodule: bool) -> Result<Self, Problem> {
        match entry.kind {
            FileStatusKind::Conflicted if submodule => Err(Problem::ConflictedSubmodule),
            FileStatusKind::Conflicted => Ok(Self::conflict(entry.conflict)),
            FileStatusKind::Untracked => Ok(Self::RemoveUntracked),
            _ if submodule => Ok(Self::ResetSubmodule),
            _ => Ok(Self::Restore),
        }
    }

    fn conflict(conflict: Option<FileConflictKind>) -> Self {
        use FileConflictKind::{AddedByThem, BothDeleted, DeletedByUs};
        match conflict {
            Some(AddedByThem | BothDeleted | DeletedByUs) => Self::RemoveConflict,
            _ => Self::ResolveOurs,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Item {
    pub(super) target: usize,
    pub(super) action: Action,
}

// A review of the entire worktree pins the immutable status it showed. It
// needs only row numbers until confirmation. Never resolve them against a
// later status, even when both snapshots happen to have the same length.
#[derive(Debug, Eq, PartialEq)]
enum Targets {
    Selection(Arc<[DiscardTarget]>),
    Worktree {
        entries: Arc<Vec<FileStatus>>,
        modules: Arc<Vec<Submodule>>,
        approved: Vec<usize>,
    },
}

impl Default for Targets {
    fn default() -> Self {
        Self::Selection(Arc::default())
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
pub(super) struct Plan {
    // Present deletions first. Keep the approved targets in selection order.
    pub(super) items: Vec<Item>,
    targets: Targets,
    pub(super) skipped_submodules: usize,
    pub(super) skipped_staged: usize,
    pub(super) deletions: usize,
    actions: [bool; Action::Restore as usize + 1],
}

impl Plan {
    pub(super) fn read(
        repo: &RepoState,
        request: &Request,
        pane: &DetailsPaneView,
    ) -> Result<Self, Problem> {
        let paths = match request {
            Request::Files {
                area,
                path: Some(path),
            } => {
                pane.status_selected_paths_for_action(repo.id, *area, path)
                    .0
            }
            Request::Files { area, path: None } => {
                pane.status_selected_paths_for_area(repo.id, *area).to_vec()
            }
            Request::Folder { section, folder } => pane
                .status_section_entries(repo, *section)
                .ok_or(Problem::Reading)?
                .iter()
                .filter(|entry| entry.path.starts_with(folder))
                .map(|entry| entry.path.clone())
                .collect(),
            Request::All => return Self::all(repo),
        };
        Self::from_paths(repo, request.area(), paths)
    }

    pub(super) fn all(repo: &RepoState) -> Result<Self, Problem> {
        let entries = repo
            .status_source_for_area(DiffArea::Unstaged)
            .ok_or(Problem::Reading)?;
        let mut plan = Self {
            items: Vec::with_capacity(entries.len()),
            ..Self::default()
        };
        let mut approved = Vec::with_capacity(entries.len());
        for (index, entry) in
            destructive_confirms::discard_all_entries(repo).ok_or(Problem::Reading)?
        {
            plan.push(Action::worktree(entry, false)?);
            approved.push(index);
        }
        plan.skipped_submodules = entries.len() - approved.len();
        plan.targets = Targets::Worktree {
            entries: Arc::clone(entries),
            modules: Arc::clone(repo.submodules.ready().ok_or(Problem::Reading)?),
            approved,
        };
        plan.items.sort_by_key(|item| item.action);
        Ok(plan)
    }

    // Only the whole-worktree review is independent of view-local filters
    // and selection. Reuse it on activation only while both inputs are pinned.
    pub(super) fn same_worktree(&self, repo: &RepoState) -> bool {
        let Targets::Worktree {
            entries, modules, ..
        } = &self.targets
        else {
            return false;
        };
        repo.status_source_for_area(DiffArea::Unstaged)
            .is_some_and(|current| Arc::ptr_eq(entries, current))
            && repo
                .submodules
                .ready()
                .is_some_and(|current| Arc::ptr_eq(modules, current))
    }

    // Index only the requested paths. Searching the entire status for each
    // selected item makes a large folder or a conflict-heavy selection quadratic.
    pub(super) fn from_paths(
        repo: &RepoState,
        area: DiffArea,
        paths: Vec<PathBuf>,
    ) -> Result<Self, Problem> {
        let worktree = repo.worktree_status_entries().ok_or(Problem::Reading)?;
        if let [path] = paths.as_slice() {
            // Don't hash every row for the usual single-file action.
            let staged = if area == DiffArea::Staged {
                repo.staged_status_entries().ok_or(Problem::Reading)?;
                Some(status_entry_for_path(repo, area, path).ok_or(Problem::Missing)?)
            } else {
                None
            };
            let (entry, area) =
                if let Some(entry) = status_entry_for_path(repo, DiffArea::Unstaged, path) {
                    (entry, DiffArea::Unstaged)
                } else {
                    (staged.ok_or(Problem::Missing)?, DiffArea::Staged)
                };
            let submodule = repo
                .submodules
                .ready()
                .and_then(|list| list.iter().find(|module| module.path == *path))
                .map(|module| Box::new(module.clone()));
            return Self::build(std::iter::once(Ok(DiscardTarget {
                entry: entry.clone(),
                area,
                submodule,
            })));
        }

        let mut lookup: FxHashMap<&Path, usize> = FxHashMap::default();
        lookup.reserve(paths.len());
        for (i, path) in paths.iter().enumerate() {
            if lookup.insert(path.as_path(), i).is_some() {
                return Err(Problem::Missing);
            }
        }
        let mut selected = vec![None; paths.len()];
        if area == DiffArea::Staged {
            let staged = repo.staged_status_entries().ok_or(Problem::Reading)?;
            for entry in staged {
                if let Some(&i) = lookup.get(entry.path.as_path()) {
                    selected[i] = Some((entry, false));
                }
            }
            if selected.iter().any(Option::is_none) {
                return Err(Problem::Missing);
            }
        }
        for entry in worktree {
            if let Some(&i) = lookup.get(entry.path.as_path()) {
                selected[i] = Some((entry, true));
            }
        }
        drop(lookup);
        let modules: FxHashMap<_, _> = repo
            .submodules
            .ready()
            .into_iter()
            .flat_map(|list| list.iter().map(|module| (module.path.as_path(), module)))
            .collect();
        Self::build(paths.into_iter().zip(selected).map(|(path, selected)| {
            let (entry, in_worktree) = selected.ok_or(Problem::Missing)?;
            Ok(DiscardTarget {
                submodule: modules
                    .get(path.as_path())
                    .map(|module| Box::new((*module).clone())),
                entry: FileStatus {
                    path,
                    kind: entry.kind,
                    conflict: entry.conflict,
                },
                area: if in_worktree {
                    DiffArea::Unstaged
                } else {
                    DiffArea::Staged
                },
            })
        }))
    }

    fn build(
        source: impl Iterator<Item = Result<DiscardTarget, Problem>>,
    ) -> Result<Self, Problem> {
        let capacity = source.size_hint().1.unwrap_or_default();
        let mut targets = Vec::with_capacity(capacity);
        let mut plan = Self {
            items: Vec::with_capacity(capacity),
            ..Self::default()
        };
        for target in source {
            let target = target?;
            let action = match (target.area, target.entry.kind) {
                (_, FileStatusKind::Conflicted) | (DiffArea::Unstaged, _) => {
                    Action::worktree(&target.entry, target.submodule.is_some())?
                }
                (DiffArea::Staged, FileStatusKind::Added) if target.submodule.is_some() => {
                    return Err(Problem::AddedSubmodule);
                }
                (DiffArea::Staged, FileStatusKind::Added) => Action::RemoveAdded,
                (DiffArea::Staged, _) => {
                    // git checkout without a revision would not undo staged changes.
                    plan.skipped_staged += 1;
                    continue;
                }
            };
            plan.push(action);
            targets.push(target);
        }
        plan.targets = Targets::Selection(targets.into());
        plan.items.sort_by_key(|item| item.action);
        Ok(plan)
    }

    fn push(&mut self, action: Action) {
        self.actions[action as usize] = true;
        self.deletions += usize::from(action.deletes());
        self.items.push(Item {
            target: self.items.len(),
            action,
        });
    }

    pub(super) fn path(&self, item: &Item) -> &Path {
        match &self.targets {
            Targets::Selection(targets) => &targets[item.target].entry.path,
            Targets::Worktree {
                entries, approved, ..
            } => &entries[approved[item.target]].path,
        }
    }

    pub(super) fn reviewed_targets(&self) -> Arc<[DiscardTarget]> {
        match &self.targets {
            Targets::Selection(targets) => Arc::clone(targets),
            Targets::Worktree {
                entries, approved, ..
            } => approved
                .iter()
                .map(|&i| DiscardTarget {
                    entry: entries[i].clone(),
                    area: DiffArea::Unstaged,
                    submodule: None,
                })
                .collect(),
        }
    }

    pub(super) fn has(&self, action: Action) -> bool {
        self.actions[action as usize]
    }

    pub(super) fn conflict_note(&self) -> Option<&'static str> {
        (self.has(Action::ResolveOurs) || self.has(Action::RemoveConflict))
            .then_some("Conflicts use our side (ours) and are staged as resolved. Paths missing on our side are deleted.")
    }

    pub(super) fn message(&self, repo_id: RepoId, lifetime: RepoLifetime) -> Msg {
        Msg::DiscardReviewed {
            repo_id,
            lifetime,
            targets: self.reviewed_targets(),
        }
    }
}
