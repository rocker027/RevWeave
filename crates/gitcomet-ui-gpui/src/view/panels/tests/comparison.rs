use super::*;
use gitcomet_core::domain::{Commit, CommitFileChange, CommitId, CommitParentIds, FileStatusKind};
use gitcomet_state::model::{
    CommitMultiSelection, ComparisonSource, Loadable, RangeSelection, RepoId,
};

fn sha(ix: usize) -> String {
    format!("{ix:040}")
}

fn log_commit(ix: usize) -> Commit {
    Commit {
        id: CommitId(sha(ix).into()),
        parent_ids: CommitParentIds::new(),
        summary: format!("commit {ix}").into(),
        author: "Alice".into(),
        time: std::time::SystemTime::UNIX_EPOCH,
    }
}

/// What state the comparison's changed-file list is in. `Loaded(n)` is the
/// common case; the other two exist because their render paths differ in ways
/// that are easy to regress into each other.
enum Files {
    Loading,
    Failed(&'static str),
    Loaded(usize),
    /// The test supplies every Store completion itself. Installing the
    /// unconfigured repository would race those completions with errors.
    Controlled(usize),
}

impl Files {
    fn into_loadable(self) -> Loadable<Arc<Vec<CommitFileChange>>> {
        match self {
            Files::Loading => Loadable::Loading,
            Files::Failed(message) => Loadable::Error(message.to_string()),
            Files::Loaded(count) | Files::Controlled(count) => Loadable::Ready(Arc::new(
                (0..count)
                    .map(|ix| {
                        CommitFileChange::new(
                            std::path::PathBuf::from(format!("src/file_{ix}.rs")),
                            FileStatusKind::Modified,
                        )
                        .with_line_stats((Some(1), Some(0)).into())
                    })
                    .collect(),
            )),
        }
    }
}

/// Put the details pane into an active comparison and draw it. `commit_count`
/// commits go into the log (newest first, so index 0 is the tip); `selected` is
/// how many of them are also multi-selected, which is what decides whether the
/// comparison presents itself as a merged multi-selection or as two named
/// points. `files` is the state of the changed-file section below the cards.
fn draw_comparison(
    cx: &mut gpui::TestAppContext,
    repo_id: RepoId,
    commit_count: usize,
    selected: usize,
    files: Files,
) -> &mut gpui::VisualTestContext {
    draw_comparison_view(cx, repo_id, commit_count, selected, files).1
}

/// [`draw_comparison`], also returning the root view.
fn draw_comparison_view(
    cx: &mut gpui::TestAppContext,
    repo_id: RepoId,
    commit_count: usize,
    selected: usize,
    files: Files,
) -> (
    gpui::Entity<super::super::GitCometView>,
    &mut gpui::VisualTestContext,
) {
    // Oldest is the base, newest the tip — the same ordering the reducer
    // produces for either flow.
    let range = RangeSelection {
        from: CommitId(sha(commit_count.saturating_sub(1)).into()),
        to: Some(CommitId(sha(0).into())),
        from_label: "base".into(),
        to_label: "tip".into(),
        options: Default::default(),
        base: None,
        source: if selected >= 2 {
            ComparisonSource::MergedSelection
        } else {
            ComparisonSource::Explicit
        },
    };
    draw_details(
        cx,
        repo_id,
        commit_count,
        &(0..selected).collect::<Vec<_>>(),
        Some(range),
        files,
    )
}

/// Draw the details pane over a log of `commit_count` commits, with the log
/// rows `selected` multi-selected and `range` as the active comparison.
fn draw_details<'a>(
    cx: &'a mut gpui::TestAppContext,
    repo_id: RepoId,
    commit_count: usize,
    selected: &[usize],
    range: Option<RangeSelection>,
    files: Files,
) -> (
    gpui::Entity<super::super::GitCometView>,
    &'a mut gpui::VisualTestContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| {
        super::super::GitCometView::new(store, events, None, window, cx)
    });

    cx.update(|_window, app| {
        view.update(app, |this, cx| {
            let mut repo = opening_repo_state(repo_id, Path::new("/tmp/repo-range-compare"));
            repo.open = Loadable::Ready(());
            repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
            repo.head_branch = Loadable::Ready("main".into());
            repo.status = Loadable::Ready(gitcomet_core::domain::RepoStatus::default().into());
            repo.log = Loadable::Ready(Arc::new(gitcomet_core::domain::LogPage {
                commits: (0..commit_count).map(log_commit).collect(),
                next_cursor: None,
            }));
            repo.log_rev = 1;
            repo.history_state.multi_selection = CommitMultiSelection {
                commits: selected
                    .iter()
                    .map(|&ix| CommitId(sha(ix).into()))
                    .collect::<Vec<_>>()
                    .into(),
                ..Default::default()
            };
            repo.history_state.range_selection = range;
            let controlled = matches!(files, Files::Controlled(_));
            repo.history_state.range_files = files.into_loadable();

            let next_state = app_state_with_repo(repo, repo_id);
            this.store
                .replace_snapshot_for_test(Arc::clone(&next_state));
            if controlled {
                crate::view::test_support::push_test_state(this, next_state, cx);
            } else {
                push_test_state(this, next_state, cx);
            }
        });
    });

    cx.update(|window, app| {
        let _ = window.draw(app);
    });
    (view, cx)
}

#[gpui::test]
fn adjacent_comparison_mode_button_switches_both_directions(cx: &mut gpui::TestAppContext) {
    assert_adjacent_mode_button(cx, 460.0);
}

#[gpui::test]
fn adjacent_comparison_mode_button_fits_a_narrow_details_pane(cx: &mut gpui::TestAppContext) {
    assert_adjacent_mode_button(cx, 260.0);
}

fn assert_adjacent_mode_button(cx: &mut gpui::TestAppContext, width: f32) {
    let repo_id = RepoId(112);
    let (view, cx) = draw_comparison_view(cx, repo_id, 3, 2, Files::Loaded(1));
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            this.details_width = px(width);
            this.details_render_width = px(width);
            let mut state = (*this.store.snapshot()).clone();
            let repo = &mut state.repos[0];
            let Loadable::Ready(page) = &mut repo.log else {
                panic!("fixture log is loaded");
            };
            let page = Arc::make_mut(page);
            page.commits[0].parent_ids.push(CommitId(sha(1).into()));
            page.commits[1].parent_ids.push(CommitId(sha(2).into()));
            repo.log_rev += 1;
            repo.history_state.log = repo.log.clone();
            repo.history_state.log_rev += 1;
            let range = repo.history_state.range_selection.as_mut().unwrap();
            range.from = CommitId(sha(2).into());
            range.to = Some(CommitId(sha(0).into()));
            let state = Arc::new(state);
            this.store.replace_snapshot_for_test(state.clone());
            push_test_state(this, state, cx);
        });
    });
    for expected_source in [
        ComparisonSource::AdjacentPair,
        ComparisonSource::MergedSelection,
    ] {
        crate::test_support::refresh_and_draw(cx);
        let button = cx
            .debug_bounds("range_comparison_toggle_mode")
            .expect("mode button");
        let body = cx.debug_bounds("range_comparison_body").unwrap();
        assert!(button.left() >= body.left() && button.right() <= body.right());
        assert!(button.size.width > px(0.0) && button.size.height > px(0.0));
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let done = cx.update(|_, app| {
                view.update(app, |this, cx| {
                    let state = this.store.snapshot();
                    let range = state.repos[0]
                        .history_state
                        .range_selection
                        .as_ref()
                        .unwrap();
                    if range.source != expected_source {
                        return false;
                    }
                    let expected_from = if expected_source == ComparisonSource::AdjacentPair {
                        1
                    } else {
                        2
                    };
                    assert_eq!(range.from, CommitId(sha(expected_from).into()));
                    assert_eq!(range.to, Some(CommitId(sha(0).into())));
                    push_test_state(this, state, cx);
                    true
                })
            });
            if done {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "mode click did not dispatch its displayed endpoints"
            );
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    // A normal explicit comparison retains its existing presentation without a toggle.
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            let mut state = (*this.store.snapshot()).clone();
            state.repos[0]
                .history_state
                .range_selection
                .as_mut()
                .unwrap()
                .source = ComparisonSource::Explicit;
            let state = Arc::new(state);
            this.store.replace_snapshot_for_test(state.clone());
            push_test_state(this, state, cx);
        });
    });
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("range_comparison_toggle_mode").is_none());
}

