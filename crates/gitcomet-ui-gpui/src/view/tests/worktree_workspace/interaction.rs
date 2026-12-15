use super::*;
use gitcomet_core::worktree_sync::WorktreeSyncStrategy as Strategy;

fn press(cx: &mut gpui::VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap().with_simulated_ime();
    cx.update(|window, app| {
        let _ = window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            app,
        );
        let _ = window.dispatch_event(
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
            app,
        );
    });
    cx.run_until_parked();
}

fn assert_inside(cx: &mut gpui::VisualTestContext, selector: &'static str, width: f32) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    assert!(
        bounds.size.width > px(0.0)
            && bounds.left() >= px(0.0)
            && bounds.right() <= px(width + 1.0),
        "{selector}: {bounds:?}"
    );
}

#[gpui::test]
fn worktree_sync_recommends_rebase_for_tracked_edits_without_touching_them(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    std::fs::write(linked.join("shared.txt"), b"local edits\n").unwrap();
    let initial = git(&primary, &["show-ref", "--heads"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_strategy_rebase", cx, &view);
    assert!(!shows(cx, "worktree_sync_strategy_merge"));
    let expected = git(&primary, &["rev-parse", "HEAD"]);
    cx.update(|_, app| {
        let (suggested, selected, commits) = view
            .read(app)
            .sidebar_pane
            .read(app)
            .sync_choices_for_test()
            .unwrap();
        assert_eq!((suggested, selected), (Strategy::Rebase, Strategy::Rebase));
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].0, std::str::from_utf8(&expected).unwrap().trim());
    });
    press(cx, "escape");
    assert_eq!(git(&primary, &["show-ref", "--heads"]), initial);
    assert_eq!(
        std::fs::read(linked.join("shared.txt")).unwrap(),
        b"local edits\n"
    );
}

#[gpui::test]
fn worktree_sync_incomplete_commit_list_blocks_confirmation(cx: &mut gpui::TestAppContext) {
    let (_temp, root, primary) = primary_repo();
    git(&primary, &["worktree", "add", "-qb", "topic", "../topic"]);
    let linked = root.join("topic");
    let message = root.join("long-message");
    std::fs::write(&message, vec![b'x'; 1024 * 1024 + 16]).unwrap();
    git(
        &primary,
        &[
            "commit",
            "--allow-empty",
            "-q",
            "-F",
            message.to_str().unwrap(),
        ],
    );
    let original = git(&linked, &["rev-parse", "HEAD"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_commits_error", cx, &view);
    click(cx, "worktree_sync_confirm");
    assert!(shows(cx, "worktree_sync_panel"));
    assert!(shows(cx, "worktree_sync_retry"));
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), original);
}

#[gpui::test]
fn worktree_workspace_keyboard_opens_only_the_filtered_checkout(cx: &mut gpui::TestAppContext) {
    let (_temp, root, primary) = primary_repo();
    git(
        &primary,
        &["worktree", "add", "-qb", "feature/alpha", "../alpha"],
    );
    git(
        &primary,
        &["worktree", "add", "-qb", "feature/beta", "../beta"],
    );
    let (_store, view, cx) = open_repository_window(cx, &primary);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_row_2", cx, &view);
    click(cx, "worktree_workspace_search");
    cx.simulate_input("feature/");
    pump_until(cx, "only two features remain", |cx| {
        !shows(cx, "worktree_workspace_row_0") && shows(cx, "worktree_workspace_row_2")
    });
    for (key, dir) in [
        ("down", "alpha"),
        ("end", "beta"),
        ("up", "alpha"),
        ("down", "beta"),
    ] {
        press(cx, key);
        test_support::redraw(cx);
        cx.update(|window, app| {
            assert_eq!(
                view.read(app)
                    .sidebar_pane
                    .read(app)
                    .focused_workspace_path(window),
                Some(root.join(dir).as_path()),
                "after {key}"
            );
        });
    }
    assert_eq!(
        cx.update(|_, app| view.read(app).active_repo().unwrap().spec.workdir.clone()),
        primary
    );
    press(cx, "enter");
    pump_until(cx, "Enter switches to beta", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .active_repo()
                .is_some_and(|repo| repo.spec.workdir == root.join("beta"))
        })
    });
}

