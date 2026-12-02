//! Commit profiles are shared between windows, with a selection per working directory.
use super::*;
use gitcomet_core::commit_identity::CommitIdentity;
use gitcomet_state::session::{CommitProfileChange, CommitProfiles};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub(super) struct SharedCommitProfiles(Arc<RwLock<Arc<CommitProfiles>>>);
impl gpui::Global for SharedCommitProfiles {}

pub(super) enum CommitProfileEdit {
    Select(Option<String>),
    Save {
        id: Option<String>,
        label: String,
        name: String,
        email: String,
    },
    Remove(String),
}

pub(super) fn attach(
    store: &AppStore,
    initial: &CommitProfiles,
    window: &Window,
    cx: &mut gpui::Context<GitCometView>,
) {
    if !cx.has_global::<SharedCommitProfiles>() {
        cx.set_global(SharedCommitProfiles(Arc::new(RwLock::new(Arc::new(
            initial.clone(),
        )))));
    }
    let shared = cx.global::<SharedCommitProfiles>().0.clone();
    store.set_commit_profile_resolver(Some(Arc::new(move |path| {
        shared
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .active_for(path)
            .map(|profile| profile.identity())
    })));
    cx.observe_global_in::<SharedCommitProfiles>(window, |view, window, cx| {
        view.popover_host
            .update(cx, |host, cx| host.dismiss_commit_profile_menu(window, cx));
        gpui::AppContext::notify(cx, view.title_bar.entity_id());
        gpui::AppContext::notify(cx, view.details_pane.entity_id());
    })
    .detach();
}

pub(super) fn snapshot(cx: &App) -> Arc<CommitProfiles> {
    cx.global::<SharedCommitProfiles>()
        .0
        .read()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
}

pub(super) fn active_signature(path: &Path, cx: &App) -> Option<String> {
    let profiles = cx
        .try_global::<SharedCommitProfiles>()?
        .0
        .read()
        .unwrap_or_else(|err| err.into_inner());
    let profile = profiles.active_for(path)?;
    Some(format!("{} <{}>", profile.name, profile.email))
}