fn clipboard_text(cx: &mut gpui::VisualTestContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
fn copy_range_button_copies_full_shas_in_a_narrow_details_pane(cx: &mut gpui::TestAppContext) {
    let (view, cx) = draw_comparison_view(cx, RepoId(121), 4, 3, Files::Loaded(1));
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            this.details_width = px(260.0);
            this.details_render_width = px(260.0);
            cx.notify();
        });
    });
    crate::test_support::refresh_and_draw(cx);
    let body = cx.debug_bounds("range_comparison_body").unwrap();
    let [titles, range] = ["commit_multi_copy_titles", "commit_multi_copy_range"].map(|id| {
        let bounds = cx.debug_bounds(id).expect(id);
        assert!(bounds.left() >= body.left() && bounds.right() <= body.right());
        assert!(bounds.size.width > px(0.0) && bounds.size.height > px(0.0));
        bounds
    });
    assert!(
        titles.right() <= range.left(),
        "the buttons must not overlap"
    );

    cx.simulate_click(range.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx), Some(format!("{}^..{}", sha(2), sha(0))));
}

#[gpui::test]
fn copy_range_button_is_disabled_for_a_selection_with_a_gap(cx: &mut gpui::TestAppContext) {
    let (view, cx) = draw_details(cx, RepoId(122), 4, &[0, 1, 3], None, Files::Loading);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    assert!(cx.debug_bounds("commit_multi_copy_titles").is_some());
    let range = cx.debug_bounds("commit_multi_copy_range").unwrap();
    cx.simulate_click(range.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(clipboard_text(cx).as_deref(), Some("before"));
    // An enabled button would have answered the click with a toast.
    let toasts = cx.update(|_, app| view.read(app).toast_host.read(app).toast_count_for_tests());
    assert_eq!(toasts, 0, "a disabled button must ignore the click");
}

#[gpui::test]
fn an_explicit_comparison_has_no_selection_copy_buttons(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(123), 2, 0, Files::Loaded(1));
    assert!(cx.debug_bounds("commit_multi_copy_titles").is_none());
    assert!(cx.debug_bounds("commit_multi_copy_range").is_none());
}

/// Three or more commits with a gap have no merged diff, so the reducer opens
/// no comparison for them. The pane lists them and says why there is no diff,
/// rather than leaving a list that reads as if the diff were still to come.
#[gpui::test]
fn a_selection_without_a_merged_diff_says_why(cx: &mut gpui::TestAppContext) {
    let (_, cx) = draw_details(cx, RepoId(76), 4, &[0, 1, 3], None, Files::Loading);

    assert!(
        cx.debug_bounds("multi_commit_no_merged_diff").is_some(),
        "expected the no-comparison hint"
    );
    assert!(cx.debug_bounds("commit_multi_row_0").is_some());
    assert!(cx.debug_bounds("commit_multi_row_2").is_some());
    assert!(
        cx.debug_bounds("range_comparison_body").is_none(),
        "no comparison body without a comparison"
    );
}

/// A range comparison started via "mark + compare" (or a branch/tag/worktree
/// compare) leaves `multi_selection` empty — the endpoints live only in
/// `range_selection`. The compared-commit preview cards must still render,
/// resolved from those endpoints by looking each SHA up in the log.
///
/// Regression guard: the cards were built with a virtualized `uniform_list`
/// inside a fixed-height, non-scrolling container, which painted nothing and
/// left only the "Viewing diff between N commits" subheader visible.
#[gpui::test]
fn range_comparison_renders_endpoint_commit_cards(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(77), 2, 0, Files::Loaded(1));

    assert!(
        cx.debug_bounds("commit_multi_row_0").is_some(),
        "expected the tip commit's preview card to render for a range comparison"
    );
    assert!(
        cx.debug_bounds("commit_multi_row_1").is_some(),
        "expected the base commit's preview card to render for a range comparison"
    );
}

#[gpui::test]
fn range_comparison_reads_missing_endpoints_without_changing_the_log(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_support::{git, refresh_and_draw};
    use gitcomet_core::services::GitBackend;

    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let commit = |author: &str, title: &str| {
        git(
            dir.path(),
            &[
                "-c",
                &format!("user.name={author}"),
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                title,
            ],
        );
        let id = String::from_utf8(git(dir.path(), &["rev-parse", "HEAD"])).unwrap();
        CommitId(id.trim().into())
    };
    let base = commit("Blue", "Blue theme");
    let tip = commit("Green", "Green theme");
    let backend = gitcomet_git_gix::GixBackend.open(dir.path()).unwrap();
    let repo_id = RepoId(120);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(1));
    let compare = |cx: &mut gpui::VisualTestContext, from: &CommitId, to: &CommitId| {
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                let mut state = this.store.snapshot();
                let repo = &mut Arc::make_mut(&mut state).repos[0];
                repo.history_state.range_selection = Some(RangeSelection::new(
                    from.clone(),
                    Some(to.clone()),
                    "from".into(),
                    "to".into(),
                ));
                this.store.replace_snapshot_for_test(state.clone());
                crate::view::test_support::push_test_state(this, state, cx);
            })
        });
        refresh_and_draw(cx);
    };
    cx.update(|_, app| view.read(app).store.insert_repo_for_test(repo_id, backend));
    let displayed = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        refresh_and_draw(cx);
        cx.update(|_, app| {
            let pane = view.read(app).details_pane.read(app);
            let repo = pane.active_repo().unwrap();
            assert_eq!(repo.log.ready().unwrap().commits[0].id, log_commit(0).id);
            let cache = pane.range_comparison_commits_cache.borrow();
            cache
                .as_ref()
                .unwrap()
                .cards
                .iter()
                .map(|card| (card.summary.to_string(), card.author.to_string()))
                .collect::<Vec<_>>()
        })
    };
    compare(cx, &base, &tip);
    assert_eq!(
        displayed(cx),
        [
            ("Green theme".into(), "Green".into()),
            ("Blue theme".into(), "Blue".into()),
        ]
    );
    // Change endpoints while a lookup is still pending. A cached log row wins.
    compare(cx, &tip, &base);
    compare(cx, &base, &log_commit(0).id);
    assert_eq!(
        displayed(cx),
        [
            ("commit 0".into(), "Alice".into()),
            ("Blue theme".into(), "Blue".into()),
        ]
    );
}

#[gpui::test]
fn working_tree_comparison_shows_scope_and_revisions_in_a_narrow_pane(
    cx: &mut gpui::TestAppContext,
) {
    let repo_id = RepoId(109);
    let mut range = RangeSelection::new(
        CommitId(sha(1).into()),
        None,
        "feature/a-long-branch-name-for-review".into(),
        "Working tree".into(),
    );
    let (view, cx) = draw_details(cx, repo_id, 2, &[], Some(range.clone()), Files::Loaded(1));
    cx.update(|_, app| {
        view.update(app, |view, cx| {
            view.details_width = px(300.0);
            view.details_render_width = px(300.0);
            cx.notify();
        });
    });
    crate::test_support::refresh_and_draw(cx);
    let body = cx.debug_bounds("range_comparison_body").unwrap();
    for selector in [
        "range_comparison_revisions",
        "range_comparison_untracked_notice",
        "range_comparison_toggle_untracked",
    ] {
        let bounds = cx.debug_bounds(selector).expect(selector);
        assert!(bounds.left() >= body.left() && bounds.right() <= body.right());
        assert!(bounds.size.height > px(0.0));
    }
    assert!(cx.debug_bounds("range_file_109_0").is_some());

    range.to = Some(CommitId(sha(0).into()));
    range.to_label = "main".into();
    cx.update(|_, app| {
        view.update(app, |view, cx| {
            let mut state = (*view.store.snapshot()).clone();
            state
                .repos
                .iter_mut()
                .find(|repo| repo.id == repo_id)
                .unwrap()
                .history_state
                .range_selection = Some(range.clone());
            let state = Arc::new(state);
            view.store.replace_snapshot_for_test(state.clone());
            push_test_state(view, state, cx);
        });
    });
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("range_comparison_revisions").is_some());
    assert!(
        cx.debug_bounds("range_comparison_untracked_notice")
            .is_none()
    );
    assert!(
        cx.debug_bounds("range_comparison_toggle_untracked")
            .is_none()
    );
}

/// Every plain history click leaves one commit in `multi_selection`, so a
/// comparison started from a context menu afterwards finds a stale selection
/// sitting there. The cards must come from the comparison's own endpoints, not
/// from that leftover — showing it would name a commit that is not part of the
/// comparison at all.
#[gpui::test]
fn a_leftover_single_selection_does_not_supply_the_cards(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(78), 3, 1, Files::Loaded(1));

    assert!(
        cx.debug_bounds("commit_multi_row_0").is_some(),
        "expected the comparison's tip card"
    );
    assert!(
        cx.debug_bounds("commit_multi_row_1").is_some(),
        "expected both endpoints as cards, not the single leftover selection"
    );
}

