use super::*;
use crate::model::{Loadable, RangeSelection};
use gitcomet_core::domain::{CommitFileChange, FileStatusKind, RepoSpec};
use std::sync::Arc;

fn comparison() -> RepoState {
    let mut repo = RepoState::new_opening(
        RepoId(41),
        RepoSpec {
            workdir: "/test".into(),
        },
    );
    repo.open = Loadable::Ready(());
    repo.head_branch = Loadable::Ready("main".into());
    repo.history_state.range_selection = Some(RangeSelection::new(
        CommitId("a".repeat(40).into()),
        Some(CommitId("b".repeat(40).into())),
        "base".into(),
        "tip".into(),
    ));
    repo.history_state.range_files = Loadable::Ready(Arc::new(vec![
        CommitFileChange::new("one".into(), FileStatusKind::Modified),
        CommitFileChange::new("a\n\"--continue".into(), FileStatusKind::Added),
    ]));
    repo
}

fn note(path: &str, text: &str) -> ReviewNote {
    ReviewNote {
        path: path.into(),
        text: text.into(),
    }
}

#[test]
fn review_handoff_encodes_only_real_paths_and_scoped_comments() {
    let mut repo = comparison();
    let key = ReviewKey::current(&repo).unwrap();
    let notes = vec![note("one", "a"), note("a\n\"--continue", "\n\"}\n--commit")];
    let packet = key.packet(&repo, &notes).unwrap();
    let data: serde_json::Value =
        serde_json::from_str(packet.prompt().lines().last().unwrap()).unwrap();
    assert_eq!(data["comments"][1]["path"], "a\n\"--continue");
    assert_eq!(data["comments"][1]["text"], notes[1].text);
    assert!(key.packet(&repo, &[]).is_err());
    for bad in [
        note("one", "  "),
        note("absent", "x"),
        note("one", "x\0"),
        note("one", &"x".repeat(8193)),
    ] {
        assert!(key.packet(&repo, &[bad]).is_err());
    }
    for path in ["/absolute", "../outside", ".git/config", "a/../two"] {
        let mut other = repo.clone();
        other.history_state.range_files = Loadable::Ready(Arc::new(vec![CommitFileChange::new(
            path.into(),
            FileStatusKind::Added,
        )]));
        assert!(key.packet(&other, &[note(path, "x")]).is_err());
    }
    repo.history_state.range_selection.as_mut().unwrap().to = Some(CommitId("c".repeat(40).into()));
    assert!(key.packet(&repo, &notes).is_err());
    repo.history_state.range_selection.as_mut().unwrap().to = None;
    assert!(ReviewKey::current(&repo).is_none());
}

