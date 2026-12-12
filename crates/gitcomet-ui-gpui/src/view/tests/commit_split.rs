use super::extension_view_panels::{click, shows};
use super::worktree_workspace::open_repository_window;
use super::*;
use crate::test_support::git;

#[gpui::test]
fn commit_split_group_selects_related_files_and_waits_for_explicit_stage(
    cx: &mut gpui::TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = canonicalize_or_original(temp.path().to_owned());
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    let paths = ["billing.rs", "billing_test.rs", "README.md"];
    for name in paths {
        std::fs::write(root.join(name), "before\n").unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "before"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    for name in paths {
        std::fs::write(root.join(name), format!("changed {name}\n")).unwrap();
    }
    let (store, view, cx) = open_repository_window(cx, &root);
    pump_until(cx, "commit split suggestions", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "commit_split_show")
    });
    click(cx, "commit_split_show");
    click(cx, "commit_split_file_0");
    pump_until(cx, "unstaged change in the diff viewer", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos[0].diff_state.diff_target.as_ref()
            == Some(&DiffTarget::working_tree(
                "billing.rs".into(),
                DiffArea::Unstaged,
            ))
    });
    click(cx, "commit_split_select");
    assert!(git(&root, &["diff", "--cached", "--name-only"]).is_empty());
    click(cx, "stage_selected_button");
    pump_until(cx, "stage exactly the two reviewed files", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().repos[0]
            .staged_status_entries()
            .is_some_and(|s| s.len() == 2)
    });
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        b"billing.rs\nbilling_test.rs\n"
    );
    assert_eq!(git(&root, &["diff", "--name-only"]), b"README.md\n");
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
}