/// A multi-selection comparison renders one card per selected commit, so a
/// large selection would otherwise grow an unbounded column and push the
/// changed-file list — the part the user came for — off the pane. The card
/// area is capped at half the comparison body, so the two lists split it
/// evenly and the cards scroll beyond that.
#[gpui::test]
fn a_large_multi_selection_splits_the_body_evenly_with_the_file_list(
    cx: &mut gpui::TestAppContext,
) {
    // Far more commits than can fit in half the body at ~44px per card. The
    // `debug_bounds` selectors below are literals, so they track these.
    const REPO_ID: RepoId = RepoId(79);
    const SELECTED: usize = 60;
    let cx = draw_comparison(cx, REPO_ID, SELECTED, SELECTED, Files::Loaded(3));

    let body = cx
        .debug_bounds("range_comparison_body")
        .expect("the comparison body should render");
    let cards = cx
        .debug_bounds("range_comparison_cards")
        .expect("the card area should render");
    let files = cx
        .debug_bounds("range_comparison_files")
        .expect("the changed-file section should render");
    let row = cx
        .debug_bounds("commit_multi_row_0")
        .expect("the first card should render");

    // Guard the comparisons below against a collapsed (zero-height) layout,
    // which would satisfy them vacuously.
    assert!(
        cards.size.height >= row.size.height,
        "the card area should be at least one card tall"
    );

    // Derive the uncapped height from a real card rather than the layout
    // constant, so this stays honest if the card height changes.
    let natural_height = row.size.height * SELECTED as f32;
    assert!(
        natural_height > cards.size.height,
        "the selection should overflow the card area (natural {natural_height:?}, actual {:?})",
        cards.size.height
    );

    // The cap is half the *body*, not half the window — so it holds whatever
    // height the splitter leaves the pane at.
    assert!(
        cards.size.height <= body.size.height * 0.5 + px(1.0),
        "the card area should be capped at half the body (got {:?} of {:?})",
        cards.size.height,
        body.size.height
    );
    // The copy buttons share that cap rather than adding to it.
    let section = cx
        .debug_bounds("range_comparison_cards_section")
        .expect("the card section should render");
    let buttons = cx
        .debug_bounds("commit_multi_copy_titles")
        .expect("the copy buttons should render");
    assert!(section.size.height <= body.size.height * 0.5 + px(1.0));
    assert!(buttons.top() >= section.top() && buttons.bottom() <= cards.top());
    assert!(cards.bottom() <= section.bottom() + px(1.0));
    // And the file list keeps essentially the other half. Not exactly half: the
    // subheader line and the body's two gaps come out of the body before either
    // list, so the shortfall is that chrome rather than anything the cards took.
    // A cap that stopped working would put this far below 40%.
    assert!(
        files.size.height >= body.size.height * 0.4,
        "the file list should keep essentially the other half (files {:?} of body {:?})",
        files.size.height,
        body.size.height
    );

    // Capped means virtualized: the far end of the selection is scrolled out.
    assert!(
        cx.debug_bounds("commit_multi_row_59").is_none(),
        "the last card should be out of view rather than stretching the pane"
    );

    // The point of the cap: the changed-file list still has room below.
    assert!(
        cx.debug_bounds("range_file_79_0").is_some(),
        "the changed-file list must stay visible under a large selection"
    );
}

/// A two-endpoint comparison is nowhere near the cap, so its cards size to
/// their content and leave the rest of the body to the file list.
#[gpui::test]
fn a_small_comparison_sizes_its_cards_to_content(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(83), 2, 0, Files::Loaded(3));

    let body = cx
        .debug_bounds("range_comparison_body")
        .expect("the comparison body should render");
    let cards = cx
        .debug_bounds("range_comparison_cards")
        .expect("the card area should render");
    let row = cx
        .debug_bounds("commit_multi_row_0")
        .expect("the first card should render");

    assert!(
        cards.size.height <= row.size.height * 2.0 + px(1.0),
        "two endpoints should occupy two rows, not the whole cap"
    );
    assert!(
        cards.size.height < body.size.height * 0.5,
        "a small comparison should stay well under the cap"
    );
}

/// A failed file listing must not render as "No files." — that is exactly what
/// a genuinely identical pair of commits looks like, so the user would read a
/// broken comparison as a successful, empty one.
#[gpui::test]
fn a_failed_file_listing_shows_the_error_not_an_empty_comparison(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(80), 2, 0, Files::Failed("object not found"));

    assert!(
        cx.debug_bounds("range_files_error").is_some(),
        "a failed listing should render its error"
    );
    assert!(
        cx.debug_bounds("range_files_empty").is_none(),
        "a failed listing must not be presented as an empty comparison"
    );
    // And it must not claim a count it never got.
    assert!(cx.debug_bounds("range_files_label_pending").is_some());
    assert!(cx.debug_bounds("range_files_label_count").is_none());
}

/// While the listing loads there is no count to state, so the section header
/// must not assert one — "0 changed" is both definite and usually wrong.
#[gpui::test]
fn a_loading_file_listing_does_not_claim_a_count(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(81), 2, 0, Files::Loading);

    assert!(
        cx.debug_bounds("range_files_loading").is_some(),
        "a loading listing should say so"
    );
    assert!(
        cx.debug_bounds("range_files_label_pending").is_some(),
        "the header must not state a count before there is one"
    );
    assert!(cx.debug_bounds("range_files_label_count").is_none());
    assert!(cx.debug_bounds("range_files_empty").is_none());
}

/// A genuinely empty comparison still reads as empty, and does state its count.
#[gpui::test]
fn an_empty_comparison_reads_as_empty(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(82), 2, 0, Files::Loaded(0));

    assert!(cx.debug_bounds("range_files_empty").is_some());
    assert!(cx.debug_bounds("range_files_error").is_none());
    assert!(cx.debug_bounds("range_files_label_count").is_some());
}

/// No repository handle is installed: the normal Store entry points schedule
/// their loads, but this test controls when each completion enters the reducer.
/// After the initial fixture every state transition is a dispatched message.
#[gpui::test]
fn live_comparison_keeps_rendered_patch_until_the_latest_file_list_reconciles_it(
    cx: &mut gpui::TestAppContext,
) {
    use gitcomet_core::domain::{Diff, DiffTarget, FileDiffText};
    use gitcomet_state::msg::{InternalMsg, RepoExternalChange};

    let repo_id = RepoId(114);
    let from = CommitId(sha(1).into());
    let range = RangeSelection::new(from.clone(), None, "source".into(), "Working tree".into());
    let (view, cx) = draw_details(cx, repo_id, 2, &[], Some(range), Files::Controlled(1));
    let store = cx.update(|_, app| view.read(app).store.clone());
    store.disable_repo_monitors_for_test();
    set_diff_content_mode_for_test(cx, &view, DiffContentMode::Collapsed);
    let publish = |cx: &mut gpui::VisualTestContext| {
        store
            .barrier_for_test()
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("queued Store reductions completed");
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                crate::view::test_support::push_test_state(this, store.snapshot(), cx);
            })
        });
        crate::test_support::refresh_and_draw(cx);
    };
    let row = cx.debug_bounds("range_file_114_0").unwrap();
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    publish(cx);
    let path = std::path::PathBuf::from("src/file_0.rs");
    let target = DiffTarget::commit_range(from.clone(), None, Some(path.clone()));
    assert_eq!(
        store.snapshot().repos[0].diff_state.diff_target.as_ref(),
        Some(&target)
    );
    let sentinel = "kept_modified_patch_sentinel";
    let patch = Diff::from_unified(
        target.clone(),
        &format!(
            "diff --git a/src/file_0.rs b/src/file_0.rs\n--- a/src/file_0.rs\n+++ b/src/file_0.rs\n@@ -1 +1 @@\n-old\n+{sentinel}\n"
        ),
    );
    store.dispatch(Msg::Internal(InternalMsg::DiffLoaded {
        repo_id,
        target: target.clone(),
        result: Ok(patch),
    }));
    store.dispatch(Msg::Internal(InternalMsg::DiffFileLoaded {
        repo_id,
        target: target.clone(),
        result: Ok(Some(FileDiffText::new(
            path.clone(),
            Some("old\n".into()),
            Some(format!("{sentinel}\n")),
        ))),
    }));
    publish(cx);
    let rendered_content = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            let pane = view.read(app).diff_renderer.read(app);
            pane.rendered_diff_target() == Some(&target)
                && pane
                    .rendered_patch_diff_loadable()
                    .and_then(Loadable::ready)
                    .is_some_and(|patch| {
                        patch.lines.iter().any(|line| line.text.contains(sentinel))
                    })
                && (0..pane.file_diff_split_row_len())
                    .filter_map(|ix| pane.file_diff_split_row(ix))
                    .any(|row| {
                        row.new
                            .as_deref()
                            .is_some_and(|line| line.contains(sentinel))
                    })
        })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !rendered_content(cx) {
        assert!(
            std::time::Instant::now() < deadline,
            "the selected Modified patch must actually reach the renderer"
        );
        cx.run_until_parked();
        crate::test_support::refresh_and_draw(cx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(cx.debug_bounds("diff_body_container").is_some());
    let before = store.snapshot().repos[0]
        .history_state
        .range_selection
        .clone()
        .unwrap();
    let previous_request = store.snapshot().repos[0].history_state.range_files_request;
    store.dispatch(Msg::RepoExternallyChanged {
        repo_id,
        change: RepoExternalChange::worktree(),
    });
    publish(cx);
    let pending = store.snapshot();
    let history = &pending.repos[0].history_state;
    assert!(history.range_files_in_flight);
    let latest_request = history.range_files_request;
    assert!(latest_request > previous_request);
    assert_eq!(history.range_selection.as_ref(), Some(&before));
    assert!(
        rendered_content(cx),
        "starting a refresh must preserve the current patch"
    );

    // The file list remains held. An earlier independent diff read now reports
    // an empty file; it must not blank the selected patch ahead of that list.
    store.dispatch(Msg::Internal(InternalMsg::DiffLoaded {
        repo_id,
        target: target.clone(),
        result: Ok(Diff {
            target: target.clone(),
            lines: Vec::new(),
        }),
    }));
    store.dispatch(Msg::Internal(InternalMsg::DiffFileLoaded {
        repo_id,
        target: target.clone(),
        result: Ok(Some(FileDiffText::new(path, None, None))),
    }));
    publish(cx);
    cx.update(|window, app| {
        window.simulate_next_frame(app);
        let _ = window.draw(app);
    });
    assert_eq!(
        store.snapshot().repos[0].diff_state.diff_target.as_ref(),
        Some(&target)
    );
    assert!(
        rendered_content(cx),
        "an early empty diff must not erase the rendered patch while the range result is pending"
    );

    store.dispatch(Msg::Internal(InternalMsg::RangeFilesLoaded {
        repo_id,
        from: from.clone(),
        to: None,
        request: latest_request,
        result: Ok(gitcomet_core::services::Comparison::new(from, Vec::new())),
    }));
    publish(cx);
    let state = store.snapshot();
    let repo = &state.repos[0];
    assert!(
        repo.history_state
            .range_files
            .ready()
            .is_some_and(|files| files.is_empty())
    );
    assert!(repo.diff_state.diff_target.is_none());
    let after = repo.history_state.range_selection.as_ref().unwrap();
    assert_eq!(
        (&after.from, &after.to, after.source, after.options),
        (&before.from, &before.to, before.source, before.options)
    );
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .diff_renderer
                .read(app)
                .rendered_diff_target()
                .is_none()
        );
        assert_eq!(
            view.read(app).main_pane.read(app).active_content(app),
            crate::view::panes::main::MainPaneContent::History
        );
    });
    assert!(cx.debug_bounds("range_comparison_body").is_some());
    assert!(cx.debug_bounds("range_files_empty").is_some());
}

