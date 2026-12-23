//! Confirmations retain the scope the user saw, including across a repaint.
use super::*;
use crate::view::test_support::{drain_store_worker, repo_ops_rev};
use gitcomet_core::domain::{FileStatus, FileStatusKind};
use gitcomet_state::model::RepoState;

mod access;
mod removal;

type View = gpui::Entity<crate::view::GitCometView>;
const REPO: RepoId = RepoId(911);

fn scope() -> PopoverKind {
    PopoverKind::DiscardFolderChangesConfirm {
        repo_id: REPO,
        section: StatusSection::CombinedUnstaged,
        folder: Arc::from(Path::new("src")),
    }
}

fn file(path: Option<&str>) -> PopoverKind {
    PopoverKind::DiscardChangesConfirm {
        repo_id: REPO,
        area: DiffArea::Unstaged,
        path: path.map(Into::into),
    }
}

fn open(cx: &mut gpui::VisualTestContext, view: &View, kind: PopoverKind) {
    cx.update(|window, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.open_popover_at(kind, gpui::point(px(280.0), px(70.0)), window, cx);
        });
    });
    draw_and_drain_test_window(cx);
    assert!(popover_kind(cx, view).is_some());
}

fn select(cx: &mut gpui::VisualTestContext, view: &View, paths: &[&str]) {
    cx.update(|_, app| {
        view.read(app).details_pane.clone().update(app, |pane, cx| {
            pane.status_multi_selection.insert(
                REPO,
                StatusMultiSelection {
                    unstaged: paths.iter().map(std::path::PathBuf::from).collect(),
                    ..Default::default()
                },
            );
            cx.notify();
        });
    });
}

fn replace_status(
    cx: &mut gpui::VisualTestContext,
    view: &View,
    publish: bool,
    edit: impl FnOnce(&mut RepoState),
) {
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            let mut state = this.store.snapshot();
            let repo = Arc::make_mut(&mut state)
                .repos
                .iter_mut()
                .find(|r| r.id == REPO)
                .unwrap();
            edit(repo);
            if publish {
                push_test_state(this, state, cx);
            } else {
                // Worker has published a snapshot; the view has not observed it yet.
                this.store.replace_snapshot_for_test(state);
            }
        });
    });
    if publish {
        draw_and_drain_test_window(cx);
    }
}

fn click(cx: &mut gpui::VisualTestContext, view: &View, id: &'static str) {
    let center = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    simulate_counted_click(cx, center, 1);
    draw_and_drain_test_window(cx);
    drain_store_worker(view, cx);
}

fn assert_refused(cx: &mut gpui::VisualTestContext, view: &View, button: &'static str) {
    let before = repo_ops_rev(view, cx, REPO);
    click(cx, view, button);
    assert_eq!(
        repo_ops_rev(view, cx, REPO),
        before,
        "the unreviewed discard reached the store"
    );
    assert!(
        popover_kind(cx, view).is_some(),
        "the reason stays in the dialog"
    );
}

fn add_file(repo: &mut RepoState) {
    let mut paths = repo.worktree_status_entries().unwrap().to_vec();
    paths.push(FileStatus {
        path: "src/later.txt".into(),
        kind: FileStatusKind::Untracked,
        conflict: None,
    });
    repo.worktree_status = Loadable::Ready(Arc::new(paths));
    repo.worktree_status_rev += 1;
}

#[gpui::test]
fn discard_folder_never_adds_an_untracked_file_on_refresh(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs", "src/b.rs", "docs/c.md"]);
    open(cx, &view, scope());
    replace_status(cx, &view, true, add_file);
    assert_refused(cx, &view, "discard_folder_changes_go");
}

#[gpui::test]
fn discard_does_not_exchange_two_equal_sized_selections(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs", "src/b.rs", "src/c.rs"]);
    select(cx, &view, &["src/a.rs", "src/b.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    select(cx, &view, &["src/a.rs", "src/c.rs"]);
    assert_refused(cx, &view, "discard_changes_go");
    cx.update(|_, app| {
        let pane = view.read(app).details_pane.read(app);
        let paths = pane.status_selected_paths_for_area(REPO, DiffArea::Unstaged);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1], Path::new("src/c.rs"));
    });
}

#[gpui::test]
fn discard_checks_for_a_newer_worker_snapshot_before_a_click(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    replace_status(cx, &view, false, |repo| {
        repo.worktree_status = Loadable::Ready(Arc::new(vec![FileStatus {
            path: "src/a.rs".into(),
            kind: FileStatusKind::Untracked,
            conflict: None,
        }]));
        repo.worktree_status_rev += 1;
    });
    assert_refused(cx, &view, "discard_changes_go");
}

#[gpui::test]
fn discard_does_not_follow_an_id_to_a_reopened_repository(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    open(cx, &view, file(Some("src/a.rs")));
    replace_status(cx, &view, false, |repo| {
        *repo = repo_with_unstaged(REPO, &["src/a.rs"])
    });
    assert_refused(cx, &view, "discard_changes_go");
}

#[gpui::test]
fn discard_is_disabled_while_a_local_action_is_pending(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    select(cx, &view, &["src/a.rs"]);
    open(cx, &view, file(None));
    replace_status(cx, &view, true, |repo| repo.local_actions_in_flight = 1);
    assert_refused(cx, &view, "discard_changes_go");
    replace_status(cx, &view, true, |repo| repo.local_actions_in_flight = 0);
    let before = repo_ops_rev(&view, cx, REPO);
    click(cx, &view, "discard_changes_go");
    assert!(repo_ops_rev(&view, cx, REPO) > before);
    assert_eq!(popover_kind(cx, &view), None);
}

#[gpui::test]
fn discard_all_needs_review_when_a_new_path_appears(cx: &mut gpui::TestAppContext) {
    let (view, cx) = status_tree_view(cx, REPO, &["src/a.rs"]);
    replace_status(cx, &view, true, |repo| {
        repo.submodules = Loadable::Ready(Arc::new(vec![]));
        repo.submodules_rev += 1;
    });
    open(cx, &view, PopoverKind::DiscardAllConfirm { repo_id: REPO });
    replace_status(cx, &view, true, add_file);
    assert_refused(cx, &view, "discard_all_confirm_go");
}
