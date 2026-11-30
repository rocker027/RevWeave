//! Git's path-limited stash still records every staged change in its index parent.
//! Build both the isolated stash index and the real index's final contents before
//! touching working files. The real Git index lock excludes concurrent writers.
use super::GixRepo;
use super::patch::write_pathspec_file;
use crate::util::{
    path_buf_from_git_bytes, push_literal_pathspec_file, run_git_capture, run_git_capture_bytes,
    run_git_simple,
};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::path_utils::validated_repo_relative_path;
use gitcomet_core::services::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Backend(message.into()))
}

impl GixRepo {
    pub(super) fn stash_create_selected_impl(
        &self,
        message: &str,
        paths: &[PathBuf],
    ) -> Result<()> {
        let selected: BTreeSet<_> = paths
            .iter()
            .map(|p| validated_repo_relative_path(p))
            .collect::<std::io::Result<_>>()?;
        if selected.is_empty() {
            return Err(invalid("Select at least one changed file to stash."));
        }
        let index = self.repo().index_path();
        let mut lock = gix::lock::File::acquire_to_update_resource(
            &index,
            gix::lock::acquire::Fail::Immediately,
            None,
            0,
        )
        .map_err(|e| {
            invalid(format!(
                "Could not lock the index for the selected stash: {e}"
            ))
        })?;
        // Ask Git for the current spelling and kind of every selected path.
        // A directory pathspec would also select children the user never chose.
        let head = self
            .head_commit_id_impl()?
            .ok_or_else(|| invalid("A stash requires an initial commit."))?;
        let pathspec = self.selected_stash_pathspec(&selected)?;
        let temp = tempfile::tempdir()?;
        let final_index = temp.path().join("final");
        let stash_index = temp.path().join("stash");
        let permissions = match fs::symlink_metadata(&index) {
            Ok(metadata) if metadata.is_file() => {
                fs::copy(&index, &final_index)?;
                Some(metadata.permissions())
            }
            Ok(_) => {
                return Err(invalid(
                    "Cannot prepare a selected stash with a non-regular index.",
                ));
            }
            // An empty initial commit can have a working tree but no index yet.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let command = |index: &Path| {
            let mut cmd = self.git_workdir_cmd();
            cmd.env("GIT_INDEX_FILE", index);
            cmd
        };
        let mut write_tree = command(&final_index);
        write_tree.arg("write-tree");
        let original_tree = run_git_capture(write_tree, "git write-tree for selected stash")?;
        let mut seed = command(&stash_index);
        seed.arg("read-tree").arg(head.as_ref());
        run_git_simple(seed, "git read-tree for selected stash")?;
        for (index, tree) in [
            (&stash_index, original_tree.trim()),
            (&final_index, head.as_ref()),
        ] {
            let mut reset = command(index);
            reset.args(["reset", "-q", tree]);
            push_literal_pathspec_file(&mut reset, pathspec.path());
            run_git_simple(reset, "git reset selected stash paths in a temporary index")?;
        }

        // Prepare even the locked index file before stash cleanup starts. On a
        // Git error the original index remains in place. On success one rename
        // installs it, retaining permissions and all unselected staged entries.
        let mut prepared = fs::File::open(&final_index)?;
        lock.with_mut(|file| {
            std::io::copy(&mut prepared, file)?;
            if let Some(permissions) = permissions {
                file.set_permissions(permissions)?;
            }
            file.sync_all()
        })?;
        let mut stash = command(&stash_index);
        stash.args(["stash", "push", "--include-untracked"]);
        if !message.is_empty() {
            stash.arg("-m").arg(message);
        }
        push_literal_pathspec_file(&mut stash, pathspec.path());
        let read_tip = || -> Result<Option<gix::ObjectId>> {
            crate::refs::find(&self.reopen_repo()?, b"refs/stash")?
                .map(|mut reference| {
                    reference
                        .follow_to_object()
                        .map(|id| id.detach())
                        .map_err(crate::refs::failure)
                })
                .transpose()
        };
        let before = read_tip()?;
        let incomplete = |reason: String| {
            let evidence = match read_tip() {
                Ok(Some(id)) if Some(id) != before =>
                    format!("The stash ref now points to {id}. Inspect this entry and the working files before retrying."),
                Ok(_) => "No new stash tip was observed. Check the working files before retrying.".to_string(),
                Err(_) => "The stash ref could not be verified. Check the stash list and working files before retrying.".to_string(),
            };
            invalid(format!(
                "{reason} The original index was retained. {evidence}"
            ))
        };
        if self.head_commit_id_impl()?.as_ref() != Some(&head) {
            return Err(invalid(
                "HEAD changed while preparing the selected stash. Refresh the selection.",
            ));
        }
        run_git_simple(stash, "git stash push selected files")
            .map_err(|err| incomplete(format!("Git could not finish the selected stash: {err}")))?;
        if self.head_commit_id_impl().ok().flatten().as_ref() != Some(&head) {
            return Err(incomplete(
                "HEAD changed or could not be verified after the stash command.".into(),
            ));
        }
        lock.commit()
            .map_err(|err| incomplete(format!("Could not install the prepared index: {err}")))?;
        Ok(())
    }