/// A selected worktree row shows *that* worktree's changed files, not this
/// tab's. Everything below the header belongs to a different checkout, so the
/// view has to take the pane over rather than sit alongside a commit's details.
mod worktree_uncommitted {
    use super::*;
    use gitcomet_core::domain::{FileStatus, WorktreeDirtySummary};

    fn file(path: &str, kind: FileStatusKind) -> FileStatus {
        FileStatus {
            path: std::path::PathBuf::from(path),
            kind,
            conflict: None,
        }
    }

    /// Draw the details pane with one dirty linked worktree, optionally selected.
    /// Counts follow the file lists, the way a completed scan reports them.
    fn draw_worktree(
        cx: &mut gpui::TestAppContext,
        repo_id: RepoId,
        staged: Vec<FileStatus>,
        unstaged: Vec<FileStatus>,
        selected: bool,
    ) -> &mut gpui::VisualTestContext {
        let summary = WorktreeDirtySummary {
            path: std::path::PathBuf::from("/tmp/linked-worktree"),
            head: Some(CommitId(sha(0).into())),
            branch: Some("side".into()),
            detached: false,
            added: unstaged.len(),
            modified: staged.len(),
            deleted: 0,
            staged,
            unstaged,
            line_stats: Default::default(),
        };
        draw_worktree_summary(cx, repo_id, summary, selected)
    }

