//! Saved commit identities and the profile selected for each working directory.
use super::{
    SessionUpdate, UnreadableSession, default_session_file_path, path_storage_key,
    update_session_file_with_policy,
};
use gitcomet_core::commit_identity::CommitIdentity;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct CommitProfile {
    pub id: String,
    pub label: String,
    pub name: String,
    pub email: String,
}

impl CommitProfile {
    pub fn identity(&self) -> CommitIdentity {
        CommitIdentity {
            name: self.name.clone(),
            email: self.email.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct CommitProfiles {
    #[serde(deserialize_with = "read_profiles")]
    pub profiles: Vec<CommitProfile>,
    /// Keys use the same reversible path encoding as the rest of the session.
    #[serde(deserialize_with = "read_selections")]
    active_by_workdir: BTreeMap<String, String>,
}

// Follow the session's per-entry recovery policy for independently saved identities.
fn read_profiles<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CommitProfile>, D::Error> {
    let serde_json::Value::Array(entries) = serde_json::Value::deserialize(d)? else {
        return Ok(Vec::new());
    };
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

fn read_selections<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    let serde_json::Value::Object(entries) = serde_json::Value::deserialize(d)? else {
        return Ok(BTreeMap::new());
    };
    Ok(entries
        .into_iter()
        .filter_map(|(path, id)| match id {
            serde_json::Value::String(id) => Some((path, id)),
            _ => None,
        })
        .collect())
}

pub enum CommitProfileChange {
    Save {
        id: Option<String>,
        label: String,
        name: String,
        email: String,
        activate_for: Option<PathBuf>,
    },
    Select {
        workdir: PathBuf,
        id: Option<String>,
    },
    Remove {
        id: String,
    },
}

fn missing_profile() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "The commit profile no longer exists.",
    )
}

impl CommitProfiles {
    pub(super) fn is_empty(&self) -> bool {
        self.profiles.is_empty() && self.active_by_workdir.is_empty()
    }

    pub fn active_for(&self, workdir: &Path) -> Option<&CommitProfile> {
        let id = self.active_by_workdir.get(&path_storage_key(workdir))?;
        self.profiles.iter().find(|profile| &profile.id == id)
    }

    pub fn apply(&mut self, change: CommitProfileChange) -> io::Result<()> {
        match change {
            CommitProfileChange::Save {
                id,
                label,
                name,
                email,
                activate_for,
            } => {
                let label = label.trim();
                if label.is_empty() || label.chars().any(char::is_control) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Enter a profile name.",
                    ));
                }
                let profile = CommitProfile {
                    id: id.clone().unwrap_or_else(|| Uuid::new_v4().to_string()),
                    label: label.to_owned(),
                    name: name.trim().to_owned(),
                    email: email.trim().to_owned(),
                };
                profile
                    .identity()
                    .validate()
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
                if let Some(id) = &id {
                    let existing = self
                        .profiles
                        .iter_mut()
                        .find(|p| &p.id == id)
                        .ok_or_else(missing_profile)?;
                    *existing = profile.clone();
                } else {
                    self.profiles.push(profile.clone());
                }
                if let Some(workdir) = activate_for {
                    self.active_by_workdir
                        .insert(path_storage_key(&workdir), profile.id);
                }
            }
            CommitProfileChange::Select { workdir, id } => {
                let key = path_storage_key(&workdir);
                if let Some(id) = id {
                    if !self.profiles.iter().any(|profile| profile.id == id) {
                        return Err(missing_profile());
                    }
                    self.active_by_workdir.insert(key, id);
                } else {
                    self.active_by_workdir.remove(&key);
                }
            }
            CommitProfileChange::Remove { id } => {
                self.profiles.retain(|profile| profile.id != id);
                self.active_by_workdir.retain(|_, selected| selected != &id);
            }
        }
        Ok(())
    }
}

pub fn commit_profiles_persistence_enabled() -> bool {
    default_session_file_path().is_some()
}

pub fn update_commit_profiles(change: CommitProfileChange) -> io::Result<CommitProfiles> {
    let path = default_session_file_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "The RevWeave session file is unavailable.",
        )
    })?;
    update_commit_profiles_to_path(change, &path)
}

