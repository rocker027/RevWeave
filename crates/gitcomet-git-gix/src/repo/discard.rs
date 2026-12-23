use super::GixRepo;
use crate::util::run_git_simple_with_paths;
use gitcomet_core::domain::{DiffArea, DiscardTarget, FileStatus, FileStatusKind, Submodule};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::services::{ConflictSide, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) enum Selection<'a> {
    Paths(&'a [&'a Path]),
    Unstaged(&'a [&'a Path]),
    Reviewed(&'a [DiscardTarget]),
}

fn changed_since_review() -> Error {
    Error::new(ErrorKind::Backend(
        "The selected files have changed. Review them again. Nothing was discarded.".to_string(),
    ))
}

fn check_review(
    expected: Option<&DiscardTarget>,
    entry: &FileStatus,
    area: DiffArea,
    module: Option<&Submodule>,
) -> Result<()> {
    if let Some(target) = expected
        && (target.entry != *entry || target.area != area || target.submodule.as_deref() != module)
    {
        return Err(changed_since_review());
    }
    Ok(())
}

impl GixRepo {
    pub(super) fn discard_worktree_changes_impl(&self, selection: Selection<'_>) -> Result<()> {
        let unstaged_only = matches!(selection, Selection::Unstaged(_));
        let reviewed = matches!(selection, Selection::Reviewed(_));
        let mut selected: FxHashMap<&Path, Option<&DiscardTarget>> = FxHashMap::default();
        match selection {
            Selection::Paths(paths) | Selection::Unstaged(paths) => {
                selected.extend(paths.iter().map(|&path| (path, None)));
            }
            Selection::Reviewed(targets) => {
                selected.reserve(targets.len());
                for target in targets {
                    if selected.insert(&target.entry.path, Some(target)).is_some() {
                        return Err(changed_since_review());
                    }
                }
            }
        }
        if selected.is_empty() {
            return Ok(());
        }

        let status = self.status_impl()?;
        let modules = self.list_submodules_impl()?;
        let by_path: FxHashMap<_, _> = modules.iter().map(|m| (m.path.as_path(), m)).collect();
        let mut checkout_paths = Vec::new();
        let mut submodule_update_paths = Vec::new();
        let mut clean_paths = Vec::new();
        let mut conflicted_paths = Vec::new();
        let mut remove_paths = Vec::new();

        // Consume each path at most once. A worktree change takes precedence
        // over a staged addition, which would otherwise remove the whole file.
        // Validate against this same read before issuing any Git writes.
        for entry in status.unstaged.iter() {
            let path = entry.path.as_path();
            let Some(expected) = selected.remove(path) else {
                continue;
            };
            let module = by_path.get(path).copied();
            if unstaged_only && module.is_some() {
                continue;
            }
            check_review(expected, entry, DiffArea::Unstaged, module)?;
            match entry.kind {
                FileStatusKind::Conflicted => conflicted_paths.push(path),
                FileStatusKind::Untracked => clean_paths.push(path),
                _ if module.is_some() => submodule_update_paths.push(path),
                _ => checkout_paths.push(path),
            }
        }

        if !unstaged_only && !selected.is_empty() {
            for entry in status.staged.iter() {
                let path = entry.path.as_path();
                let Some(expected) = selected.remove(path) else {
                    continue;
                };
                let module = by_path.get(path).copied();
                check_review(expected, entry, DiffArea::Staged, module)?;
                match entry.kind {
                    FileStatusKind::Conflicted => conflicted_paths.push(path),
                    // git rm of a gitlink also edits .gitmodules, outside
                    // the set of files approved in a folder review.
                    FileStatusKind::Added if reviewed && module.is_some() => {
                        return Err(Error::new(ErrorKind::Backend(
                            "Remove newly added submodules separately. Nothing was discarded."
                                .to_string(),
                        )));
                    }
                    FileStatusKind::Added => remove_paths.push(path),
                    _ if reviewed => return Err(changed_since_review()),
                    _ => {}
                }
            }
        }
        if reviewed && !selected.is_empty() {
            return Err(changed_since_review());
        }
        if conflicted_paths
            .iter()
            .any(|path| by_path.contains_key(*path))
        {
            return Err(Error::new(ErrorKind::Backend(
                "Cannot discard changes for conflicted submodules.".to_string(),
            )));
        }

        // Both regular checkout and checkout --ours can delete an entire
        // directory that replaced the file. Check every destination before
        // resolving even the first conflict or removing any selected path.
        let discarded: FxHashSet<&Path> =
            clean_paths.iter().chain(&remove_paths).copied().collect();
        for path in checkout_paths.iter().chain(&conflicted_paths) {
            if let Some(blocker) = checkout_blocker(&self.spec.workdir, path, &discarded) {
                return Err(Error::new(ErrorKind::Backend(blocked_discard_message(
                    path, &blocker,
                ))));
            }
        }

        for path in conflicted_paths {
            self.checkout_conflict_side_impl(path, ConflictSide::Ours)?;
        }

        // Keep behavior deterministic for mixed selections.
        if !remove_paths.is_empty() {
            run_git_simple_with_paths(
                &self.spec.workdir,
                "git rm -f",
                &["rm", "-f"],
                &remove_paths,
            )?;
        }
        if !clean_paths.is_empty() {
            run_git_simple_with_paths(
                &self.spec.workdir,
                "git clean -fd",
                &["clean", "-fd"],
                &clean_paths,
            )?;
        }
        if !submodule_update_paths.is_empty() {
            // `git checkout -- <submodule>` does not reliably move the nested HEAD back to the
            // superproject-recorded commit. Use a path-scoped submodule update instead so discard
            // actually checks out the recorded pointer again.
            run_git_simple_with_paths(
                &self.spec.workdir,
                "git submodule update --checkout --force",
                &["submodule", "update", "--checkout", "--force"],
                &submodule_update_paths,
            )?;
        }
        if !checkout_paths.is_empty() {
            run_git_simple_with_paths(
                &self.spec.workdir,
                "git checkout --",
                &["checkout"],
                &checkout_paths,
            )?;
        }

        Ok(())
    }
}