#[cfg(unix)]
#[test]
fn review_handoff_rejects_lossy_paths() {
    use std::os::unix::ffi::OsStrExt;
    let mut repo = comparison();
    let key = ReviewKey::current(&repo).unwrap();
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&[0xff]));
    repo.history_state.range_files = Loadable::Ready(Arc::new(vec![CommitFileChange::new(
        path.clone(),
        FileStatusKind::Added,
    )]));
    assert!(
        key.packet(
            &repo,
            &[ReviewNote {
                path,
                text: "fix".into()
            }]
        )
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn review_handoff_checks_git_again_after_discovery_and_only_launches_on_confirmation() {
    use crate::msg::Msg;
    use gitcomet_core::services::ComparisonOptions;
    use gitcomet_core::test_support::{git_fixture::git_command, script::write_executable};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("repo");
    fs::create_dir(&dir).unwrap();
    let git = |args: &[&str]| {
        let output = git_command().current_dir(&dir).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "test@example.org"]);
    git(&["config", "user.name", "Fixture"]);
    git(&["config", "commit.gpgsign", "false"]);
    fs::write(dir.join(".git/info/exclude"), "/.revweave-test-state\n").unwrap();
    git(&["commit", "--allow-empty", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(dir.join("one"), "current").unwrap();
    git(&["add", "one"]);
    git(&["commit", "-m", "tip"]);
    let tip = git(&["rev-parse", "HEAD"]);
    let (store, _events) = AppStore::new_test(Arc::new(gitcomet_git_gix::GixBackend));
    store.disable_repo_monitors_for_test();
    store.dispatch(Msg::OpenRepo(dir.clone()));
    let end = std::time::Instant::now() + Duration::from_secs(12);
    let wait = |ready: fn(&RepoState) -> bool| loop {
        if let Some(repo) = store.snapshot().repos.first().filter(|r| ready(r)) {
            break repo.clone();
        }
        assert!(std::time::Instant::now() < end, "state did not settle");
        std::thread::sleep(Duration::from_millis(10));
    };
    let repo = wait(|r| {
        r.open.ready().is_some() && r.common_dir.is_some() && r.head_branch.ready().is_some()
    });
    store.dispatch(Msg::CompareWithOptions {
        repo_id: repo.id,
        from: CommitId(base.into()),
        to: Some(CommitId(tip.clone().into())),
        from_label: "base".into(),
        to_label: "tip".into(),
        options: ComparisonOptions::direct(),
    });
    let repo = wait(|r| ReviewKey::current(r).is_some());
    let packet = ReviewKey::current(&repo)
        .unwrap()
        .packet(&repo, &[note("one", "handle empty input")])
        .unwrap();
    let cli = temp.path().join("orca");
    write_executable(
        &cli,
        r#"#!/bin/sh
cd "$(dirname "$0")" || exit 1
case "$2" in
 installed) if [ -f race ]; then echo changed > repo/one; fi
 echo '{"ok":true,"result":{"agents":[{"id":"codex","default":true}]}}' ;;
 launch) echo "$*" >> attempts
 if [ -f lost ]; then echo '{"ok":true,"result":{}}'; else echo '{"ok":true,"result":{"sessionId":"review"}}'; fi ;;
 list) echo '{"ok":true,"result":{"agents":[{"sessionId":"review","state":"done","lastAssistantMessage":"reviewed"}]}}' ;;
 read) echo '{"ok":true,"result":{"state":"done","entries":[{"kind":"message","role":"assistant","text":"reviewed"}]}}' ;;
esac
"#,
    );
    let dispatcher = OrcaCliDispatcher::with_executable(cli).with_timeout(COMMAND_TIMEOUT);
    let options = RepairOptions {
        interval: Duration::ZERO,
        timeout: Duration::from_secs(2),
        allow_new_chat: false,
    };
    let run = || store.dispatch_review(packet.clone(), &dispatcher, options);
    let attempts = temp.path().join("attempts");
    assert!(!attempts.exists());
    git(&["switch", "-c", "different"]);
    assert!(run().is_err());
    git(&["switch", "main"]);
    fs::write(temp.path().join("race"), "test").unwrap();
    assert!(run().is_err());
    assert_eq!(fs::read_to_string(dir.join("one")).unwrap(), "changed\n");
    assert!(!attempts.exists());
    fs::remove_file(temp.path().join("race")).unwrap();
    fs::write(dir.join("one"), "current").unwrap();
    assert!(run().unwrap().contains("reviewed"));
    let log = fs::read_to_string(&attempts).unwrap();
    assert_eq!(log.matches("agent launch").count(), 1);
    assert!(log.contains("handle empty input") && log.contains(&tip));
    // A second explicit request receives no session id. Even a repeated
    // confirmation cannot automatically launch another agent over it.
    fs::write(temp.path().join("lost"), "yes").unwrap();
    assert!(run().is_err());
    assert!(run().is_err());
    let log = fs::read_to_string(attempts).unwrap();
    assert_eq!(log.matches("agent launch").count(), 2);
    assert_eq!(git(&["rev-parse", "HEAD"]), tip);
    assert!(git(&["status", "--porcelain"]).is_empty());
}