    /// The same, for summaries the counts-and-files relationship does not hold
    /// for -- a scan that reported counts but has not yet carried the files.
    fn draw_worktree_summary(
        cx: &mut gpui::TestAppContext,
        repo_id: RepoId,
        summary: WorktreeDirtySummary,
        selected: bool,
    ) -> &mut gpui::VisualTestContext {
        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            super::super::super::GitCometView::new(store, events, None, window, cx)
        });

        let worktree_path = summary.path.clone();
        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                let mut repo = opening_repo_state(repo_id, Path::new("/tmp/repo-worktree"));
                repo.open = Loadable::Ready(());
                repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
                repo.head_branch = Loadable::Ready("main".into());
                repo.status = Loadable::Ready(gitcomet_core::domain::RepoStatus::default().into());
                repo.log = Loadable::Ready(Arc::new(gitcomet_core::domain::LogPage {
                    commits: (0..2).map(log_commit).collect(),
                    next_cursor: None,
                }));
                repo.log_rev = 1;
                repo.worktree_dirty = Loadable::Ready(Arc::new(vec![summary.clone()]));
                if selected {
                    repo.history_state.worktree_selection = Some(worktree_path.clone());
                }

                let next_state = app_state_with_repo(repo, repo_id);
                this.store
                    .replace_snapshot_for_test(Arc::clone(&next_state));
                push_test_state(this, next_state, cx);
            });
        });

        cx.update(|window, app| {
            let _ = window.draw(app);
        });
        cx
    }

    /// A linked worktree's rows carry the edit its scan computed, which the
    /// Edits sort orders by, not just the counts.
    #[gpui::test]
    fn worktree_file_rows_keep_their_edit(cx: &mut gpui::TestAppContext) {
        let repo_id = RepoId(98);
        let mut signed = gitcomet_core::edit_signature::EditSignatureBuilder::default();
        let additions = signed.added_lines(b"fn added() {}\n");
        let stats = gitcomet_core::domain::LineStats {
            additions: Some(additions),
            deletions: Some(0),
            edit: signed.finish(),
        };
        let mut line_stats = gitcomet_core::domain::UncommittedLineStats::default();
        line_stats
            .unstaged
            .insert(std::path::PathBuf::from("a.rs"), stats);
        let summary = WorktreeDirtySummary {
            path: std::path::PathBuf::from("/tmp/linked-worktree-edits"),
            head: Some(CommitId(sha(0).into())),
            branch: Some("side".into()),
            detached: false,
            added: 0,
            modified: 1,
            deleted: 0,
            staged: Vec::new(),
            unstaged: vec![file("a.rs", FileStatusKind::Modified)],
            line_stats,
        };
        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            super::super::super::GitCometView::new(store, events, None, window, cx)
        });

        let edit = cx.update(|_window, app| {
            view.read(app)
                .details_pane
                .read(app)
                .cached_worktree_file_inputs(repo_id, 0, &summary)
                .files[0]
                .line_stats
                .edit
        });

        assert!(stats.edit.is_some());
        assert_eq!(edit, stats.edit);
    }

    /// `selected_ix` indexes the entry list the reducer re-derives from the
    /// scan, so it must stay a source index no matter how the rows are sorted
    /// or grouped. Passing the display row instead opens a different file, and
    /// the next scan "corrects" it to a third one.
    #[gpui::test]
    fn worktree_file_click_sends_a_source_index_under_a_reversed_sort(
        cx: &mut gpui::TestAppContext,
    ) {
        let repo_id = RepoId(97);
        let summary = WorktreeDirtySummary {
            path: std::path::PathBuf::from("/tmp/linked-worktree"),
            head: Some(CommitId(sha(0).into())),
            branch: Some("side".into()),
            detached: false,
            added: 0,
            modified: 3,
            deleted: 0,
            staged: Vec::new(),
            unstaged: vec![
                file("a.rs", FileStatusKind::Modified),
                file("b.rs", FileStatusKind::Modified),
                file("c.rs", FileStatusKind::Modified),
            ],
            line_stats: Default::default(),
        };

        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            super::super::super::GitCometView::new(store, events, None, window, cx)
        });
        let worktree_path = summary.path.clone();
        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                let mut repo = opening_repo_state(repo_id, Path::new("/tmp/repo-worktree-sort"));
                repo.open = Loadable::Ready(());
                repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
                repo.head_branch = Loadable::Ready("main".into());
                repo.status = Loadable::Ready(gitcomet_core::domain::RepoStatus::default().into());
                repo.worktree_dirty = Loadable::Ready(Arc::new(vec![summary.clone()]));
                repo.history_state.worktree_selection = Some(worktree_path.clone());
                let next_state = app_state_with_repo(repo, repo_id);
                this.store
                    .replace_snapshot_for_test(Arc::clone(&next_state));
                push_test_state(this, next_state, cx);
            });
        });
        cx.update(|window, app| {
            let _ = window.draw(app);
        });

        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                this.details_pane.update(cx, |pane, cx| {
                    pane.set_file_list_sort(
                        crate::view::rows::FileListId::WorktreeFiles,
                        crate::view::rows::CommitFileSort::PathDescending,
                        cx,
                    );
                });
            });
        });
        cx.update(|window, app| {
            let _ = window.draw(app);
        });

        // Display order is c, b, a — so row 0 must resolve to source index 2.
        let expected = cx.update(|_window, app| {
            let pane = view.read(app).details_pane.read(app);
            let inputs = pane
                .cached_worktree_file_inputs(repo_id, 0, &summary)
                .entries
                .clone();
            let projection = pane.cached_worktree_file_projection(
                repo_id,
                0,
                &worktree_path,
                &pane.cached_worktree_file_inputs(repo_id, 0, &summary).files,
            );
            let source_ix = projection.source_indices[0];
            (source_ix, inputs[source_ix].path.clone())
        });
        assert_eq!(
            expected.1,
            std::path::PathBuf::from("c.rs"),
            "the reversed sort puts c.rs first"
        );
        assert_eq!(expected.0, 2, "and c.rs is still source index 2");
    }

    /// Three modified files, a reversed sort, and an inline diff open on one of
    /// them. `selected_ix` is a source index, so stepping to the next *drawn*
    /// file is not `selected_ix + 1`.
    fn draw_sorted_worktree_inline_diff(
        cx: &mut gpui::TestAppContext,
        repo_id: RepoId,
        selected_ix: usize,
        layout: crate::view::FileListLayout,
    ) -> (
        gpui::Entity<super::super::super::GitCometView>,
        &mut gpui::VisualTestContext,
    ) {
        let summary = WorktreeDirtySummary {
            path: std::path::PathBuf::from("/tmp/linked-worktree"),
            head: Some(CommitId(sha(0).into())),
            branch: Some("side".into()),
            detached: false,
            added: 0,
            modified: 3,
            deleted: 0,
            staged: Vec::new(),
            unstaged: vec![
                file("a.rs", FileStatusKind::Modified),
                file("b.rs", FileStatusKind::Modified),
                file("c.rs", FileStatusKind::Modified),
            ],
            line_stats: Default::default(),
        };

        let (store, events) = AppStore::new_test(Arc::new(TestBackend));
        let (view, cx) = cx.add_window_view(|window, cx| {
            super::super::super::GitCometView::new(store, events, None, window, cx)
        });
        let worktree_path = summary.path.clone();
        let entries: Arc<[_]> =
            gitcomet_state::model::worktree_inline_diff_entries(&summary).into();
        let target = entries[selected_ix].target.clone();
        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                let mut repo = opening_repo_state(repo_id, Path::new("/tmp/repo-worktree-nav"));
                repo.open = Loadable::Ready(());
                repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
                repo.head_branch = Loadable::Ready("main".into());
                repo.status = Loadable::Ready(gitcomet_core::domain::RepoStatus::default().into());
                repo.worktree_dirty = Loadable::Ready(Arc::new(vec![summary.clone()]));
                repo.history_state.worktree_selection = Some(worktree_path.clone());
                repo.diff_state.inline_submodule_diff =
                    Some(gitcomet_state::model::InlineSubmoduleDiffState {
                        origin: gitcomet_state::model::ForeignDiffOrigin::Worktree {
                            branch: Some("side".into()),
                            detached: false,
                        },
                        submodule_repo_path: worktree_path.clone(),
                        parent_submodule_path: worktree_path.clone(),
                        entries: Arc::clone(&entries),
                        selected_ix,
                        target,
                        rev: 1,
                        diff_rev: 1,
                        diff: Loadable::NotLoaded,
                        diff_file_rev: 1,
                        diff_file: Loadable::NotLoaded,
                        diff_file_image: Loadable::NotLoaded,
                    });
                let next_state = app_state_with_repo(repo, repo_id);
                this.store
                    .replace_snapshot_for_test(Arc::clone(&next_state));
                push_test_state(this, next_state, cx);
            });
        });
        cx.update(|window, app| {
            let _ = window.draw(app);
        });

        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                this.details_pane.update(cx, |pane, cx| {
                    pane.set_file_list_sort(
                        crate::view::rows::FileListId::WorktreeFiles,
                        crate::view::rows::CommitFileSort::PathDescending,
                        cx,
                    );
                    pane.set_file_list_layout(layout, cx);
                });
            });
        });
        cx.update(|window, app| {
            let _ = window.draw(app);
        });

        (view, cx)
    }

    fn navigate_worktree_inline_diff(
        cx: &mut gpui::VisualTestContext,
        view: &gpui::Entity<super::super::super::GitCometView>,
        repo_id: RepoId,
        direction: i8,
    ) -> bool {
        cx.update(|window, app| {
            let diff_renderer = view.read(app).diff_renderer.clone();
            diff_renderer.update(app, |pane, cx| {
                pane.try_select_adjacent_diff_file(repo_id, direction, window, cx)
            })
        })
    }

    /// The path the store settled on, once its worker has reduced the dispatch.
    fn selected_worktree_inline_path(
        cx: &mut gpui::VisualTestContext,
        view: &gpui::Entity<super::super::super::GitCometView>,
        repo_id: RepoId,
    ) -> Option<std::path::PathBuf> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let selected = cx.update(|_window, app| {
                let snapshot = view.read(app).store.snapshot();
                let repo = snapshot.repos.iter().find(|repo| repo.id == repo_id)?;
                let inline = repo.diff_state.inline_submodule_diff.as_ref()?;
                Some(inline.entries[inline.selected_ix].path.clone())
            });
            match &selected {
                Some(path) if path != std::path::Path::new("c.rs") => return selected,
                _ if std::time::Instant::now() >= deadline => return selected,
                _ => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
    }

    /// Rows draw c, b, a under a reversed sort, so next-file from c.rs is b.rs.
    /// Walking source order instead either dead-ends or opens a file the user
    /// never saw next to the one on screen.
    #[gpui::test]
    fn worktree_file_navigation_follows_the_sorted_order(cx: &mut gpui::TestAppContext) {
        let repo_id = RepoId(98);
        // c.rs is source index 2 and the first drawn row.
        let (view, cx) =
            draw_sorted_worktree_inline_diff(cx, repo_id, 2, crate::view::FileListLayout::Flat);

        assert_eq!(drawn_file_arrows(cx, &view), Some((false, true)));
        assert_eq!(
            diff_bar_position(cx, &view).as_deref(),
            Some("1 of 3 files")
        );
        assert!(
            navigate_worktree_inline_diff(cx, &view, repo_id, 1),
            "next-file from the first drawn row should move"
        );
        assert_eq!(
            selected_worktree_inline_path(cx, &view, repo_id),
            Some(std::path::PathBuf::from("b.rs")),
            "next-file must open the row drawn below, not the next source index"
        );
    }

    /// And the last drawn row has no next file, even though its source index does.
    #[gpui::test]
    fn worktree_file_navigation_stops_at_the_last_sorted_row(cx: &mut gpui::TestAppContext) {
        let repo_id = RepoId(99);
        // a.rs is source index 0 and the last drawn row.
        let (view, cx) =
            draw_sorted_worktree_inline_diff(cx, repo_id, 0, crate::view::FileListLayout::Flat);

        assert_eq!(drawn_file_arrows(cx, &view), Some((true, false)));
        assert_eq!(
            diff_bar_position(cx, &view).as_deref(),
            Some("3 of 3 files")
        );
        assert!(
            !navigate_worktree_inline_diff(cx, &view, repo_id, 1),
            "next-file from the last drawn row must not jump back up the list"
        );
    }

    /// Tree layout groups the files under folder rows, so drawn order comes from
    /// the plan rather than the projection. Files at the root of a reversed tree
    /// still draw c, b, a.
    #[gpui::test]
    fn worktree_file_navigation_follows_tree_order(cx: &mut gpui::TestAppContext) {
        let repo_id = RepoId(100);
        let (view, cx) =
            draw_sorted_worktree_inline_diff(cx, repo_id, 2, crate::view::FileListLayout::Tree);

        assert_eq!(drawn_file_arrows(cx, &view), Some((false, true)));
        assert!(
            navigate_worktree_inline_diff(cx, &view, repo_id, 1),
            "next-file from the first drawn row should move in tree layout too"
        );
        assert_eq!(
            selected_worktree_inline_path(cx, &view, repo_id),
            Some(std::path::PathBuf::from("b.rs")),
            "tree order must drive next-file, not the entry order"
        );
    }

    #[gpui::test]
    fn worktree_projection_changes_refresh_inline_navigation(cx: &mut gpui::TestAppContext) {
        let (view, cx) =
            draw_sorted_worktree_inline_diff(cx, RepoId(101), 2, crate::view::FileListLayout::Flat);
        draw_and_drain_test_window(cx);
        assert_eq!(drawn_file_arrows(cx, &view), Some((false, true)));
        cx.update(|_window, app| {
            view.read(app).details_pane.clone().update(app, |pane, cx| {
                pane.set_file_list_sort(
                    crate::view::rows::FileListId::WorktreeFiles,
                    crate::view::rows::CommitFileSort::PathAscending,
                    cx,
                );
            });
        });
        draw_and_drain_test_window(cx);
        assert_eq!(drawn_file_arrows(cx, &view), Some((true, false)));
        for (filter, has_previous) in [
            (crate::view::rows::CommitFileFilter::Added, false),
            (crate::view::rows::CommitFileFilter::All, true),
        ] {
            cx.update(|_window, app| {
                view.read(app).details_pane.clone().update(app, |pane, cx| {
                    pane.set_file_list_filter(
                        crate::view::rows::FileListId::WorktreeFiles,
                        filter,
                        cx,
                    );
                });
            });
            draw_and_drain_test_window(cx);
            assert_eq!(
                drawn_file_arrows(cx, &view).is_some_and(|(previous, _)| previous),
                has_previous
            );
        }
    }

    #[gpui::test]
    fn worktree_filters_activate_on_key_release_like_other_controls(cx: &mut gpui::TestAppContext) {
        use crate::view::rows::{CommitFileFilter, FileListId};
        let cx = draw_worktree(
            cx,
            RepoId(103),
            vec![file("gone.txt", FileStatusKind::Deleted)],
            vec![file("edited.rs", FileStatusKind::Modified)],
            true,
        );
        let view = cx.update(|window, _| {
            window
                .root::<crate::view::GitCometView>()
                .flatten()
                .unwrap()
        });
        for key in ["enter", "space"] {
            // Focus the filter with a click, then change selection without
            // changing focus so that its keyboard action is observable.
            let position = cx
                .debug_bounds("worktree_file_filter_tab_1")
                .unwrap()
                .center();
            cx.simulate_click(position, gpui::Modifiers::default());
            cx.update(|_, app| {
                view.read(app).details_pane.clone().update(app, |pane, cx| {
                    pane.set_file_list_filter(FileListId::WorktreeFiles, CommitFileFilter::All, cx);
                });
            });
            draw_and_drain_test_window(cx);
            cx.simulate_keystrokes(key);
            cx.update(|_, app| {
                assert_eq!(
                    view.read(app)
                        .details_pane
                        .read(app)
                        .file_list_filter_for(FileListId::WorktreeFiles),
                    CommitFileFilter::All,
                    "holding the key must not activate the filter",
                );
            });
            cx.update(|window, app| {
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                        keystroke: gpui::Keystroke::parse(key).unwrap(),
                    }),
                    app,
                );
            });
            draw_and_drain_test_window(cx);
            cx.update(|_, app| {
                assert_eq!(
                    view.read(app)
                        .details_pane
                        .read(app)
                        .file_list_filter_for(FileListId::WorktreeFiles),
                    CommitFileFilter::Modified,
                );
            });
        }
    }

    #[gpui::test]
    fn worktree_filters_fit_the_measured_width(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree(
            cx,
            RepoId(102),
            vec![file("gone.txt", FileStatusKind::Deleted)],
            vec![file("edited.rs", FileStatusKind::Modified)],
            true,
        );
        cx.update(|window, app| {
            let view = window
                .root::<crate::view::GitCometView>()
                .flatten()
                .expect("root view");
            view.update(app, |view, cx| {
                view.details_width = px(300.0);
                view.details_render_width = px(300.0);
                cx.notify();
            });
        });
        // The first frame measures the new viewport; the next uses its width.
        for _ in 0..2 {
            cx.update(|window, app| {
                window.refresh();
                let _ = window.draw(app);
            });
            cx.run_until_parked();
        }
        let tabs = cx.debug_bounds("worktree_file_filter_tabs").unwrap();
        assert!(
            tabs.size.width <= px(300.0),
            "test must render a narrow pane"
        );
        let last = cx.debug_bounds("worktree_file_filter_tab_4").unwrap();
        assert!(
            last.right() <= tabs.right(),
            "last filter must fit: {last:?} in {tabs:?}"
        );
    }

    #[gpui::test]
    fn a_selected_worktree_row_takes_over_the_details_pane(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree(
            cx,
            RepoId(90),
            vec![file("gone.txt", FileStatusKind::Deleted)],
            vec![file("edited.rs", FileStatusKind::Modified)],
            true,
        );

        assert!(
            cx.debug_bounds("worktree_uncommitted_body").is_some(),
            "a selected worktree row should render its own view"
        );
        assert!(
            cx.debug_bounds("worktree_file_90_0").is_some(),
            "the worktree's first changed file should render"
        );
        assert!(
            cx.debug_bounds("worktree_file_90_1").is_some(),
            "both staged and unstaged files belong in the list"
        );
        assert!(
            cx.debug_bounds("worktree_files_loading").is_none(),
            "a worktree whose files have arrived must not read as loading"
        );
        assert!(
            cx.debug_bounds("worktree_uncommitted_open").is_some(),
            "the panel should offer to open the worktree it is showing"
        );
    }

    /// Untracked files are the common case in a worktree list and the one the
    /// shared commit-file table did not expect, so they get their own row here.
    #[gpui::test]
    fn untracked_files_get_rows_like_any_other(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree(
            cx,
            RepoId(93),
            Vec::new(),
            vec![
                file("new_one.rs", FileStatusKind::Untracked),
                file("new_two.rs", FileStatusKind::Untracked),
            ],
            true,
        );

        assert!(cx.debug_bounds("worktree_file_93_0").is_some());
        assert!(cx.debug_bounds("worktree_file_93_1").is_some());
        assert!(cx.debug_bounds("worktree_files_loading").is_none());
    }

    /// Without a selection the pane stays on this tab's own content, however
    /// dirty the other worktrees are.
    #[gpui::test]
    fn an_unselected_worktree_leaves_the_pane_alone(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree(
            cx,
            RepoId(91),
            Vec::new(),
            vec![file("edited.rs", FileStatusKind::Modified)],
            false,
        );

        assert!(
            cx.debug_bounds("worktree_uncommitted_body").is_none(),
            "the worktree view must not appear until its row is selected"
        );
    }

    /// Only the selected worktree's file lists are carried in state, so between
    /// selecting a row and its scan landing the summary has counts but no files.
    /// That must read as "loading", not as an empty worktree -- the header right
    /// above it is counting changes the list would be claiming do not exist.
    #[gpui::test]
    fn a_worktree_whose_files_have_not_arrived_reads_as_loading(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree_summary(
            cx,
            RepoId(94),
            WorktreeDirtySummary {
                path: std::path::PathBuf::from("/tmp/linked-worktree"),
                head: Some(CommitId(sha(0).into())),
                branch: Some("side".into()),
                detached: false,
                added: 2,
                modified: 1,
                deleted: 0,
                staged: Vec::new(),
                unstaged: Vec::new(),
                line_stats: Default::default(),
            },
            true,
        );

        assert!(
            cx.debug_bounds("worktree_uncommitted_body").is_some(),
            "the worktree view still owns the pane while its files load"
        );
        assert!(
            cx.debug_bounds("worktree_files_loading").is_some(),
            "counts without files must read as loading"
        );
        assert!(
            cx.debug_bounds("worktree_file_94_0").is_none(),
            "no rows until the files arrive"
        );
    }

    /// A worktree with no files at all is not a state the scan can produce -- it
    /// only reports worktrees `is_dirty` holds for -- but the pane must still be
    /// the worktree's own rather than falling through to the commit views.
    #[gpui::test]
    fn a_worktree_with_no_files_still_owns_the_pane(cx: &mut gpui::TestAppContext) {
        let cx = draw_worktree(cx, RepoId(92), Vec::new(), Vec::new(), true);

        assert!(cx.debug_bounds("worktree_uncommitted_body").is_some());
    }
}

