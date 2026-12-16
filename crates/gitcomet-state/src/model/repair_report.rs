//! Diff two observations of one Git stop. This says what changed between
//! checks, never who made an edit, or whether it is safe to continue.
use gitcomet_core::worktree_finish::{
    FinishSnapshot, IgnoredFilesFingerprint, WorktreeEntryDigest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepairEvidence {
    Unchanged,
    Changed,
    Unknown,
}

fn fingerprints(
    before: &Option<IgnoredFilesFingerprint>,
    after: &Option<IgnoredFilesFingerprint>,
) -> RepairEvidence {
    match (before, after) {
        (
            Some(IgnoredFilesFingerprint::Verified { .. }),
            Some(IgnoredFilesFingerprint::Verified { .. }),
        ) => {
            if before == after {
                RepairEvidence::Unchanged
            } else {
                RepairEvidence::Changed
            }
        }
        _ => RepairEvidence::Unknown,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairFile {
    pub path: PathBuf,
    pub original: bool,
    pub unmerged: bool,
    pub markers: bool,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
}

impl RepairFile {
    pub fn unresolved(&self) -> bool {
        self.unmerged || self.markers
    }

    pub fn inspectable(&self) -> bool {
        !self.path.as_os_str().is_empty()
            && self
                .path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && (self.unmerged || self.staged || self.unstaged || self.untracked)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepairReport {
    pub files: Vec<RepairFile>,
    pub tracked_verified: bool,
    pub ignored: RepairEvidence,
    pub untracked: RepairEvidence,
}

fn entries(snapshot: &FinishSnapshot) -> BTreeMap<&Path, &WorktreeEntryDigest> {
    snapshot
        .dirty_entries
        .iter()
        .flatten()
        .map(|entry| (entry.path.as_path(), entry))
        .collect()
}

impl RepairReport {
    /// Missing identity is never enough to infer that a conflict was resolved.
    pub fn between(before: &FinishSnapshot, after: &FinishSnapshot) -> Option<Self> {
        let stop = before.conflict_stop.as_ref()?;
        if !before.worktree_exists
            || !after.worktree_exists
            || before.is_bare
            || after.is_bare
            || before.head.as_ref() != Some(&stop.head)
            || before.head != after.head
            || before.branch != after.branch
            || before.detached != after.detached
            || (before.operation != after.operation
                && !(matches!(
                    before.operation,
                    gitcomet_core::worktree_finish::FinishOperation::SquashMergeConflict
                ) && after.has_staged_squash()))
            || before.conflict_stop != after.conflict_stop
            || before.has_merge_head != after.has_merge_head
            || before.has_squash_msg != after.has_squash_msg
        {
            return None;
        }
        let original: BTreeSet<_> = before
            .unmerged
            .iter()
            .chain(&before.conflict_marker_paths)
            .collect();
        if original.is_empty() {
            return None;
        }
        let old = entries(before);
        let new = entries(after);
        let tracked_verified = before
            .dirty_entries
            .as_ref()
            .is_some_and(|v| v.len() == old.len())
            && after
                .dirty_entries
                .as_ref()
                .is_some_and(|v| v.len() == new.len());
        let earlier: BTreeSet<_> = before.untracked_paths.iter().collect();
        let later: BTreeSet<_> = after.untracked_paths.iter().collect();
        let unmerged: BTreeSet<_> = after.unmerged.iter().collect();
        let markers: BTreeSet<_> = after.conflict_marker_paths.iter().collect();
        let mut paths = original.clone();
        paths.extend(&unmerged);
        paths.extend(&markers);
        paths.extend(earlier.symmetric_difference(&later).copied());
        if tracked_verified {
            for (path, entry) in old.iter().chain(&new) {
                if old.get(path) != new.get(path) {
                    paths.insert(&entry.path);
                    paths.extend(entry.orig_path.as_ref());
                }
            }
        }
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let entry = new.get(path.as_path());
            let xy = entry
                .and_then(|e| e.status_code.split_once(' '))
                .map(|(_, xy)| xy.as_bytes());
            let conflict =
                unmerged.contains(path) || entry.is_some_and(|e| e.status_code.starts_with("u "));
            let changed = |index: usize| {
                !conflict && xy.and_then(|s| s.get(index)).is_some_and(|b| *b != b'.')
            };
            files.push(RepairFile {
                path: path.clone(),
                original: original.contains(path),
                unmerged: conflict,
                markers: markers.contains(path),
                staged: changed(0),
                unstaged: changed(1),
                untracked: later.contains(path),
            });
        }
        files.sort_by_key(|f| (!f.original, !f.unresolved()));
        Some(Self {
            files,
            tracked_verified,
            ignored: fingerprints(&before.ignored_fingerprint, &after.ignored_fingerprint),
            untracked: if earlier != later || before.untracked_count != after.untracked_count {
                RepairEvidence::Changed
            } else {
                fingerprints(&before.untracked_fingerprint, &after.untracked_fingerprint)
            },
        })
    }

    pub fn has_extra_changes(&self) -> bool {
        self.files.iter().any(|f| !f.original)
            || self.ignored == RepairEvidence::Changed
            || self.untracked == RepairEvidence::Changed
    }

    pub fn incomplete(&self) -> bool {
        !self.tracked_verified
            || self.ignored == RepairEvidence::Unknown
            || self.untracked == RepairEvidence::Unknown
    }

    pub(crate) fn summary(&self) -> String {
        use std::fmt::Write as _;
        let mut summary = String::new();
        if self.incomplete() {
            summary.push_str("快照不完整，無法確認全部異動。");
        }
        if self.has_extra_changes() {
            summary.push_str("原衝突清單以外也有變更，請逐一檢查。");
        }
        if self.files.iter().any(RepairFile::unresolved) {
            summary.push_str("Git 仍有未合併檔案或衝突標記。");
        } else if !self.incomplete() {
            summary.push_str("Git 未發現未合併檔案或衝突標記。");
        }
        summary.push_str("請檢查暫存差異，再決定是否手動繼續。");
        for file in self.files.iter().take(12) {
            let label = if file.original {
                "原衝突"
            } else {
                "額外異動"
            };
            let staged = if file.staged { " · 已暫存" } else { "" };
            let _ = write!(summary, "\n{label}{staged} · {:?}", file.path);
            if summary.len() > 2048 {
                break;
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests;