/// What restoring `path` would delete that `discarded` does not remove first:
/// a directory now at `path` holding anything else, or a file or symlink
/// standing where one of its parent directories goes.
fn checkout_blocker(workdir: &Path, path: &Path, discarded: &FxHashSet<&Path>) -> Option<PathBuf> {
    for parent in path.ancestors().skip(1) {
        if parent.as_os_str().is_empty() || discarded.contains(parent) {
            continue;
        }
        if fs::symlink_metadata(workdir.join(parent)).is_ok_and(|metadata| !metadata.is_dir()) {
            return Some(parent.to_path_buf());
        }
    }
    let is_directory =
        fs::symlink_metadata(workdir.join(path)).is_ok_and(|metadata| metadata.is_dir());
    (is_directory && holds_undiscarded(workdir, path, discarded)).then(|| path.to_path_buf())
}

/// Whether the directory `dir` holds anything but empty directories and what
/// `discarded` names. Unreadable contents count as held.
fn holds_undiscarded(workdir: &Path, dir: &Path, discarded: &FxHashSet<&Path>) -> bool {
    let Ok(entries) = fs::read_dir(workdir.join(dir)) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok(entry) = entry else {
            return true;
        };
        let path = dir.join(entry.file_name());
        if discarded.contains(path.as_path()) {
            return false;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => holds_undiscarded(workdir, &path, discarded),
            _ => true,
        }
    })
}

fn blocked_discard_message(path: &Path, blocker: &Path) -> String {
    if blocker == path {
        format!(
            "Cannot discard changes to {}: a directory now stands there, and restoring the file \
             would delete it with files this discard leaves out. Move the directory, or discard \
             its files too.",
            path.display()
        )
    } else {
        format!(
            "Cannot discard changes to {}: {} is now a file, and restoring the path would delete \
             it. Move it, or discard it too.",
            path.display(),
            blocker.display()
        )
    }
}