#[gpui::test]
fn range_filters_fit_the_measured_width(cx: &mut gpui::TestAppContext) {
    let cx = draw_comparison(cx, RepoId(103), 2, 0, Files::Loaded(3));
    cx.update(|window, app| {
        let view = window
            .root::<crate::view::GitCometView>()
            .flatten()
            .expect("root view");
        view.update(app, |view, cx| {
            view.details_width = px(300.0);
            view.details_render_width = px(300.0);
            cx.notify();
        });
    });
    // The first frame measures the new viewport; the next uses its width.
    for _ in 0..2 {
        cx.update(|window, app| {
            window.refresh();
            let _ = window.draw(app);
        });
        cx.run_until_parked();
    }
    let tabs = cx.debug_bounds("range_file_filter_tabs").unwrap();
    assert!(
        tabs.size.width <= px(300.0),
        "test must render a narrow pane"
    );
    let last = cx.debug_bounds("range_file_filter_tab_4").unwrap();
    assert!(
        last.right() <= tabs.right(),
        "last filter must fit: {last:?} in {tabs:?}"
    );
}

fn right_click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} should render"))
        .center();
    cx.simulate_mouse_down(center, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.simulate_mouse_up(center, gpui::MouseButton::Right, gpui::Modifiers::default());
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
}