    fn selected_stash_pathspec(
        &self,
        selected: &BTreeSet<PathBuf>,
    ) -> Result<tempfile::NamedTempFile> {
        let mut cmd = self.git_workdir_cmd();
        cmd.args([
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--untracked-files=all",
            "--renames",
            "-z",
        ]);
        let bytes = run_git_capture_bytes(cmd, "git status before selected stash")?;
        let mut records = bytes.split(|b| *b == 0);
        let mut chosen = BTreeMap::new();
        while let Some(record) = records.next() {
            if record.is_empty() {
                continue;
            }
            let (prefix_fields, supported) = match record[0] {
                b'1' => (8, true),
                b'?' => (1, true),
                b'2' => (9, false),
                b'u' => return Err(invalid("Resolve conflicts before creating a stash.")),
                _ => {
                    return Err(invalid(
                        "Unrecognized Git status while preparing the selected stash.",
                    ));
                }
            };
            let fields: Vec<_> = record.splitn(prefix_fields + 1, |b| *b == b' ').collect();
            let raw = fields.get(prefix_fields).ok_or_else(|| {
                invalid("Incomplete Git status while preparing the selected stash.")
            })?;
            let path = path_buf_from_git_bytes(raw, "selected stash path")?;
            if record[0] == b'2' {
                let old = records
                    .next()
                    .ok_or_else(|| invalid("Missing rename source in Git status."))?;
                let old = path_buf_from_git_bytes(old, "selected stash rename")?;
                if selected.contains(&old) || overlaps_selected_directory(selected, &old) {
                    return Err(invalid(
                        "Stashing a selection containing a rename is unsupported.",
                    ));
                }
            }
            if overlaps_selected_directory(selected, &path) {
                return Err(invalid(format!(
                    "The selection overlaps a file/directory change at {}.",
                    path.display()
                )));
            }
            if !selected.contains(&path) {
                continue;
            }
            // With an index deletion, Git can record the stash and then fail
            // its path-limited cleanup because the path is absent from the index.
            if record[0] == b'1' && fields[1].first() == Some(&b'D') {
                return Err(invalid(format!(
                    "Unstage the deletion of {} before stashing selected files.",
                    path.display()
                )));
            }
            if !supported
                || (record[0] == b'1' && (fields[2] != b"N..." || fields[1].contains(&b'T')))
                || self.spec.workdir.join(&path).is_dir()
            {
                return Err(invalid(format!(
                    "Stash individual files only; review the selection at {}.",
                    path.display()
                )));
            }
            if chosen.insert(path, *raw).is_some() {
                return Err(invalid(
                    "The selection contains overlapping tracked and untracked changes.",
                ));
            }
        }
        if chosen.len() != selected.len() {
            return Err(invalid(
                "The selected files changed or are no longer available. Refresh the selection.",
            ));
        }
        write_pathspec_file(chosen.into_values())
    }
}

// A literal file pathspec can still match descendants. Also catch selection
// below a path that used to be a file in HEAD, including a rename source.
fn overlaps_selected_directory(selected: &BTreeSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().skip(1).any(|p| selected.contains(p))
        || selected
            .range::<Path, _>((std::ops::Bound::Excluded(path), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|child| child.starts_with(path))
}
