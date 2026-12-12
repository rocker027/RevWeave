//! Preferences shared by all worktrees of one Git repository.

use gitcomet_core::domain::HistoryMode;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum RepositoryKey {
    CommonDir(PathBuf),
    Worktree(PathBuf),
}

impl RepositoryKey {
    pub fn storage_key(&self) -> String {
        let (prefix, path) = match self {
            Self::CommonDir(path) => ("common:", path),
            Self::Worktree(path) => ("worktree:", path),
        };
        format!("{prefix}{}", crate::session::path_storage_key(path))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryListKind {
    CommitFiles,
    RangeFiles,
    WorktreeFiles,
    CombinedUnstaged,
    Untracked,
    Unstaged,
    Staged,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryFileSort {
    #[default]
    PathAscending,
    PathDescending,
    FileTypeAscending,
    FileTypeDescending,
    EditSizeAscending,
    EditSizeDescending,
    Edits,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct SharedRepositoryPreferences {
    #[serde(with = "history_mode_serde")]
    pub history_mode: HistoryMode,
    pub pinned_items: BTreeSet<String>,
    pub collapsed_items: BTreeSet<String>,
    pub file_sorts: BTreeMap<RepositoryListKind, RepositoryFileSort>,
    pub show_hidden_files: bool,
    pub show_ignored_files: bool,
    /// Remotes whose branches the history graph leaves out.
    pub history_hidden_remotes: BTreeSet<String>,
    /// Full ref name of the branch status view's base, once the user picks one.
    pub branch_status_base: Option<String>,
    /// Oldest first, keyed by the comparison base and exact path. No file contents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reviewed_files: Vec<(String, String)>,
}

impl Default for SharedRepositoryPreferences {
    fn default() -> Self {
        Self {
            history_mode: HistoryMode::default(),
            pinned_items: BTreeSet::new(),
            collapsed_items: BTreeSet::new(),
            file_sorts: BTreeMap::new(),
            show_hidden_files: true,
            show_ignored_files: false,
            history_hidden_remotes: BTreeSet::new(),
            branch_status_base: None,
            reviewed_files: Vec::new(),
        }
    }
}

/// Updates contain only the user's changes, never a stale window's whole map.
#[derive(Clone, Debug)]
pub enum RepositoryPreferenceUpdate {
    HistoryMode(HistoryMode),
    Pin {
        key: String,
        pinned: bool,
    },
    RemovePins(BTreeSet<String>),
    CollapseItems {
        added: BTreeSet<String>,
        removed: BTreeSet<String>,
    },
    FileSort {
        list: RepositoryListKind,
        sort: RepositoryFileSort,
    },
    /// `None` leaves the other flag unchanged, including across stale menus.
    ExplorerVisibility {
        hidden: Option<bool>,
        ignored: Option<bool>,
    },
    RemoteHistoryVisibility {
        remote: String,
        hidden: bool,
    },
    BranchStatusBase(Option<String>),
    ReviewFile {
        key: String,
        version: String,
        reviewed: bool,
    },
}

impl SharedRepositoryPreferences {
    pub fn apply(&mut self, update: &RepositoryPreferenceUpdate) {
        match update {
            RepositoryPreferenceUpdate::HistoryMode(mode) => self.history_mode = *mode,
            RepositoryPreferenceUpdate::Pin { key, pinned } => {
                if *pinned {
                    self.pinned_items.insert(key.clone());
                } else {
                    self.pinned_items.remove(key);
                }
            }
            RepositoryPreferenceUpdate::RemovePins(keys) => {
                self.pinned_items.retain(|key| !keys.contains(key))
            }
            RepositoryPreferenceUpdate::CollapseItems { added, removed } => {
                self.collapsed_items.retain(|key| !removed.contains(key));
                self.collapsed_items.extend(added.iter().cloned());
            }
            RepositoryPreferenceUpdate::FileSort { list, sort } => {
                self.file_sorts.insert(*list, *sort);
            }
            RepositoryPreferenceUpdate::ExplorerVisibility { hidden, ignored } => {
                if let Some(hidden) = hidden {
                    self.show_hidden_files = *hidden;
                }
                if let Some(ignored) = ignored {
                    self.show_ignored_files = *ignored;
                }
            }
            RepositoryPreferenceUpdate::RemoteHistoryVisibility { remote, hidden } => {
                if *hidden {
                    self.history_hidden_remotes.insert(remote.clone());
                } else {
                    self.history_hidden_remotes.remove(remote);
                }
            }
            RepositoryPreferenceUpdate::ReviewFile {
                key,
                version,
                reviewed,
            } => {
                // Clearing an old window's check must not erase a newer review.
                self.reviewed_files
                    .retain(|(k, v)| k != key || (!reviewed && v != version));
                if *reviewed {
                    self.reviewed_files.push((key.clone(), version.clone()));
                    let expired = self.reviewed_files.len().saturating_sub(4096);
                    self.reviewed_files.drain(..expired);
                }
            }
            RepositoryPreferenceUpdate::BranchStatusBase(base) => {
                self.branch_status_base = base.clone();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct RepositoryPreferencesSnapshot {
    pub key: RepositoryKey,
    pub revision: u64,
    pub preferences: Arc<SharedRepositoryPreferences>,
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn review_file_updates_are_local_to_a_version_and_survive_reload() {
        let mut prefs: SharedRepositoryPreferences = serde_json::from_str("{}").unwrap();
        let mark = |version: &str, reviewed| RepositoryPreferenceUpdate::ReviewFile {
            key: "base/path".into(),
            version: version.into(),
            reviewed,
        };
        prefs.apply(&mark("v1", true));
        prefs.apply(&mark("v2", true));
        prefs.apply(&mark("v1", false));
        let mut saved: SharedRepositoryPreferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(
            saved.reviewed_files,
            vec![("base/path".to_owned(), "v2".to_owned())]
        );
        saved.apply(&mark("v2", false));
        assert!(saved.reviewed_files.is_empty());
    }
}

mod history_mode_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        mode: &HistoryMode,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let name = match mode {
            HistoryMode::FullReachable => "full_reachable",
            HistoryMode::FirstParent => "first_parent",
            HistoryMode::NoMerges => "no_merges",
            HistoryMode::MergesOnly => "merges_only",
            HistoryMode::AllBranches => "all_branches",
        };
        serializer.serialize_str(name)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<HistoryMode, D::Error> {
        let name = String::deserialize(deserializer)?;
        match name.as_str() {
            "full_reachable" => Ok(HistoryMode::FullReachable),
            "first_parent" => Ok(HistoryMode::FirstParent),
            "no_merges" => Ok(HistoryMode::NoMerges),
            "merges_only" => Ok(HistoryMode::MergesOnly),
            "all_branches" => Ok(HistoryMode::AllBranches),
            _ => Err(serde::de::Error::custom("unknown history mode")),
        }
    }
}
