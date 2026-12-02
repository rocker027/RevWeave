//! End-to-end: a branch held by another worktree is opened there instead of
//! failing here, through the real gix backend and a real linked worktree.
use super::*;

fn git_output(repo: &Path, args: &[&str]) -> String {
    let output = gitcomet_core::test_support::git_fixture::git_command()
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Main worktree on `main` (two commits), linked worktree on `feature` (first commit).
pub(in crate::store) fn repo_with_linked_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).expect("repo dir");
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(&repo, &["config", "commit.gpgsign", "false"]);
    run_git(&repo, &["config", "user.name", "Test User"]);
    run_git(&repo, &["config", "user.email", "test@example.com"]);
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    run_git(&repo, &["add", "a.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "init"]);
    run_git(&repo, &["branch", "feature"]);
    fs::write(repo.join("b.txt"), "two\n").expect("write b.txt");
    run_git(&repo, &["add", "b.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "second"]);
    let worktree = dir.path().join("feature-worktree");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            worktree.to_str().expect("utf-8 path"),
            "feature",
        ],
    );
    (
        dir,
        canonicalize_or_original(repo),
        canonicalize_or_original(worktree),
    )
}

pub(super) fn wait_until(description: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn open_repo_and_wait(store: &AppStore, path: &Path) -> RepoId {
    let expected = canonicalize_or_original(path.to_path_buf());
    store.dispatch(Msg::OpenRepo(path.to_path_buf()));
    wait_until("repository to open", || {
        let snapshot = store.snapshot();
        snapshot
            .active_repo
            .and_then(|id| snapshot.repos.iter().find(|repo| repo.id == id))
            .is_some_and(|repo| {
                repo.spec.workdir == expected && matches!(repo.open, Loadable::Ready(()))
            })
    });
    store.snapshot().active_repo.expect("active repo")
}

fn wait_for_active_tab(store: &AppStore, workdir: &Path) {
    wait_until("worktree tab to open and activate", || {
        let snapshot = store.snapshot();
        snapshot
            .active_repo
            .and_then(|id| snapshot.repos.iter().find(|repo| repo.id == id))
            .is_some_and(|repo| repo.spec.workdir == workdir)
    });
}

fn assert_no_error_diagnostics(store: &AppStore, repo_id: RepoId) {
    let snapshot = store.snapshot();
    let repo = snapshot
        .repos
        .iter()
        .find(|repo| repo.id == repo_id)
        .expect("origin repo state");
    let errors: Vec<_> = repo
        .feedback
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
        .collect();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

fn seed_undo_and_redo(
    store: &AppStore,
    repo_id: RepoId,
    target: String,
) -> crate::model::GitUndoJournal {
    use crate::model::GitUndoDirection;
    // Action completion cancels outstanding loads. Request the worktree list
    // that the mounted sidebar would keep available for Undo.
    store.dispatch(Msg::EnsureSidebarData {
        repo_id,
        request: crate::model::SidebarDataRequest {
            worktrees: true,
            ..Default::default()
        },
    });
    wait_until("HEAD and worktree list ready for Undo", || {
        let snapshot = store.snapshot();
        let repo = &snapshot.repos[0];
        repo.head_branch.ready().is_some() && repo.worktrees.ready().is_some()
    });
    for name in ["kept", "undone"] {
        store.dispatch(Msg::CreateBranch {
            repo_id,
            name: name.into(),
            target: target.clone(),
        });
        let label = format!("Create branch {name}");
        wait_until(&label, || {
            let state = store.snapshot();
            let repo = &state.repos[0];
            repo.git_undo
                .next_undo()
                .is_some_and(|entry| entry.label == label)
                && repo.local_actions_in_flight == 0
        });
    }
    wait_until("recorded branch creation can be undone", || {
        store.snapshot().repos[0]
            .git_undo_block(GitUndoDirection::Undo)
            .is_none()
    });
    store.dispatch(Msg::UndoGitOperation { repo_id });
    wait_until("undo and redo both available", || {
        let state = store.snapshot();
        let journal = &state.repos[0].git_undo;
        journal.next_undo().is_some() && journal.next_redo().is_some()
    });
    store.snapshot().repos[0].git_undo.clone()
}

#[test]
fn graph_remote_already_checked_out_preserves_undo_and_redo() {
    let (_dir, origin, linked) = repo_with_linked_worktree();
    run_git(&origin, &["remote", "add", "origin", "."]);
    for name in ["main", "feature", "other"] {
        let tip = if name == "feature" { "feature" } else { "main" };
        run_git(
            &origin,
            &["update-ref", &format!("refs/remotes/origin/{name}"), tip],
        );
    }
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &origin);
    let journal = seed_undo_and_redo(&store, repo_id, git_output(&origin, &["rev-parse", "main"]));
    for (branch, workdir) in [("main", &origin), ("feature", &linked)] {
        let epoch = store.snapshot().repos[0].load_epoch;
        store.dispatch(Msg::activate_graph_remote_branch(
            repo_id,
            "origin".into(),
            branch.into(),
            workdir.clone(),
        ));
        wait_until("graph activation finished", || {
            let state = store.snapshot();
            let repo = &state.repos[0];
            repo.load_epoch != epoch && repo.local_actions_in_flight == 0
        });
        wait_for_active_tab(&store, workdir);
        assert_eq!(store.snapshot().repos[0].git_undo, journal);
    }

    store.dispatch(Msg::activate_graph_remote_branch(
        repo_id,
        "origin".into(),
        "other".into(),
        origin.clone(),
    ));
    wait_until("real checkout clears both histories", || {
        let state = store.snapshot();
        let repo = &state.repos[0];
        repo.git_undo.next_undo().is_none()
            && repo.git_undo.next_redo().is_none()
            && repo.local_actions_in_flight == 0
    });
    assert_eq!(git_output(&origin, &["branch", "--show-current"]), "other");
    assert_no_error_diagnostics(&store, repo_id);
}

#[test]
fn graph_remote_rejects_a_worktree_that_changed_after_entry_approval() {
    let (_dir, origin, linked) = repo_with_linked_worktree();
    run_git(&origin, &["remote", "add", "origin", "."]);
    run_git(
        &origin,
        &["update-ref", "refs/remotes/origin/feature", "main"],
    );
    let before = git_output(&linked, &["rev-parse", "HEAD"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &origin);
    let journal = seed_undo_and_redo(&store, repo_id, git_output(&origin, &["rev-parse", "main"]));
    store.dispatch(Msg::activate_graph_remote_branch(
        repo_id,
        "origin".into(),
        "feature".into(),
        origin.clone(),
    ));
    wait_until("stale entry approval rejected", || {
        store.snapshot().repos[0]
            .feedback
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("worktree changed"))
    });
    assert_eq!(git_output(&linked, &["rev-parse", "HEAD"]), before);
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(store.snapshot().repos[0].git_undo, journal);
    assert_eq!(store.snapshot().repos[0].local_actions_in_flight, 0);
}

/// `feature` in the linked worktree is one commit ahead of the selected remote.
fn graph_remote_prompt(
    origin: &Path,
    linked: &Path,
    store: &AppStore,
) -> crate::model::BranchExistsPromptState {
    run_git(origin, &["remote", "add", "origin", "."]);
    run_git(
        origin,
        &["update-ref", "refs/remotes/origin/feature", "feature"],
    );
    run_git(linked, &["commit", "--allow-empty", "-qm", "linked-only"]);
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(store, origin);
    store.dispatch(Msg::activate_graph_remote_branch(
        repo_id,
        "origin".into(),
        "feature".into(),
        linked.to_path_buf(),
    ));
    wait_until("graph remote choice", || {
        store.snapshot().branch_exists_prompt.is_some()
    });
    let snapshot = store.snapshot();
    let prompt = snapshot.branch_exists_prompt.clone().unwrap();
    assert_eq!(snapshot.active_repo, Some(repo_id));
    assert_eq!(snapshot.repos[0].local_actions_in_flight, 0);
    assert!(
        matches!(&prompt.operation, crate::model::BranchExistsPromptOperation::GraphRemoteBranch(context)
        if context.workdir == linked && context.local_tip.as_ref() == git_output(linked, &["rev-parse", "feature"])
            && context.remote_tip.as_ref() == git_output(origin, &["rev-parse", "refs/remotes/origin/feature"]))
    );
    prompt
}

#[test]
fn graph_remote_prefix_conflict_only_creates_an_alternate_from_the_reviewed_tip() {
    use crate::model::BranchExistsPromptOperation;
    use crate::msg::BranchExistsChoice;

    let (_dir, origin, _linked) = repo_with_linked_worktree();
    run_git(&origin, &["remote", "add", "origin", "."]);
    let reviewed = git_output(&origin, &["rev-parse", "main^"]);
    run_git(
        &origin,
        &["update-ref", "refs/remotes/origin/topic", &reviewed],
    );
    run_git(&origin, &["branch", "topic/child", "main"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &origin);
    store.dispatch(Msg::activate_graph_remote_branch(
        repo_id,
        "origin".into(),
        "topic".into(),
        origin.clone(),
    ));
    wait_until("choose an alternate local name", || {
        store.snapshot().branch_exists_prompt.is_some()
    });
    let prompt = store.snapshot().branch_exists_prompt.clone().unwrap();
    assert!(
        matches!(&prompt.operation, BranchExistsPromptOperation::GraphRemoteNameConflict { remote_tip, .. } if remote_tip.as_ref() == reviewed)
    );
    assert_eq!(git_output(&origin, &["branch", "--show-current"]), "main");
    run_git(
        &origin,
        &["update-ref", "refs/remotes/origin/topic", "main"],
    );
    store.dispatch(Msg::ResolveBranchExistsPrompt {
        prompt,
        choice: BranchExistsChoice::CreateTracking("inspect".into()),
    });
    wait_until("checkout alternate", || {
        git_output(&origin, &["branch", "--show-current"]) == "inspect"
            && store.snapshot().repos[0].local_actions_in_flight == 0
    });
    assert_eq!(git_output(&origin, &["rev-parse", "HEAD"]), reviewed);
    assert_eq!(
        git_output(&origin, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/topic"
    );
    assert_eq!(
        git_output(&origin, &["rev-parse", "topic/child"]),
        git_output(&origin, &["rev-parse", "main"])
    );
}

#[test]
fn graph_remote_create_alternate_keeps_reviewed_commit_after_fetch_in_linked_worktree() {
    let (_dir, origin, linked) = repo_with_linked_worktree();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let prompt = graph_remote_prompt(&origin, &linked, &store);
    let old = git_output(&linked, &["rev-parse", "feature"]);
    let reviewed = git_output(&origin, &["rev-parse", "origin/feature"]);
    run_git(
        &origin,
        &["update-ref", "refs/remotes/origin/feature", "main"],
    );
    assert_ne!(
        reviewed,
        git_output(&origin, &["rev-parse", "origin/feature"])
    );
    store.dispatch(Msg::ResolveBranchExistsPrompt {
        prompt,
        choice: crate::msg::BranchExistsChoice::CreateTracking("inspect".into()),
    });
    wait_for_active_tab(&store, &linked);
    assert_eq!(
        git_output(&linked, &["branch", "--show-current"]),
        "inspect"
    );
    assert_eq!(git_output(&linked, &["rev-parse", "HEAD"]), reviewed);
    assert_eq!(
        git_output(&linked, &["rev-parse", "--symbolic-full-name", "@{u}"]),
        "refs/remotes/origin/feature"
    );
    assert_eq!(git_output(&linked, &["rev-parse", "feature"]), old);
    assert_eq!(git_output(&origin, &["branch", "--show-current"]), "main");
}

fn open_detached_all_branches(store: &AppStore, origin: &Path) -> (RepoId, String) {
    run_git(origin, &["switch", "--detach", "main"]);
    let main = git_output(origin, &["rev-parse", "HEAD"]);
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(store, origin);
    store.dispatch(Msg::SetHistoryScope {
        repo_id,
        scope: gitcomet_core::domain::LogScope::FullReachable,
    });
    wait_until("origin detached tip loaded", || {
        store.snapshot().repos[0]
            .head_commit_id()
            .as_ref()
            .is_some_and(|id| id.as_ref() == main)
    });
    store.dispatch(Msg::SetHistoryScope {
        repo_id,
        scope: gitcomet_core::domain::LogScope::AllBranches,
    });
    (repo_id, main)
}

#[test]
fn graph_remote_reviewed_checkout_keeps_detached_tip_when_admission_fails() {
    use crate::model::BranchExistsPromptOperation;
    use gitcomet_core::services::CheckoutRemoteBranchMode;

    let (_dir, origin, _linked) = repo_with_linked_worktree();
    run_git(&origin, &["remote", "add", "origin", "."]);
    run_git(&origin, &["branch", "topic", "main"]);
    run_git(
        &origin,
        &["update-ref", "refs/remotes/origin/topic", "feature"],
    );
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let (repo_id, detached) = open_detached_all_branches(&store, &origin);
    store.dispatch(Msg::activate_graph_remote_branch(
        repo_id,
        "origin".into(),
        "topic".into(),
        origin.clone(),
    ));
    wait_until("same-worktree graph collision", || {
        store.snapshot().branch_exists_prompt.is_some()
    });
    let prompt = store.snapshot().branch_exists_prompt.clone().unwrap();
    let BranchExistsPromptOperation::GraphRemoteBranch(context) = prompt.operation.clone() else {
        panic!("expected a reviewed branch reset");
    };
    let checkout = |name: &str, mode| Msg::CheckoutRemoteBranch {
        repo_id,
        remote: "origin".into(),
        branch: "topic".into(),
        local_branch: name.into(),
        mode,
    };
    let overwrite = || {
        checkout(
            "topic",
            CheckoutRemoteBranchMode::OverwriteIfUnchanged(context.clone()),
        )
    };
    let repair = crate::store::repair_gate::repair(&origin, &origin).unwrap();
    for message in [
        Msg::ResolveBranchExistsPrompt {
            prompt,
            choice: crate::msg::BranchExistsChoice::OverwriteAndCheckout,
        },
        overwrite(),
        checkout(
            "inspect",
            CheckoutRemoteBranchMode::CreateInWorktree {
                workdir: origin.clone(),
                remote_tip: context.remote_tip.clone(),
            },
        ),
    ] {
        let epoch = store.snapshot().repos[0].load_epoch;
        store.dispatch(message);
        wait_until("checkout refused and origin refreshed", || {
            let snapshot = store.snapshot();
            let repo = &snapshot.repos[0];
            repo.load_epoch != epoch
                && repo.local_actions_in_flight == 0
                && repo
                    .feedback
                    .last_error
                    .as_deref()
                    .is_some_and(|error| error.contains("AI 修復"))
        });
        assert_eq!(
            store.snapshot().repos[0].head_commit_id().unwrap().as_ref(),
            detached
        );
    }
    assert_eq!(git_output(&origin, &["rev-parse", "HEAD"]), detached);
    drop(repair);
    store.dispatch(overwrite());
    wait_until("successful reviewed checkout reloads attached HEAD", || {
        let snapshot = store.snapshot();
        let repo = &snapshot.repos[0];
        repo.head_branch.ready().is_some_and(|name| name == "topic")
            && repo.detached_head_commit.is_none()
    });
    assert_eq!(
        git_output(&origin, &["rev-parse", "HEAD"]),
        context.remote_tip.as_ref()
    );
}

#[test]
fn graph_remote_reset_moves_only_the_reviewed_worktree_branch() {
    let (_dir, origin, linked) = repo_with_linked_worktree();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let (_, main) = open_detached_all_branches(&store, &origin);
    let prompt = graph_remote_prompt(&origin, &linked, &store);
    store.dispatch(Msg::ResolveBranchExistsPrompt {
        prompt,
        choice: crate::msg::BranchExistsChoice::OverwriteAndCheckout,
    });
    wait_for_active_tab(&store, &linked);
    assert_eq!(
        git_output(&linked, &["branch", "--show-current"]),
        "feature"
    );
    assert_eq!(
        git_output(&linked, &["rev-parse", "HEAD"]),
        git_output(&origin, &["rev-parse", "origin/feature"])
    );
    assert_eq!(git_output(&origin, &["rev-parse", "HEAD"]), main);
    assert_eq!(
        store.snapshot().repos[0].head_commit_id().unwrap().as_ref(),
        main,
        "a reset in the linked worktree must retain the detached tip in the origin's all-branches graph"
    );
}

#[test]
fn graph_remote_retry_checkout_existing_rejects_a_different_worktree() {
    use crate::model::{BranchExistsPromptOperation, BranchExistsPromptState};
    let (dir, origin, linked) = repo_with_linked_worktree();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let prompt = graph_remote_prompt(&origin, &linked, &store);
    let BranchExistsPromptOperation::GraphRemoteBranch(context) = prompt.operation else {
        panic!("expected a remote collision");
    };
    let retry = BranchExistsPromptState::for_remote_overwrite(prompt.repo_id, context);
    store.dispatch(Msg::ShowBranchExistsPrompt {
        prompt: retry.clone(),
    });
    wait_until("retry shown", || {
        store.snapshot().branch_exists_prompt.as_ref() == Some(&retry)
    });
    let journal = seed_undo_and_redo(
        &store,
        retry.repo_id,
        git_output(&origin, &["rev-parse", "main"]),
    );
    run_git(&linked, &["switch", "-q", "-c", "elsewhere"]);
    let other = dir.path().join("other");
    run_git(
        &origin,
        &["worktree", "add", "-q", other.to_str().unwrap(), "feature"],
    );
    store.dispatch(Msg::ResolveBranchExistsPrompt {
        prompt: retry,
        choice: crate::msg::BranchExistsChoice::CheckoutExisting,
    });
    wait_until("retry refuses the unapproved worktree", || {
        store.snapshot().repos[0]
            .feedback
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("worktree changed"))
    });
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(store.snapshot().repos[0].git_undo, journal);
    assert_eq!(git_output(&origin, &["branch", "--show-current"]), "main");
}

#[test]
fn graph_remote_does_not_create_in_a_different_worktree_after_the_prompt() {
    let (_dir, origin, linked) = repo_with_linked_worktree();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let prompt = graph_remote_prompt(&origin, &linked, &store);
    run_git(&linked, &["switch", "-q", "-c", "elsewhere"]);
    store.dispatch(Msg::ResolveBranchExistsPrompt {
        prompt,
        choice: crate::msg::BranchExistsChoice::CreateTracking("inspect".into()),
    });
    wait_until("reject moved worktree", || {
        store.snapshot().repos[0]
            .feedback
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("worktree changed"))
    });
    assert!(git_output(&origin, &["branch", "--list", "inspect"]).is_empty());
    assert_eq!(
        git_output(&linked, &["branch", "--show-current"]),
        "elsewhere"
    );
    assert_eq!(git_output(&origin, &["branch", "--show-current"]), "main");
}

#[cfg(unix)]
fn install_overwrite_validator(repo: &Path, script: &str) {
    let hooks = repo.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    run_git(repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    gitcomet_core::test_support::script::install_hook(repo, "reference-transaction", script);
    run_git(repo, &["remote", "add", "origin", "."]);
    run_git(
        repo,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/custom/*",
        ],
    );
}

#[cfg(unix)]
#[test]
fn remote_overwrite_hook_repair_keeps_linked_worktree_and_requires_new_confirmation() {
    use crate::model::{BranchExistsPromptState, CommandLogKind};
    use crate::msg::BranchExistsChoice;
    use gitcomet_core::services::CheckoutRemoteBranchMode;

    let (_dir, origin, linked) = repo_with_linked_worktree();
    let tracking_ref = "refs/remotes/custom/incoming";
    run_git(&origin, &["update-ref", tracking_ref, "main"]);
    let old = git_output(&linked, &["rev-parse", "HEAD"]);
    let target = git_output(&origin, &["rev-parse", "HEAD"]);
    let validator = origin.join(".git/validator-result");
    fs::write(&validator, "invalid\n").unwrap();
    install_overwrite_validator(
        &origin,
        r#"#!/bin/sh
[ "$1" = prepared ] || exit 0
if ! grep -qx valid "$(git rev-parse --git-common-dir)/validator-result"; then
    echo 'validator refused operation' >&2
    exit 1
fi
"#,
    );
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &origin);
    let checkout = |local: &str, mode| Msg::CheckoutRemoteBranch {
        repo_id,
        remote: "origin".into(),
        branch: "incoming".into(),
        local_branch: local.into(),
        mode,
    };
    // The same hook and diagnostic during an ordinary tracking checkout have no overwrite intent.
    store.dispatch(checkout("new-local", CheckoutRemoteBranchMode::Create));
    wait_until("ordinary checkout refusal", || {
        store.snapshot().repos[0]
            .feedback
            .hook_activity
            .iter()
            .any(|op| {
                !op.status.is_active()
                    && op.combined_output().contains("validator refused operation")
            })
    });
    assert!(
        store.snapshot().repos[0]
            .feedback
            .command_log
            .iter()
            .all(|entry| !matches!(entry.kind, CommandLogKind::RemoteOverwrite(_)))
    );

    store.dispatch(checkout("feature", CheckoutRemoteBranchMode::Overwrite));
    let receipt = || {
        store.snapshot().repos[0]
            .feedback
            .command_log
            .iter()
            .find_map(|entry| match &entry.kind {
                CommandLogKind::RemoteOverwrite(context) => {
                    assert!(entry.stderr.contains("validator refused operation"));
                    assert!(entry.hook_operation_id.is_some());
                    Some(Arc::clone(context))
                }
                _ => None,
            })
    };
    wait_until("redirected overwrite refusal", || receipt().is_some());
    let context = receipt().unwrap();
    assert_eq!(context.workdir, linked);
    assert_eq!(context.tracking_ref, tracking_ref);
    assert_eq!(context.head_branch, "feature");
    assert_eq!(context.local_tip.as_ref(), old);
    assert_eq!(context.head.as_ref().map(AsRef::as_ref), Some(old.as_str()));
    assert_eq!(context.remote_tip.as_ref(), target);
    fs::write(&validator, "valid\n").unwrap();
    fs::write(linked.join("a.txt"), "keep my staged change\n").unwrap();
    run_git(&linked, &["add", "a.txt"]);
    let prompt = BranchExistsPromptState::for_remote_overwrite(repo_id, context);
    let review = || {
        store.dispatch(Msg::ShowBranchExistsPrompt {
            prompt: prompt.clone(),
        });
        wait_until("overwrite confirmation", || {
            store.snapshot().branch_exists_prompt.as_ref() == Some(&prompt)
        });
    };
    review();
    assert_eq!(git_output(&linked, &["rev-parse", "HEAD"]), old);
    run_git(&origin, &["update-ref", tracking_ref, &old]);
    let confirm = || {
        store.dispatch(Msg::ResolveBranchExistsPrompt {
            prompt: prompt.clone(),
            choice: BranchExistsChoice::OverwriteAndCheckout,
        })
    };
    confirm();
    wait_until("stale overwrite receipt to be refused", || {
        store.snapshot().repos[0]
            .feedback
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("branch tips changed"))
    });
    assert_eq!(git_output(&linked, &["rev-parse", "HEAD"]), old);
    run_git(&origin, &["update-ref", tracking_ref, &target]);
    review();
    confirm();
    wait_for_active_tab(&store, &linked);
    assert_eq!(git_output(&linked, &["rev-parse", "HEAD"]), target);
    assert_eq!(
        git_output(
            &linked,
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        tracking_ref
    );
    assert_eq!(fs::read_to_string(linked.join("b.txt")).unwrap(), "two\n");
    assert_eq!(
        git_output(&linked, &["show", ":a.txt"]),
        "keep my staged change"
    );
    assert_eq!(
        git_output(&origin, &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
}

#[cfg(unix)]
#[test]
fn remote_overwrite_hook_repair_pins_partial_checkout_after_only_head_switch_was_refused() {
    check_partial_checkout_repair(false);
}

#[cfg(unix)]
#[test]
fn remote_overwrite_hook_repair_from_an_unborn_head() {
    check_partial_checkout_repair(true);
}

#[cfg(unix)]
fn check_partial_checkout_repair(unborn: bool) {
    use crate::model::CommandLogKind;
    use gitcomet_core::services::CheckoutRemoteBranchMode;

    let (_dir, origin, _) = repo_with_linked_worktree();
    run_git(&origin, &["branch", "destination", "feature"]);
    let tracking_ref = "refs/remotes/custom/incoming";
    run_git(&origin, &["update-ref", tracking_ref, "main"]);
    if unborn {
        run_git(&origin, &["switch", "--orphan", "unborn"]);
    }
    install_overwrite_validator(
        &origin,
        r#"#!/bin/sh
[ "$1" = prepared ] || exit 0
while read -r old new ref; do
    if [ "$ref" = HEAD ]; then
        echo 'validator refused HEAD' >&2
        exit 1
    fi
done
"#,
    );
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &origin);
    if !unborn {
        seed_undo_and_redo(&store, repo_id, git_output(&origin, &["rev-parse", "main"]));
    }
    store.dispatch(Msg::CheckoutRemoteBranch {
        repo_id,
        remote: "origin".into(),
        branch: "incoming".into(),
        local_branch: "destination".into(),
        mode: CheckoutRemoteBranchMode::Overwrite,
    });
    wait_until("hook refusal after moving destination branch", || {
        store.snapshot().repos[0]
            .feedback
            .command_log
            .iter()
            .any(|entry| matches!(entry.kind, CommandLogKind::RemoteOverwrite(_)))
    });
    let snapshot = store.snapshot();
    assert!(snapshot.repos[0].git_undo.next_undo().is_none());
    assert!(snapshot.repos[0].git_undo.next_redo().is_none());
    let context = snapshot.repos[0]
        .feedback
        .command_log
        .iter()
        .find_map(|entry| match &entry.kind {
            CommandLogKind::RemoteOverwrite(context) => Some(context),
            _ => None,
        })
        .unwrap();
    assert_eq!(context.workdir, origin);
    let original_branch = if unborn { "unborn" } else { "main" };
    assert_eq!(context.head_branch, original_branch);
    assert_eq!(context.head.is_none(), unborn);
    assert_eq!(
        git_output(&origin, &["symbolic-ref", "--short", "HEAD"]),
        original_branch
    );
    assert_eq!(
        context.local_tip.as_ref(),
        git_output(&origin, &["rev-parse", "destination"])
    );
    assert_eq!(context.local_tip, context.remote_tip);
    let retry = || Msg::CheckoutRemoteBranch {
        repo_id,
        remote: "origin".into(),
        branch: "incoming".into(),
        local_branch: "destination".into(),
        mode: CheckoutRemoteBranchMode::OverwriteIfUnchanged(Arc::clone(context)),
    };
    gitcomet_core::test_support::script::install_hook(
        &origin,
        "reference-transaction",
        "#!/bin/sh\n[ \"$1\" = prepared ] || exit 0\necho 'validator still refuses' >&2\nexit 1\n",
    );
    store.dispatch(retry());
    wait_until(
        "another hook refusal to produce a new repair receipt",
        || {
            store.snapshot().repos[0]
                .feedback
                .command_log
                .iter()
                .any(|entry| {
                    matches!(entry.kind, CommandLogKind::RemoteOverwrite(_))
                        && entry.stderr.contains("validator still refuses")
                })
        },
    );
    assert_eq!(
        git_output(&origin, &["symbolic-ref", "--short", "HEAD"]),
        original_branch
    );
    gitcomet_core::test_support::script::install_hook(
        &origin,
        "reference-transaction",
        "#!/bin/sh\nexit 0\n",
    );
    gitcomet_core::test_support::script::install_hook(
        &origin,
        "post-checkout",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(git rev-parse --git-path checkout-args)\"\n",
    );
    store.dispatch(retry());
    wait_until(
        "reviewed checkout to attach HEAD and run post-checkout",
        || {
            fs::read_to_string(origin.join(".git/checkout-args"))
                .is_ok_and(|args| args.ends_with("1\n"))
        },
    );
    assert_eq!(
        git_output(&origin, &["symbolic-ref", "--short", "HEAD"]),
        "destination"
    );
    assert_eq!(
        git_output(
            &origin,
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        tracking_ref
    );
    let old = context
        .head
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "0".repeat(context.remote_tip.as_ref().len()));
    assert_eq!(
        fs::read_to_string(origin.join(".git/checkout-args")).unwrap(),
        format!("{old}\n{}\n1\n", context.remote_tip)
    );
}

#[test]
fn checkout_of_branch_held_by_linked_worktree_opens_that_worktree_tab() {
    let (_dir, repo, worktree) = repo_with_linked_worktree();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let repo_id = open_repo_and_wait(&store, &repo);

    store.dispatch(Msg::CheckoutBranch {
        repo_id,
        name: "feature".to_string(),
    });

    wait_for_active_tab(&store, &worktree);
    wait_until("origin action to finish", || {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .is_some_and(|repo| repo.local_actions_in_flight == 0)
    });
    assert_no_error_diagnostics(&store, repo_id);
    assert_eq!(
        git_output(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main",
        "nothing is checked out in the origin worktree"
    );
}

#[test]
fn overwrite_of_branch_held_by_linked_worktree_resets_it_there_and_opens_the_tab() {
    let (_dir, repo, worktree) = repo_with_linked_worktree();
    let main_commit = git_output(&repo, &["rev-parse", "main"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let repo_id = open_repo_and_wait(&store, &repo);

    store.dispatch(Msg::CreateBranchAndCheckout {
        repo_id,
        name: "feature".to_string(),
        target: "main".to_string(),
        force: true,
    });

    wait_for_active_tab(&store, &worktree);
    wait_until("origin action to finish", || {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .is_some_and(|repo| repo.local_actions_in_flight == 0)
    });
    assert_no_error_diagnostics(&store, repo_id);
    assert_eq!(
        git_output(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature"
    );
    assert_eq!(
        git_output(&worktree, &["rev-parse", "HEAD"]),
        main_commit,
        "the branch was reset inside the worktree that holds it"
    );
    assert_eq!(
        git_output(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
}

#[test]
fn rename_onto_branch_held_by_linked_worktree_overwrites_there_and_opens_the_tab() {
    let (_dir, repo, worktree) = repo_with_linked_worktree();
    run_git(&repo, &["branch", "renamed-source", "main"]);
    let main_commit = git_output(&repo, &["rev-parse", "main"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let repo_id = open_repo_and_wait(&store, &repo);

    store.dispatch(Msg::RenameBranch {
        repo_id,
        old_name: "renamed-source".to_string(),
        new_name: "feature".to_string(),
        force: true,
    });

    wait_for_active_tab(&store, &worktree);
    wait_until("origin action to finish", || {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .is_some_and(|repo| repo.local_actions_in_flight == 0)
    });
    assert_no_error_diagnostics(&store, repo_id);
    assert_eq!(git_output(&worktree, &["rev-parse", "HEAD"]), main_commit);
    assert_eq!(
        git_output(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature"
    );
    assert!(
        gitcomet_core::test_support::git_fixture::git_command()
            .args([
                "-C",
                repo.to_str().expect("utf-8"),
                "show-ref",
                "--verify",
                "--quiet",
                "refs/heads/renamed-source"
            ])
            .status()
            .expect("show-ref")
            .code()
            != Some(0),
        "the old name is gone"
    );
    assert_eq!(
        git_output(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main",
        "the origin worktree keeps its branch"
    );
}

fn git_config_is_unset(repo: &Path, key: &str) -> bool {
    !gitcomet_core::test_support::git_fixture::git_command()
        .arg("-C")
        .arg(repo)
        .args(["config", "--get", key])
        .status()
        .expect("git runs")
        .success()
}

#[test]
fn overwrite_from_remote_branch_held_by_linked_worktree_clears_its_upstream() {
    let (dir, repo, worktree) = repo_with_linked_worktree();
    let origin = dir.path().join("origin.git");
    fs::create_dir_all(&origin).expect("origin dir");
    run_git(&origin, &["init", "-q", "--bare"]);
    run_git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            origin.to_str().expect("utf-8 path"),
        ],
    );
    run_git(
        &repo,
        &["update-ref", "refs/remotes/origin/feature", "main"],
    );
    run_git(&repo, &["config", "branch.feature.remote", "origin"]);
    run_git(
        &repo,
        &["config", "branch.feature.merge", "refs/heads/feature"],
    );
    let main_commit = git_output(&repo, &["rev-parse", "main"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    let repo_id = open_repo_and_wait(&store, &repo);

    store.dispatch(Msg::CreateBranchAndCheckout {
        repo_id,
        name: "feature".to_string(),
        target: "origin/feature".to_string(),
        force: true,
    });

    wait_for_active_tab(&store, &worktree);
    wait_until("origin action to finish", || {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .is_some_and(|repo| repo.local_actions_in_flight == 0)
    });
    assert_no_error_diagnostics(&store, repo_id);
    assert_eq!(git_output(&worktree, &["rev-parse", "HEAD"]), main_commit);
    assert!(
        git_config_is_unset(&worktree, "branch.feature.remote")
            && git_config_is_unset(&worktree, "branch.feature.merge"),
        "an overwritten branch tracks nothing, even when reset in another worktree"
    );
}

/// A list and a session on a linked worktree read that checkout through the
/// real backend: its edit is listed and diffed while History stays as it was.
#[test]
fn a_linked_worktrees_changes_and_diff_load_from_its_own_checkout() {
    use crate::diff_session::{ChangeSource, DiffSessionMsg, DiffViewId};
    let (_dir, repo, worktree) = repo_with_linked_worktree();
    fs::write(worktree.join("a.txt"), "one\nlinked edit\n").expect("edit the worktree");
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    // This tests explicit linked-worktree loads, not filesystem notifications.
    // Watcher refreshes would race the history baseline and fixture teardown.
    store.disable_repo_monitors_for_test();
    let repo_id = open_repo_and_wait(&store, &repo);
    let state = |store: &AppStore| {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .cloned()
            .expect("repository")
    };
    // Open readiness precedes background metadata (including Git tool probes).
    // Let those finish before taking a stable history baseline.
    wait_until("initial repository loads", || {
        store
            .snapshot()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .is_some_and(|repo| !repo.loads_in_flight.any_in_flight())
    });
    let before = state(&store);
    let lifetime = before.lifetime();
    let history = (
        before.diff_state.diff_target_rev,
        before.navigation.main_history.entries.len(),
    );

    let (list, pane) = (DiffViewId::next(), DiffViewId::next());
    let source = ChangeSource::linked_worktree(
        worktree.clone(),
        gitcomet_core::domain::DiffArea::Unstaged,
        true,
    );
    store.dispatch(Msg::DiffSession(DiffSessionMsg::OpenChanges {
        repo_id,
        lifetime,
        view: list,
        source: source.clone(),
    }));
    wait_until("the linked worktree's changes", || {
        state(&store)
            .change_lists
            .get(&list)
            .is_some_and(|list| !list.is_loading() && !matches!(list.files, Loadable::NotLoaded))
    });
    let files = match &state(&store).change_lists[&list].files {
        Loadable::Ready(files) => files.as_ref().clone(),
        other => panic!("changes did not load: {other:?}"),
    };
    let paths: Vec<_> = files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        paths,
        vec![PathBuf::from("a.txt")],
        "the main checkout is clean"
    );

    store.dispatch(Msg::DiffSession(DiffSessionMsg::Open {
        repo_id,
        lifetime,
        view: pane,
        target: source.target_for(&files[0], None),
        request: None,
    }));
    wait_until("the linked file's diff", || {
        state(&store)
            .diff_sessions
            .get(&pane)
            .is_some_and(|session| !matches!(session.diff, Loadable::Loading | Loadable::NotLoaded))
    });
    let after = state(&store);
    let Loadable::Ready(diff) = &after.diff_sessions[&pane].diff else {
        panic!(
            "the diff did not load: {:?}",
            after.diff_sessions[&pane].diff
        );
    };
    assert!(
        diff.lines
            .iter()
            .any(|line| line.text.as_ref().contains("linked edit")),
        "the diff reads the linked checkout"
    );
    assert_eq!(after.diff_state.diff_target, None);
    assert_eq!(
        (
            after.diff_state.diff_target_rev,
            after.navigation.main_history.entries.len(),
        ),
        history
    );
}

#[test]
fn rapid_linked_worktree_switches_and_reopening_finish_with_the_correct_checkout() {
    let (_dir, main, linked) = repo_with_linked_worktree();
    fs::write(main.join("b.txt"), "main staged edit\n").unwrap();
    run_git(&main, &["add", "b.txt"]);
    fs::write(linked.join("a.txt"), "linked unstaged edit\n").unwrap();
    fs::write(linked.join("linked-only.txt"), "linked untracked\n").unwrap();
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    let main_id = open_repo_and_wait(&store, &main);
    let linked_id = open_repo_and_wait(&store, &linked);
    let settled = |id| {
        let snapshot = store.snapshot();
        snapshot.active_repo == Some(id)
            && snapshot
                .repos
                .iter()
                .find(|repo| repo.id == id)
                .is_some_and(|repo| {
                    !repo.loads_in_flight.any_foreground_in_flight()
                        && matches!(repo.status, Loadable::Ready(_))
                        && matches!(repo.head_branch, Loadable::Ready(_))
                })
    };
    wait_until("initial linked foreground loads", || settled(linked_id));
    for id in [main_id, linked_id, main_id, linked_id] {
        store.dispatch(Msg::SetActiveRepo { repo_id: id });
        wait_until("settled linked checkout switch", || settled(id));
        let snapshot = store.snapshot();
        let repo = snapshot.repos.iter().find(|repo| repo.id == id).unwrap();
        let status = repo.status.ready().unwrap();
        if id == main_id {
            assert_eq!(repo.head_branch.ready().unwrap(), "main");
            assert_eq!(status.staged.len(), 1);
            assert!(status.unstaged.is_empty());
        } else {
            assert_eq!(repo.head_branch.ready().unwrap(), "feature");
            assert!(status.staged.is_empty());
            assert_eq!(status.unstaged.len(), 2);
        }
    }
    for _ in 0..20 {
        store.dispatch(Msg::SetActiveRepo { repo_id: main_id });
        store.dispatch(Msg::SetActiveRepo { repo_id: linked_id });
    }
    store.dispatch(Msg::CloseRepo { repo_id: main_id });
    wait_until("old checkout to close", || {
        store.snapshot().repos.iter().all(|repo| repo.id != main_id)
    });
    let reopened = open_repo_and_wait(&store, &main);
    assert_ne!(reopened, main_id);
    wait_until("reopened foreground and background loads", || {
        settled(reopened)
            && store
                .snapshot()
                .repos
                .iter()
                .find(|repo| repo.id == reopened)
                .is_some_and(|repo| !repo.loads_in_flight.any_in_flight())
    });
    let snapshot = store.snapshot();
    assert!(snapshot.repos.iter().all(|repo| repo.id != main_id));
    let repo = snapshot
        .repos
        .iter()
        .find(|repo| repo.id == reopened)
        .unwrap();
    assert_eq!(repo.head_branch.ready().unwrap(), "main");
    assert_eq!(repo.status.ready().unwrap().staged.len(), 1);
    assert!(repo.status.ready().unwrap().unstaged.is_empty());
    assert!(
        repo.worktree_dirty
            .ready()
            .unwrap()
            .iter()
            .any(|summary| summary.path == linked && summary.modified == 1 && summary.added == 1)
    );
    assert_no_error_diagnostics(&store, reopened);
}