fn open_popover(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::GitCometView>,
) -> Option<PopoverKind> {
    cx.update(|_window, app| {
        view.read(app)
            .popover_host
            .read(app)
            .popover_kind_for_tests()
    })
}

fn entry_labels(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::GitCometView>,
    kind: PopoverKind,
) -> Vec<String> {
    cx.update(|_window, app| {
        view.update(app, |this, cx| {
            this.popover_host.update(cx, |host, cx| {
                host.context_menu_model(&kind, cx)
                    .expect("a context menu model")
                    .entry_labels()
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            })
        })
    })
}

/// Comparison rows get the commit-details file menu, anchored to the row.
#[gpui::test]
fn right_clicking_a_comparison_file_opens_its_file_menu(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(120);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(3));

    right_click(cx, "range_file_120_1");

    assert_eq!(
        open_popover(cx, &view),
        Some(PopoverKind::CommitRangeFileMenu {
            repo_id,
            from_commit_id: CommitId(sha(1).into()),
            to_commit_id: Some(CommitId(sha(0).into())),
            path: std::path::PathBuf::from("src/file_1.rs"),
        })
    );
}

/// "Apply change" replays the comparison's diff, so it is offered only when
/// both ends are commits; a comparison to the working tree is already applied.
/// No menu offers "Open diff" any more: a row click opens it.
#[gpui::test]
fn comparison_file_menu_offers_apply_change_only_between_commits(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(121);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(1));
    let menu = |to: Option<CommitId>| PopoverKind::CommitRangeFileMenu {
        repo_id,
        from_commit_id: CommitId(sha(1).into()),
        to_commit_id: to,
        path: std::path::PathBuf::from("src/file_0.rs"),
    };

    let between_commits = entry_labels(cx, &view, menu(Some(CommitId(sha(0).into()))));
    assert!(
        between_commits.iter().any(|label| label == "Apply change"),
        "{between_commits:?}"
    );
    assert!(
        !between_commits.iter().any(|label| label == "Open diff"),
        "{between_commits:?}"
    );

    let to_worktree = entry_labels(cx, &view, menu(None));
    assert!(
        !to_worktree.iter().any(|label| label == "Apply change"),
        "{to_worktree:?}"
    );
    assert!(to_worktree.iter().any(|label| label == "Open file"));
}

fn click_with(
    cx: &mut gpui::VisualTestContext,
    selector: &'static str,
    modifiers: gpui::Modifiers,
) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} should render"))
        .center();
    cx.simulate_mouse_move(center, None, modifiers);
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, modifiers);
    cx.simulate_mouse_up(center, gpui::MouseButton::Left, modifiers);
    cx.update(|window, app| {
        let _ = window.draw(app);
    });
}

fn range_selection(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::GitCometView>,
    repo_id: RepoId,
) -> Vec<String> {
    cx.update(|_window, app| {
        view.read(app)
            .details_pane
            .read(app)
            .commit_list_selected_paths(repo_id, crate::view::rows::FileListId::RangeFiles)
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    })
}

fn previewed_diff(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<super::super::GitCometView>,
) -> Option<DiffTarget> {
    cx.run_until_parked();
    cx.update(|_window, app| {
        view.read(app)
            .details_pane
            .read(app)
            .active_repo()
            .and_then(|repo| repo.diff_state.diff_target.clone())
    })
}

fn ctrl() -> gpui::Modifiers {
    gpui::Modifiers {
        control: true,
        ..Default::default()
    }
}

fn shift() -> gpui::Modifiers {
    gpui::Modifiers {
        shift: true,
        ..Default::default()
    }
}

/// Ctrl/Cmd-click toggles rows into the selection and Shift-click spans
/// from the anchor; neither opens a diff.
#[gpui::test]
fn comparison_rows_multi_select_with_ctrl_and_shift(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(122);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(5));

    click_with(cx, "range_file_122_1", gpui::Modifiers::default());
    let previewed = previewed_diff(cx, &view);
    assert_eq!(range_selection(cx, &view, repo_id), ["src/file_1.rs"]);

    click_with(cx, "range_file_122_3", ctrl());
    assert_eq!(
        range_selection(cx, &view, repo_id),
        ["src/file_1.rs", "src/file_3.rs"]
    );
    assert_eq!(
        previewed_diff(cx, &view),
        previewed,
        "Ctrl-click opens no diff"
    );

    click_with(cx, "range_file_122_3", ctrl());
    assert_eq!(range_selection(cx, &view, repo_id), ["src/file_1.rs"]);

    // The anchor stays on the last Ctrl-clicked row, as in the status lists.
    click_with(cx, "range_file_122_4", shift());
    assert_eq!(
        range_selection(cx, &view, repo_id),
        ["src/file_3.rs", "src/file_4.rs"]
    );
    click_with(cx, "range_file_122_1", ctrl());
    click_with(cx, "range_file_122_4", shift());
    assert_eq!(
        range_selection(cx, &view, repo_id),
        [
            "src/file_1.rs",
            "src/file_2.rs",
            "src/file_3.rs",
            "src/file_4.rs"
        ]
    );
    assert_eq!(
        previewed_diff(cx, &view),
        previewed,
        "Shift-click opens no diff"
    );

    click_with(cx, "range_file_122_0", gpui::Modifiers::default());
    assert_eq!(range_selection(cx, &view, repo_id), ["src/file_0.rs"]);
}

/// A right-click inside the selection offers its files; outside it, only the
/// clicked file.
#[gpui::test]
fn comparison_file_menu_applies_the_selection_it_was_opened_in(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(123);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(4));
    click_with(cx, "range_file_123_0", gpui::Modifiers::default());
    click_with(cx, "range_file_123_2", ctrl());
    let menu = |path: &str| PopoverKind::CommitRangeFileMenu {
        repo_id,
        from_commit_id: CommitId(sha(1).into()),
        to_commit_id: Some(CommitId(sha(0).into())),
        path: std::path::PathBuf::from(path),
    };

    let inside = entry_labels(cx, &view, menu("src/file_2.rs"));
    assert!(
        inside.iter().any(|label| label == "Apply changes (2)"),
        "{inside:?}"
    );
    let outside = entry_labels(cx, &view, menu("src/file_3.rs"));
    assert!(
        outside.iter().any(|label| label == "Apply change"),
        "{outside:?}"
    );

    right_click(cx, "range_file_123_2");
    assert_eq!(
        range_selection(cx, &view, repo_id),
        ["src/file_0.rs", "src/file_2.rs"],
        "a right-click keeps the selection"
    );
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.popover_host.update(cx, |host, cx| {
                host.context_menu_activate_action(
                    ContextMenuAction::ApplyFileChange {
                        repo_id,
                        target: gitcomet_core::domain::ApplyChangeTarget::range(
                            CommitId(sha(1).into()),
                            CommitId(sha(0).into()),
                            vec![
                                std::path::PathBuf::from("src/file_0.rs"),
                                std::path::PathBuf::from("src/file_2.rs"),
                            ],
                        ),
                    },
                    window,
                    cx,
                );
            });
        });
    });
    assert!(matches!(
        open_popover(cx, &view),
        Some(PopoverKind::ApplyFileChangeConfirm { target, .. }) if target.paths.len() == 2
    ));
}

/// A comparison tree's folder menu applies the folder's files from the range.
#[gpui::test]
fn comparison_folder_menu_applies_the_range_to_its_files(cx: &mut gpui::TestAppContext) {
    let repo_id = RepoId(124);
    let (view, cx) = draw_comparison_view(cx, repo_id, 2, 0, Files::Loaded(3));
    cx.update(|_window, app| {
        view.update(app, |this, cx| {
            this.details_pane.update(cx, |pane, cx| {
                pane.toggle_file_list_layout(
                    repo_id,
                    crate::view::rows::FileListId::RangeFiles,
                    cx,
                );
            });
        });
    });
    cx.update(|window, app| {
        window.refresh();
        let _ = window.draw(app);
    });

    right_click(cx, "range_file_dir_124_0");

    let kind = open_popover(cx, &view).expect("the folder menu opens");
    assert!(
        matches!(
            &kind,
            PopoverKind::FileListFolderMenu {
                list: crate::view::rows::FileListId::RangeFiles,
                apply_source: Some(gitcomet_core::domain::ApplyChangeSource::Range { from, to }),
                ..
            } if from.as_ref() == sha(1) && to.as_ref() == sha(0)
        ),
        "{kind:?}"
    );
    let labels = entry_labels(cx, &view, kind);
    assert!(
        labels.iter().any(|label| label == "Apply changes (3)"),
        "{labels:?}"
    );
}

