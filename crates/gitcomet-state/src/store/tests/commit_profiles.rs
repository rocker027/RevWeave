use super::*;
use crate::model::CommitRequest;
use gitcomet_core::commit_identity::{CommitIdentity, CommitIdentityResolver};
use gitcomet_core::services::GitHooks;
use gitcomet_core::test_support::git_fixture::{append_config, git_command};

fn identity(name: &str) -> CommitIdentity {
    CommitIdentity {
        name: name.to_string(),
        email: format!("{name}@example.invalid"),
    }
}

fn wait_for<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for commit fixture"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn open(store: &AppStore, path: &Path) -> RepoId {
    store.dispatch(Msg::OpenRepo(path.into()));
    let path = path.canonicalize().unwrap();
    wait_for(|| {
        store
            .snapshot()
            .repos
            .iter()
            .find(|r| r.spec.workdir == path && r.open.ready().is_some())
            .map(|r| r.id)
    })
}

fn request(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.to_string(),
        amend: false,
        hooks: GitHooks::Run,
        push_after_commit: false,
        stage_paths: vec!["file".into()],
        fixup_target: None,
        identity: None,
    }
}

fn request_commit(store: &AppStore, repo_id: RepoId, path: &Path, message: &str) {
    std::fs::write(path.join("file"), message).unwrap();
    store.dispatch(Msg::Commit {
        repo_id,
        request: request(message),
    });
}

fn init(path: &Path) {
    run_git(path, &["init", "-qb", "main"]);
    append_config(
        path,
        &[
            ("user.name", "Configured"),
            ("user.email", "Configured@example.invalid"),
            ("commit.gpgsign", "false"),
        ],
    );
}

fn assert_commit(path: &Path, message: &str, author: &str) {
    let line = wait_for(|| {
        let result = git_command()
            .arg("-C")
            .arg(path)
            .args(["log", "-1", "--format=%s|%an <%ae>|%cn <%ce>"])
            .output()
            .unwrap();
        let log = String::from_utf8(result.stdout).unwrap();
        (result.status.success() && log.starts_with(&format!("{message}|")))
            .then(|| log.trim().to_string())
    });
    let signature = format!("{author} <{author}@example.invalid>");
    assert_eq!(line, format!("{message}|{signature}|{signature}"));
}

#[test]
fn commit_profile_is_captured_at_dispatch_and_scoped_to_the_workdir_and_store() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    for path in [&first, &second] {
        fs::create_dir(path).unwrap();
        init(path);
    }

    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let first_id = open(&store, &first);
    let second_id = open(&store, &second);
    let first_config = fs::read(first.join(".git/config")).unwrap();
    let chosen_path = first.canonicalize().unwrap();
    let profile: CommitIdentityResolver =
        Arc::new(move |path| (path == chosen_path).then(|| identity("Work")));
    store.set_commit_profile_resolver(Some(profile));
    store.set_commit_identity_resolver(Some(Arc::new(|_| {
        assert_eq!(std::thread::current().name(), Some("gitcomet-store"));
        Some(identity("Extension"))
    })));

    request_commit(&store, first_id, &first, "one");
    store.set_commit_profile_resolver(None);
    assert_commit(&first, "one", "Work");

    let chosen_path = first.canonicalize().unwrap();
    store.set_commit_profile_resolver(Some(Arc::new(move |path| {
        (path == chosen_path).then(|| identity("Personal"))
    })));
    request_commit(&store, second_id, &second, "two");
    assert_commit(&second, "two", "Extension");
    request_commit(&store, first_id, &first, "three");
    assert_commit(&first, "three", "Personal");

    let (other, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let other_id = open(&other, &first);
    request_commit(&other, other_id, &first, "four");
    assert_commit(&first, "four", "Configured");
    assert_eq!(fs::read(first.join(".git/config")).unwrap(), first_config);
}

#[test]
fn commit_profile_auth_retry_preserves_both_profile_and_git_default() {
    let _auth_lock = super::staged_auth_test_lock();
    let root = tempfile::tempdir().unwrap();
    init(root.path());
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let repo_id = open(&store, root.path());
    for (message, original) in [("retry default", None), ("retry profile", Some("Original"))] {
        std::fs::write(root.path().join("file"), message).unwrap();
        run_git(root.path(), &["add", "file"]);
        // Git finished staging before asking for credentials. Switch while
        // the prompt is open, then let the ordinary retry execute on real Git.
        let mut failed = request(message);
        failed.identity = original.map(identity);
        store.dispatch(Msg::Internal(crate::msg::InternalMsg::CommitFinished {
            repo_id,
            request: failed,
            result: Err(Error::new(ErrorKind::Backend("git commit failed: fatal: could not read Password for 'https://example.com': terminal prompts disabled".into()))),
        }));
        let generation = wait_for(|| store.snapshot().auth_prompt.as_ref().map(|p| p.generation));
        store.set_commit_profile_resolver(Some(Arc::new(|_| Some(identity("New")))));
        store.dispatch(Msg::SubmitAuthPrompt {
            generation,
            username: Some("fixture".into()),
            secret: "fixture".into(),
        });
        assert_commit(root.path(), message, original.unwrap_or("Configured"));
    }
}