#[gpui::test]
fn worktree_sync_previews_only_incoming_tips_and_keeps_recommendation(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    for i in 1..=9 {
        git(
            &primary,
            &["commit", "--allow-empty", "-qm", &format!("incoming {i}")],
        );
    }
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_strategy_merge", cx, &view);
    assert!(shows(cx, "worktree_sync_recommendation"));
    assert!(shows(cx, "worktree_sync_commit_7"));
    assert!(!shows(cx, "worktree_sync_commit_8"));
    let check = |cx: &mut gpui::VisualTestContext, selected| {
        cx.update(|_, app| {
            let pane = view.read(app).sidebar_pane.read(app);
            let (recommended, actual, commits) = pane.sync_choices_for_test().unwrap();
            assert_eq!((recommended, actual), (Strategy::Merge, selected));
            assert_eq!(commits.len(), 8);
            assert_eq!(commits[0].1, "incoming 9");
            assert_eq!(commits[7].1, "incoming 2");
        });
    };
    check(cx, Strategy::Merge);
    press(cx, "right");
    check(cx, Strategy::Rebase);
    press(cx, "left");
    check(cx, Strategy::Merge);
    press(cx, "escape");
    assert!(!shows(cx, "worktree_sync_panel"));
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn worktree_sync_narrow_and_wide_themes_keep_long_branches_and_actions_in_bounds(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, root, primary) = primary_repo();
    let base = format!("release/{}-main", "integration-".repeat(10));
    let branch = format!("feature/{}-login", "integration-".repeat(10));
    git(&primary, &["branch", "-m", &base]);
    git(&primary, &["worktree", "add", "-qb", &branch, "../topic"]);
    let linked = root.join("topic");
    commit_sync_file(&primary, b"incoming\n");
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    for (width, theme) in [
        (820., AppTheme::gitcomet_dark()),
        (820., AppTheme::gitcomet_light()),
        (1300., AppTheme::gitcomet_dark()),
        (1300., AppTheme::gitcomet_light()),
    ] {
        cx.simulate_resize(gpui::size(px(width), px(780.)));
        cx.update(|_, app| view.update(app, |root, cx| root.set_theme(theme, cx)));
        test_support::redraw(cx);
        for name in [
            "worktree_workspace_row_1",
            "worktree_workspace_detail_branch",
            "worktree_sync_open",
        ] {
            assert_inside(cx, name, width);
        }
        click(cx, "worktree_sync_open");
        wait_for_sync_control("worktree_sync_strategy_ff", cx, &view);
        for name in [
            "worktree_sync_from",
            "worktree_sync_to",
            "worktree_sync_strategy_ff",
            "worktree_sync_confirm",
        ] {
            assert_inside(cx, name, width);
        }
        let confirm = cx.debug_bounds("worktree_sync_confirm").unwrap();
        assert!(confirm.bottom() <= px(780.0));
        assert!(cx.debug_bounds("worktree_sync_cancel").unwrap().right() <= confirm.left());
        press(cx, "escape");
        wait_for_sync_control("worktree_workspace_finish_1", cx, &view);
        let list = cx.debug_bounds("worktree_workspace_list").unwrap();
        let finish = cx.debug_bounds("worktree_workspace_finish_1").unwrap();
        assert!(
            finish.center().y < list.bottom(),
            "{width}: {finish:?} below {list:?}"
        );
        click(cx, "worktree_workspace_finish_1");
        wait_for_sync_control("worktree_finish_direction", cx, &view);
        for name in [
            "worktree_finish_direction",
            "worktree_finish_target_picker",
            "worktree_finish_confirm_go",
        ] {
            assert_inside(cx, name, width);
        }
        let confirm = cx.debug_bounds("worktree_finish_confirm_go").unwrap();
        assert!(
            cx.debug_bounds("worktree_finish_setup_cancel")
                .unwrap()
                .right()
                <= confirm.left()
        );
        assert!(confirm.bottom() <= px(780.0));
        press(cx, "escape");
        wait_for_sync_control("worktree_sync_open", cx, &view);
    }
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn worktree_workspace_finish_plan_previews_added_sources_in_click_order(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, root, primary) = primary_repo();
    for branch in ["aa", "bb"] {
        git(
            &primary,
            &["worktree", "add", "-qb", branch, &format!("../{branch}")],
        );
        let path = root.join(branch);
        std::fs::write(path.join(branch), branch).unwrap();
        git(&path, &["add", branch]);
        git(&path, &["commit", "-qm", branch]);
    }
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1400.0), px(1000.0)));
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_finish_2", cx, &view);
    pump_until(cx, "both checkouts ready", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .sidebar_pane
                .read(app)
                .worktree_workspace_counts_for_test(&root.join("bb"))
                == Some((0, 0, 1))
        })
    });
    // The page offers one finish entry per row; the plan owns the selection.
    assert!(!shows(cx, "worktree_workspace_select_2"));
    assert!(!shows(cx, "worktree_workspace_batch_finish"));
    click(cx, "worktree_workspace_finish_2");
    pump_until(cx, "the plan lists every checkout", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_finish_sources_list")
    });
    let aa = cx.update(|_, app| {
        let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
        let draft = workspace
            .worktree_finish_setup
            .as_ref()
            .expect("finish plan");
        draft
            .rows
            .iter()
            .position(|row| row.path == root.join("aa"))
            .expect("aa row")
    });
    // The row's action menu adds it to the plan after bb.
    let verb: &'static str = Box::leak(format!("worktree_finish_src_verb_{aa}").into_boxed_str());
    click(cx, verb);
    click(cx, "worktree_finish_verb_finish");
    pump_until(
        cx,
        "two-source preview against the same starting target",
        |cx| {
            sync_view_snapshot(cx, &view);
            shows(cx, "worktree_finish_sources_list")
                && store.snapshot().worktree_finish_runs.iter().any(|run| {
                    run.can_confirm()
                        && run.sources.len() == 2
                        && run.sources[0].path == root.join("bb")
                        && run.sources[1].path == root.join("aa")
                        && run.sources.iter().all(|s| {
                            s.preview
                                .ready()
                                .is_some_and(|p| p.target_is_ancestor_of_source)
                        })
                })
        },
    );
    for (key, expected) in [
        ("home", root.join("bb")),
        ("down", root.join("aa")),
        ("end", primary.clone()),
    ] {
        press(cx, key);
        test_support::redraw(cx);
        cx.update(|_, app| {
            let workspace = view.read(app).main_pane.read(app).worktree_finish.read(app);
            assert_eq!(
                workspace.selected_path.as_ref(),
                Some(&expected),
                "after {key}"
            );
        });
    }
    press(cx, "home");
    press(cx, "alt-down");
    pump_until(cx, "reordered sources get a fresh preview", |cx| {
        sync_view_snapshot(cx, &view);
        store.snapshot().worktree_finish_runs.iter().any(|run| {
            run.can_confirm()
                && run.sources.len() == 2
                && run.sources[0].path == root.join("aa")
                && run.sources[1].path == root.join("bb")
        })
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn graph_toolbar_compares_real_commits_and_returns_to_the_marked_base(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let rev = |name: &str| {
        String::from_utf8(git(&linked, &["rev-parse", name]))
            .unwrap()
            .trim()
            .to_owned()
    };
    let (head, parent) = (rev("HEAD"), rev("HEAD^"));
    let (store, view, cx) = open_repository_window(cx, &linked);
    cx.simulate_resize(gpui::size(px(1280.), px(820.)));
    let selected = |cx: &mut gpui::VisualTestContext, expected: &str| {
        pump_until(cx, "toolbar revealed the exact commit", |cx| {
            sync_view_snapshot(cx, &view);
            store.snapshot().repos[0]
                .history_state
                .selected_commit
                .as_ref()
                .is_some_and(|id| id.as_ref() == expected)
        });
    };
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_recent_commit_1", cx, &view);
    click(cx, "worktree_recent_commit_1");
    selected(cx, &parent);
    wait_for_sync_control("history_mark_base", cx, &view);
    click(cx, "history_mark_base");
    wait_for_sync_control("history_show_base", cx, &view);
    click(cx, "history_jump_head");
    selected(cx, &head);
    click(cx, "history_compare_base");
    pump_until(
        cx,
        "loaded one changed file from the parent to HEAD",
        |cx| {
            sync_view_snapshot(cx, &view);
            let snapshot = store.snapshot();
            let repo = &snapshot.repos[0];
            repo.history_state
                .range_selection
                .as_ref()
                .is_some_and(|range| {
                    range.from.as_ref() == parent
                        && range.to.as_ref().is_some_and(|to| to.as_ref() == head)
                        && range.options == gitcomet_core::services::ComparisonOptions::direct()
                })
                && repo
                    .history_state
                    .range_files
                    .ready()
                    .is_some_and(|files| files.len() == 1)
        },
    );
    click(cx, "history_show_base");
    selected(cx, &parent);
    click(cx, "history_clear_base");
    wait_for_sync_control("history_mark_base", cx, &view);
    assert!(
        store.snapshot().repos[0]
            .navigation
            .comparison_mark
            .is_none()
    );
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(store.snapshot().repos[0].spec.workdir, linked);
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
    assert_eq!(
        std::fs::read(linked.join("shared.txt")).unwrap(),
        b"topic\n"
    );
}

#[gpui::test]
fn worktree_workspace_commit_links_open_the_graph_without_switching_or_syncing(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let revision = |path: &Path, rev: &str| {
        String::from_utf8(git(path, &["rev-parse", rev]))
            .unwrap()
            .trim()
            .to_owned()
    };
    let head = revision(&linked, "HEAD");
    let incoming = revision(&primary, "HEAD");
    let parent = revision(&linked, "HEAD^");
    let (store, view, cx) = open_repository_window(cx, &linked);
    cx.simulate_resize(gpui::size(px(1480.), px(940.)));
    let selected = |cx: &mut gpui::VisualTestContext, expected: &str| {
        pump_until(cx, "selected the exact commit in the active graph", |cx| {
            sync_view_snapshot(cx, &view);
            cx.update(|window, app| {
                let root = view.read(app);
                let graph = root.main_pane.read(app).history_view.read(app);
                root.main_slot() == MainSlot::History
                    && graph.history_panel_focus_handle.is_focused(window)
                    && root.active_repo().is_some_and(|repo| {
                        repo.spec.workdir == linked
                            && repo
                                .history_state
                                .selected_commit
                                .as_ref()
                                .is_some_and(|id| id.as_ref() == expected)
                    })
            })
        });
    };
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_recent_commit_1", cx, &view);
    click(cx, "worktree_recent_commit_1");
    selected(cx, &parent);
    wait_for_sync_control("history_jump_head", cx, &view);
    let header = cx.debug_bounds("history_graph_toolbar").unwrap();
    let message = cx.debug_bounds("history_message_header_cell").unwrap();
    assert!(header.bottom() <= message.top());
    let head_link = cx.debug_bounds("history_jump_head").unwrap();
    assert!(head_link.left() >= header.left() && head_link.right() <= header.right());
    let go_to = cx.debug_bounds("history_go_to").unwrap_or_else(|| {
        panic!("Go to should fit beside HEAD in {header:?}, HEAD {head_link:?}")
    });
    assert!(head_link.right() <= go_to.left() && go_to.right() <= header.right());

    click(cx, "history_go_to");
    assert!(shows(cx, "reveal_commit_title"));
    press(cx, "escape");
    assert!(!shows(cx, "reveal_commit_title"));
    selected(cx, &parent);
    wait_for_sync_control("history_jump_head", cx, &view);
    click(cx, "history_jump_head");
    selected(cx, &head);
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_sync_open", cx, &view);
    click(cx, "worktree_sync_open");
    wait_for_sync_control("worktree_sync_commit_0", cx, &view);
    click(cx, "worktree_sync_commit_0");
    selected(cx, &incoming);
    assert!(!shows(cx, "worktree_sync_panel"));
    press(cx, ".");
    selected(cx, &head);
    assert_eq!(store.snapshot().repos.len(), 1);
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
    assert!(git(&linked, &["status", "--porcelain"]).is_empty());
}

#[gpui::test]
fn worktree_workspace_commit_link_yields_to_a_newer_document_request(
    cx: &mut gpui::TestAppContext,
) {
    let (temp, primary, linked) = divergent_sync_fixture();
    let document = temp.path().join("notes.md");
    std::fs::write(&document, b"Design notes\n").unwrap();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (_store, view, cx) = open_repository_window(cx, &linked);
    cx.simulate_resize(gpui::size(px(1480.), px(940.)));
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_recent_commit_1", cx, &view);
    let position = cx
        .debug_bounds("worktree_recent_commit_1")
        .unwrap()
        .center();
    cx.simulate_mouse_move(position, None, Default::default());
    cx.simulate_mouse_down(position, gpui::MouseButton::Left, Default::default());
    cx.update(|window, app| {
        // The click queues its graph route for the end of this foreground turn.
        // Start file resolution after the click, before that route can run.
        let root = view.clone();
        window.defer(app, move |_, app| {
            root.update(app, |root, cx| root.open_document_paths(vec![document], cx));
        });
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            app,
        );
    });
    pump_until(cx, "new document remains the foreground request", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| view.read(app).main_slot() == MainSlot::Document)
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}

#[gpui::test]
fn worktree_workspace_banner_resumes_a_plan_left_for_history(cx: &mut gpui::TestAppContext) {
    let (_temp, root, primary) = primary_repo();
    git(&primary, &["worktree", "add", "-qb", "topic", "../topic"]);
    let topic = root.join("topic");
    std::fs::write(topic.join("topic"), "topic").unwrap();
    git(&topic, &["add", "topic"]);
    git(&topic, &["commit", "-qm", "topic"]);
    let (_store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1400.0), px(1000.0)));
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_finish_1", cx, &view);
    pump_until(cx, "the checkout is ready", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .sidebar_pane
                .read(app)
                .worktree_workspace_counts_for_test(&topic)
                == Some((0, 0, 1))
        })
    });
    assert!(!shows(cx, "worktree_workspace_finish_plan"));
    click(cx, "worktree_workspace_finish_1");
    pump_until(cx, "the plan opens", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_finish_sources_list")
    });

    click(cx, "repository_view_history");
    click(cx, "repository_view_worktrees");
    wait_for_sync_control("worktree_workspace_finish_plan", cx, &view);
    click(cx, "worktree_workspace_finish_plan");
    pump_until(cx, "the plan comes back", |cx| {
        sync_view_snapshot(cx, &view);
        shows(cx, "worktree_finish_sources_list")
    });
    let planned = cx.update(|_, app| {
        let finish = view.read(app).main_pane.read(app).worktree_finish.read(app);
        finish
            .worktree_finish_setup
            .as_ref()
            .expect("resumed plan")
            .selected_requests()
            .into_iter()
            .map(|source| source.path)
            .collect::<Vec<_>>()
    });
    assert_eq!(planned, [topic]);
}