#[gpui::test]
fn incremental_review_only_shows_marks_for_resolved_commit_files(cx: &mut gpui::TestAppContext) {
    use gitcomet_core::domain::{FileMode, ObjectHash};
    let (view, cx) = draw_comparison_view(cx, RepoId(971), 3, 0, Files::Loaded(2));
    assert!(
        cx.debug_bounds("range_review_all").is_none(),
        "missing object ids must not be markable"
    );
    cx.update(|_, app| {
        view.update(app, |this, cx| {
            let mut state = (*this.store.snapshot()).clone();
            let history = &mut state.repos[0].history_state;
            let Loadable::Ready(files) = &mut history.range_files else {
                panic!()
            };
            for f in Arc::make_mut(files) {
                f.old_mode = Some(FileMode::Regular);
                f.new_mode = Some(FileMode::Regular);
                f.old_id = Some(ObjectHash(sha(11).into()));
                f.new_id = Some(ObjectHash(sha(12).into()));
            }
            history.range_files_rev += 1;
            let state = Arc::new(state);
            this.store.replace_snapshot_for_test(state.clone());
            push_test_state(this, state, cx);
        })
    });
    crate::test_support::refresh_and_draw(cx);
    let filter = cx
        .debug_bounds("range_review_changed")
        .expect("review filters");
    assert!(cx.debug_bounds("range_review_file_0").is_some());
    cx.simulate_click(filter.center(), gpui::Modifiers::default());
    crate::test_support::refresh_and_draw(cx);
    assert!(cx.debug_bounds("range_review_no_matches").is_some());
    assert!(cx.debug_bounds("range_review_file_0").is_none());
    let all = cx.debug_bounds("range_review_all").unwrap();
    cx.simulate_click(all.center(), gpui::Modifiers::default());
    crate::test_support::refresh_and_draw(cx);
    let mark = cx.debug_bounds("range_review_file_0").unwrap();
    cx.simulate_click(mark.center(), gpui::Modifiers::default());
    let store = cx.update(|_, app| view.read(app).store.clone());
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let state = store.snapshot();
        let repo = &state.repos[0];
        if repo
            .shared_preferences
            .as_ref()
            .is_some_and(|p| p.preferences.reviewed_files.len() == 1)
        {
            assert!(
                repo.diff_state.diff_target.is_none(),
                "marking must not open a diff"
            );
            break;
        }
        assert!(std::time::Instant::now() < limit, "review was not saved");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[gpui::test]
fn incremental_review_opens_exact_blobs_and_keeps_mark_until_explicitly_changed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_support::{git, refresh_and_draw};
    use gitcomet_core::domain::{DiffTarget, FileMode, ObjectHash};
    use gitcomet_core::services::GitBackend;
    use gitcomet_state::model::{
        RepositoryKey, RepositoryPreferencesSnapshot, SharedRepositoryPreferences,
    };
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let blob = |contents| {
        std::fs::write(dir.path().join("text"), contents).unwrap();
        String::from_utf8(git(dir.path(), &["hash-object", "-w", "text"]))
            .unwrap()
            .trim()
            .to_owned()
    };
    let old = blob("reviewed\n");
    let new = blob("current\n");
    let id = RepoId(973);
    let (view, cx) = draw_comparison_view(cx, id, 3, 0, Files::Loaded(2));
    let backend = gitcomet_git_gix::GixBackend.open(dir.path()).unwrap();
    cx.update(|_, app| view.read(app).store.insert_repo_for_test(id, backend));
    let update = |cx: &mut gpui::VisualTestContext, previous: &str, path: &str, revision| {
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                let mut state = this.store.snapshot();
                let repo = &mut Arc::make_mut(&mut state).repos[0];
                let history = &mut repo.history_state;
                let Loadable::Ready(files) = &mut history.range_files else {
                    panic!()
                };
                let f = &mut Arc::make_mut(files)[0];
                f.old_mode = Some(FileMode::Regular);
                f.new_mode = Some(FileMode::Regular);
                f.old_id = Some(ObjectHash(sha(4).into()));
                f.new_id = Some(ObjectHash(new.clone().into()));
                history.range_files_rev = revision;
                repo.shared_preferences = Some(RepositoryPreferencesSnapshot {
                    key: RepositoryKey::Worktree(repo.spec.workdir.clone()),
                    revision,
                    preferences: Arc::new(SharedRepositoryPreferences {
                        reviewed_files: vec![(
                            format!("v1:{}:usrc/file_0.rs", sha(2)),
                            format!("m:f{}:f{previous}", sha(4)),
                        )],
                        ..Default::default()
                    }),
                });
                repo.diff_state.diff_target = Some(DiffTarget::commit_range(
                    log_commit(2).id,
                    Some(log_commit(0).id),
                    Some(path.into()),
                ));
                this.store.replace_snapshot_for_test(state.clone());
                push_test_state(this, state, cx);
            })
        });
        refresh_and_draw(cx);
    };
    let click = |cx: &mut gpui::VisualTestContext, button: &'static str| {
        let bounds = cx
            .debug_bounds(button)
            .unwrap_or_else(|| panic!("{button}"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        refresh_and_draw(cx);
    };
    update(cx, &old, "src/file_0.rs", 1);
    click(cx, "review_since");
    if cx.debug_bounds("review_snapshot").is_none() {
        let open = cx.update(|_, app| view.read(app).review_preview.is_some());
        let fallback = cx.debug_bounds("review_fallback").is_some();
        let loading = cx.debug_bounds("review_loading").is_some();
        panic!(
            "expected the saved blob comparison, open={open} loading={loading} fallback={fallback}"
        );
    }
    click(cx, "review_full");
    assert!(cx.debug_bounds("review_snapshot").is_none());
    assert!(cx.debug_bounds("review_since").is_some());
    update(cx, &sha(9), "src/file_0.rs", 2);
    click(cx, "review_since");
    assert!(cx.debug_bounds("review_fallback").is_some());
    update(cx, &old, "src/file_1.rs", 3);
    assert!(cx.debug_bounds("review_full").is_none());
    assert!(cx.debug_bounds("review_since").is_none());
    update(cx, "bad", "src/file_0.rs", 4);
    assert!(cx.debug_bounds("review_incompatible").is_some());
}

#[gpui::test]
fn review_comments_edit_selected_file_copy_and_cancel_before_dispatch(
    cx: &mut gpui::TestAppContext,
) {
    use crate::test_support::refresh_and_draw;
    use gitcomet_core::domain::DiffTarget;
    let (view, cx) = draw_comparison_view(cx, RepoId(1151), 3, 0, Files::Loaded(2));
    cx.update(|window, app| {
        window.activate();
        app.clear_key_bindings();
        crate::app::bind_app_keys_for_test(app);
        crate::app::bind_text_input_keys_for_test(app);
    });
    let select = |cx: &mut gpui::VisualTestContext, file: usize, tip| {
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                let mut state = this.store.snapshot();
                let repo = &mut Arc::make_mut(&mut state).repos[0];
                let range = repo.history_state.range_selection.as_mut().unwrap();
                range.to = Some(log_commit(tip).id);
                repo.diff_state.diff_target = Some(DiffTarget::commit_range(
                    range.from.clone(),
                    range.to.clone(),
                    Some(format!("src/file_{file}.rs").into()),
                ));
                this.store.replace_snapshot_for_test(state.clone());
                push_test_state(this, state, cx);
            })
        });
        refresh_and_draw(cx);
    };
    let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let button = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        refresh_and_draw(cx);
    };
    select(cx, 0, 1);
    click(cx, "review_notes");
    click(cx, "review_input");
    cx.simulate_input("first");
    refresh_and_draw(cx);
    click(cx, "review_save");
    let notice = cx.debug_bounds("review_notice").is_some();
    assert!(
        cx.debug_bounds("review_edit_0").is_some(),
        "save failed, notice={notice}"
    );
    select(cx, 1, 1);
    click(cx, "review_notes");
    click(cx, "review_input");
    cx.simulate_input("second");
    refresh_and_draw(cx);
    click(cx, "review_save");
    click(cx, "review_edit_0");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("updated");
    click(cx, "review_save");
    click(cx, "review_preview_request");
    assert!(cx.debug_bounds("review_send").is_none());
    let files_revision = crate::clipboard::files_revision();
    click(cx, "review_copy");
    assert_ne!(
        crate::clipboard::files_revision(),
        files_revision,
        "copying the request must invalidate any earlier file clipboard"
    );
    let copied = cx.update(|_, app| app.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        copied.contains("updated") && copied.contains("second"),
        "{copied}"
    );
    assert!(copied.contains("file_0.rs") && copied.contains("file_1.rs"));
    click(cx, "review_prepare");
    assert!(cx.debug_bounds("review_send").is_some());
    click(cx, "review_back");
    assert!(cx.debug_bounds("review_send").is_none());
    click(cx, "review_back");
    click(cx, "review_delete_0");
    click(cx, "review_preview_request");
    click(cx, "review_copy");
    let copied = cx.update(|_, app| app.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        !copied.contains("updated") && copied.contains("second"),
        "{copied}"
    );
    select(cx, 0, 3);
    assert!(cx.debug_bounds("review_prompt").is_none());
    click(cx, "review_notes");
    assert!(cx.debug_bounds("review_edit_0").is_none());
}