/// Used on the background executor when the user opens the default profile.
/// `git var` includes per-repository config, conditional includes and Git's
/// author environment in the same precedence order as a new commit.
pub(super) fn default_signature(store: &AppStore, path: &Path) -> Option<CommitIdentity> {
    if let Some(identity) = store.extension_commit_identity(path) {
        return Some(identity);
    }
    let output = gitcomet_core::process::git_command()
        .arg("-C")
        .arg(path)
        .args(["var", "GIT_AUTHOR_IDENT"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let (name_email, _) = text.rsplit_once('>')?;
    let (name, email) = name_email.rsplit_once('<')?;
    let identity = CommitIdentity {
        name: name.trim().to_owned(),
        email: email.to_owned(),
    };
    identity.validate().ok()?;
    Some(identity)
}

impl GitCometView {
    pub(super) fn commit_profiles(&self, cx: &App) -> Arc<CommitProfiles> {
        snapshot(cx)
    }

    pub(super) fn commit_profile_path(&self) -> Option<PathBuf> {
        self.active_repo().map(|repo| repo.spec.workdir.clone())
    }

    pub(super) fn apply_commit_profile_edit(
        &mut self,
        path: &Path,
        edit: CommitProfileEdit,
        cx: &mut gpui::Context<Self>,
    ) -> Result<(), String> {
        if self.commit_profile_path().as_deref() != Some(path) {
            return Err(crate::localization::Language::current(cx)
                .text(
                    "The active repository changed. Open the commit profile menu again.",
                    "目前的儲存庫已變更，請重新開啟提交身分選單。",
                )
                .to_owned());
        }
        let change = match edit {
            CommitProfileEdit::Select(id) => CommitProfileChange::Select {
                workdir: path.to_owned(),
                id,
            },
            CommitProfileEdit::Save {
                id,
                label,
                name,
                email,
            } => CommitProfileChange::Save {
                activate_for: id.is_none().then(|| path.to_owned()),
                id,
                label,
                name,
                email,
            },
            CommitProfileEdit::Remove(id) => CommitProfileChange::Remove { id },
        };
        let next = if session::commit_profiles_persistence_enabled() {
            session::update_commit_profiles(change).map_err(|err| err.to_string())?
        } else {
            let mut local = self.commit_profiles(cx);
            Arc::make_mut(&mut local)
                .apply(change)
                .map_err(|err| err.to_string())?;
            Arc::unwrap_or_clone(local)
        };
        *cx.global_mut::<SharedCommitProfiles>()
            .0
            .write()
            .unwrap_or_else(|err| err.into_inner()) = Arc::new(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::test_support::TestBackend;
    use gitcomet_core::domain::RepoSpec;

    #[test]
    fn commit_profile_default_signature_reads_the_worktree_git_identity() {
        let repo = tempfile::tempdir().unwrap();
        let init = gitcomet_core::test_support::git_fixture::git_command()
            .arg("-C")
            .arg(repo.path())
            .args(["init", "-q"])
            .output()
            .unwrap();
        assert!(init.status.success());
        gitcomet_core::test_support::git_fixture::append_config(
            repo.path(),
            &[
                ("user.name", "Lin 王"),
                ("user.email", "lin@profile.invalid"),
            ],
        );
        let git = |args: &[&str]| {
            let result = gitcomet_core::test_support::git_fixture::git_command()
                .arg("-C")
                .arg(repo.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            String::from_utf8(result.stdout).unwrap()
        };
        git(&[
            "-c",
            "core.hooksPath=no-hooks",
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "default identity",
        ]);
        let author = git(&["log", "-1", "--format=%an%n%ae"]);
        let (name, email) = author.trim_end().split_once('\n').unwrap();
        let (store, _events) = AppStore::new_test(Arc::new(TestBackend));
        assert_eq!(
            default_signature(&store, repo.path()),
            Some(CommitIdentity {
                name: name.to_owned(),
                email: email.to_owned(),
            })
        );
    }

    #[gpui::test]
    fn commit_profile_windows_share_the_library_but_select_per_checkout(
        cx: &mut gpui::TestAppContext,
    ) {
        let open = |path: &str, cx: &mut gpui::TestAppContext| {
            let (store, events) = AppStore::new_test(Arc::new(TestBackend));
            let id = RepoId(1);
            let mut repo = RepoState::new_opening(
                id,
                RepoSpec {
                    workdir: path.into(),
                },
            );
            repo.open = Loadable::Ready(());
            repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
            store.replace_snapshot_for_test(Arc::new(AppState {
                active_repo: Some(id),
                repos: vec![repo],
                ..AppState::test_default()
            }));
            cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx))
                .0
        };
        let work = Path::new("/tmp/profiles-work");
        let home = Path::new("/tmp/profiles-home");
        let first = open(work.to_str().unwrap(), cx);
        let second = open(home.to_str().unwrap(), cx);
        cx.update(|cx| {
            first.update(cx, |view, cx| {
                view.apply_commit_profile_edit(
                    work,
                    CommitProfileEdit::Save {
                        id: None,
                        label: "Work".into(),
                        name: "Writer".into(),
                        email: "writer@profile.invalid".into(),
                    },
                    cx,
                )
                .unwrap();
            });
            let profiles = second.read(cx).commit_profiles(cx);
            assert!(profiles.active_for(home).is_none());
            let saved = profiles.active_for(work).unwrap();
            second.update(cx, |view, cx| {
                assert!(
                    view.apply_commit_profile_edit(work, CommitProfileEdit::Select(None), cx)
                        .is_err()
                );
                view.apply_commit_profile_edit(
                    home,
                    CommitProfileEdit::Select(Some(saved.id.clone())),
                    cx,
                )
                .unwrap();
            });
            assert_eq!(
                active_signature(home, cx).as_deref(),
                Some("Writer <writer@profile.invalid>")
            );
            first.update(cx, |view, cx| {
                view.apply_commit_profile_edit(work, CommitProfileEdit::Select(None), cx)
                    .unwrap();
            });
            let profiles = second.read(cx).commit_profiles(cx);
            assert_eq!(profiles.active_for(home), Some(saved));
            assert!(profiles.active_for(work).is_none());
        });
    }
}
