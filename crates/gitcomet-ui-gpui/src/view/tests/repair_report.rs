use super::extension_view_panels::{click, shows};
use super::worktree_workspace::{divergent_sync_fixture, open_repository_window};
use super::*;
use crate::test_support::git;
use gitcomet_core::domain::{DiffArea, DiffTarget};
use gitcomet_core::services::SequencerState;

#[gpui::test]
fn repair_report_rechecks_extra_staged_files_without_advancing_a_cherry_pick(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, _linked) = divergent_sync_fixture();
    let head = git(&primary, &["rev-parse", "HEAD"]);
    let stop = gitcomet_core::test_support::git_fixture::git_command()
        .current_dir(&primary)
        .args(["cherry-pick", "topic"])
        .output()
        .unwrap();
    assert!(!stop.status.success());
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1400.), px(960.)));
    let repo = &store.snapshot().repos[0];
    let key = (repo.id, repo.lifetime());
    let request = store
        .preview_sequencer_repair(key.0, key.1, SequencerState::CherryPick)
        .unwrap();
    cx.update(|_, app| {
        view.update(app, |root, cx| {
            root.show_sequencer_report(key, Arc::new(request), cx)
        })
    });
    let wait = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        pump_until(cx, selector, |cx| {
            sync_view_snapshot(cx, &view);
            shows(cx, selector)
        });
    };
    wait(cx, "repair_worktree_0");
    assert!(!shows(cx, "repair_staged_0"));
    std::fs::write(primary.join("shared.txt"), "resolved\n").unwrap();
    std::fs::write(primary.join("extra file"), "unexpected\n").unwrap();
    git(&primary, &["add", "shared.txt", "extra file"]);
    click(cx, "repair_recheck");
    wait(cx, "repair_staged_1");
    assert!(shows(cx, "repair_staged_0"));
    click(cx, "repair_staged_1");
    pump_until(cx, "the current staged diff of the extra path", |cx| {
        sync_view_snapshot(cx, &view);
        matches!(&store.snapshot().repos[0].diff_state.diff_target,
            Some(DiffTarget::WorkingTree { path,area: DiffArea::Staged,.. }) if path == Path::new("extra file"))
    });
    assert_eq!(git(&primary, &["rev-parse", "HEAD"]), head);
    assert!(primary.join(".git/CHERRY_PICK_HEAD").exists());
    // Removing only the fixture's stop invalidates an already displayed report.
    git(&primary, &["cherry-pick", "--quit"]);
    click(cx, "repair_recheck");
    wait(cx, "repair_unverified");
    assert!(!shows(cx, "repair_staged_1"));
    assert_eq!(git(&primary, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&primary, &["show", ":extra file"]), b"unexpected\n");
}