pub fn update_commit_profiles_to_path(
    change: CommitProfileChange,
    path: &Path,
) -> io::Result<CommitProfiles> {
    let mut result = Ok(CommitProfiles::default());
    update_session_file_with_policy(path, UnreadableSession::Reject, |file| {
        let old = &file.commit_profiles;
        let mut updated = old.clone();
        match updated.apply(change) {
            Ok(()) => {
                let changed = &updated != old;
                result = Ok(updated.clone());
                if changed {
                    file.commit_profiles = updated;
                    SessionUpdate::Write
                } else {
                    SessionUpdate::Unchanged
                }
            }
            Err(error) => {
                result = Err(error);
                SessionUpdate::Unchanged
            }
        }
    })?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{UiSettings, load_from_path, persist_ui_settings_to_path};

    fn create(label: &str, workdir: Option<&Path>) -> CommitProfileChange {
        CommitProfileChange::Save {
            id: None,
            label: label.into(),
            name: format!(" {label} Author "),
            email: format!("{}@example.test", label.to_lowercase()),
            activate_for: workdir.map(Path::to_owned),
        }
    }

    #[test]
    fn commit_profiles_survive_writers_and_scope_selection_to_the_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session.json");
        let worktree = tmp.path().join("work");
        let personal_tree = tmp.path().join("personal");
        std::fs::write(&file, r#"{"version":5,"theme_mode":"dark"}"#).unwrap();
        assert_eq!(
            load_from_path(&file).commit_profiles,
            CommitProfiles::default()
        );
        std::thread::scope(|threads| {
            threads.spawn(|| {
                update_commit_profiles_to_path(create("Work", Some(&worktree)), &file).unwrap()
            });
            threads.spawn(|| {
                update_commit_profiles_to_path(create("Personal", Some(&personal_tree)), &file)
                    .unwrap()
            });
            threads.spawn(|| {
                persist_ui_settings_to_path(
                    UiSettings {
                        ui_language: Some("zh-TW".into()),
                        ..Default::default()
                    },
                    &file,
                )
                .unwrap()
            });
        });
        let session = load_from_path(&file);
        assert_eq!(session.theme_mode.as_deref(), Some("dark"));
        assert_eq!(session.ui_language.as_deref(), Some("zh-TW"));
        let profiles = session.commit_profiles;
        assert_eq!(profiles.profiles.len(), 2);
        let work = profiles.active_for(&worktree).unwrap();
        let personal = profiles.active_for(&personal_tree).unwrap();
        assert_eq!(work.identity().name, "Work Author");
        assert_eq!(personal.label, "Personal");
        assert!(profiles.active_for(tmp.path()).is_none());

        let selected = update_commit_profiles_to_path(
            CommitProfileChange::Select {
                workdir: personal_tree.clone(),
                id: Some(work.id.clone()),
            },
            &file,
        )
        .unwrap();
        assert_eq!(selected.active_for(&personal_tree), Some(work));
        let edited = update_commit_profiles_to_path(
            CommitProfileChange::Save {
                id: Some(work.id.clone()),
                label: "Team".into(),
                name: "New Author".into(),
                email: "team@example.test".into(),
                activate_for: None,
            },
            &file,
        )
        .unwrap();
        assert_eq!(edited.active_for(&personal_tree).unwrap().label, "Team");
        assert_eq!(
            edited.active_for(&worktree).unwrap().identity().name,
            "New Author"
        );

        let reset = update_commit_profiles_to_path(
            CommitProfileChange::Select {
                workdir: personal_tree.clone(),
                id: None,
            },
            &file,
        )
        .unwrap();
        assert!(reset.active_for(&personal_tree).is_none());
        assert!(reset.active_for(&worktree).is_some());
        let removed = update_commit_profiles_to_path(
            CommitProfileChange::Remove {
                id: work.id.clone(),
            },
            &file,
        )
        .unwrap();
        assert!(removed.active_for(&worktree).is_none());
        assert_eq!(removed.profiles.as_slice(), std::slice::from_ref(personal));
        assert_eq!(load_from_path(&file).commit_profiles, removed);
    }

    #[test]
    fn commit_profiles_preserve_valid_siblings_when_one_saved_entry_is_malformed() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("session.json");
        let saved =
            update_commit_profiles_to_path(create("Work", Some(temp.path())), &file).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        json["commit_profiles"]["profiles"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id": "partial", "name": "Missing email"}));
        json["commit_profiles"]["active_by_workdir"]["broken"] = serde_json::json!(true);
        std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(load_from_path(&file).commit_profiles, saved);
        update_commit_profiles_to_path(create("Personal", None), &file).unwrap();
        let loaded = load_from_path(&file).commit_profiles;
        assert_eq!(loaded.profiles.len(), 2);
        assert_eq!(
            loaded.active_for(temp.path()),
            saved.active_for(temp.path())
        );
    }

    #[test]
    fn commit_profiles_preserve_unreadable_or_newer_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        for bytes in [r#"{invalid"#, r#"{"version":999,"unknown":"valuable"}"#] {
            std::fs::write(&path, bytes).unwrap();
            let err = update_commit_profiles_to_path(create("Work", None), &path).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn commit_profiles_reject_invalid_edits_and_stale_ids_without_overwriting_session() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session.json");
        let initial =
            update_commit_profiles_to_path(create("Work", Some(tmp.path())), &file).unwrap();
        let previous = std::fs::read(&file).unwrap();
        let id = initial.profiles[0].id.clone();
        for change in [
            CommitProfileChange::Save {
                id: Some(id),
                label: "Work".into(),
                name: "<invalid>".into(),
                email: "team@example.test".into(),
                activate_for: None,
            },
            CommitProfileChange::Save {
                id: None,
                label: "  ".into(),
                name: "A".into(),
                email: "a@example.test".into(),
                activate_for: None,
            },
            CommitProfileChange::Save {
                id: Some("removed".into()),
                label: "Work".into(),
                name: "A".into(),
                email: "a@example.test".into(),
                activate_for: None,
            },
            CommitProfileChange::Select {
                workdir: tmp.path().into(),
                id: Some("removed".into()),
            },
        ] {
            assert!(update_commit_profiles_to_path(change, &file).is_err());
            assert_eq!(std::fs::read(&file).unwrap(), previous);
        }
        assert_eq!(load_from_path(&file).commit_profiles, initial);
    }
}