#[gpui::test]
fn opening_a_plan_source_from_history_lands_on_the_linked_worktree_list(
    cx: &mut gpui::TestAppContext,
) {
    let (_temp, primary, linked) = divergent_sync_fixture();
    let refs = git(&primary, &["show-ref", "--heads"]);
    let (store, view, cx) = open_repository_window(cx, &primary);
    cx.simulate_resize(gpui::size(px(1400.0), px(1000.0)));
    test_support::redraw(cx);
    assert!(!shows(cx, "worktree_workspace_page"));
    click(cx, "finish_worktrees");
    wait_for_sync_control("worktree_finish_src_verb_1", cx, &view);
    click(cx, "worktree_finish_src_verb_1");
    click(cx, "worktree_finish_verb_finish");
    click(cx, "worktree_finish_src_open_1");
    pump_until(cx, "the source becomes active", |cx| {
        sync_view_snapshot(cx, &view);
        cx.update(|_, app| {
            view.read(app)
                .active_repo()
                .is_some_and(|r| r.spec.workdir == linked && r.common_dir.is_some())
        })
    });
    wait_for_sync_control("worktree_workspace_finish_plan", cx, &view);
    assert!(shows(cx, "worktree_workspace_page"));
    click(cx, "worktree_workspace_finish_plan");
    pump_until(cx, "preview is rebound to the linked checkout", |cx| {
        sync_view_snapshot(cx, &view);
        let state = store.snapshot();
        state.worktree_finish_runs.iter().any(|run| {
            Some(run.origin_repo_id) == state.active_repo
                && run.sources.len() == 1
                && run.sources[0].path == linked
        })
    });
    assert_eq!(git(&primary, &["show-ref", "--heads"]), refs);
}
