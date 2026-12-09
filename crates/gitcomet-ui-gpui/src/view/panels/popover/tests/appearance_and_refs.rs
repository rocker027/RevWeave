use super::*;
use gitcomet_core::domain::{Branch, Remote, RemoteBranch, RepoSpec, Tag};
use gitcomet_core::tag_push::TagPushMode;

fn ref_repo() -> RepoState {
    let commit = CommitId("0123456789abcdef0123456789abcdef01234567".into());
    let mut repo = RepoState::new_opening(
        RepoId(1),
        RepoSpec {
            workdir: "/tmp/combined-refs".into(),
        },
    );
    repo.open = Loadable::Ready(());
    repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
    repo.head_branch = Loadable::Ready("main".into());
    repo.branches = Loadable::Ready(Arc::new(vec![
        Branch {
            name: "main".into(),
            target: commit.clone(),
            upstream: None,
            divergence: None,
        },
        Branch {
            name: "release".into(),
            target: commit.clone(),
            upstream: None,
            divergence: None,
        },
    ]));
    repo.remote_branches = Loadable::Ready(Arc::new(vec![RemoteBranch {
        remote: "team/alice".into(),
        name: "release".into(),
        target: commit.clone(),
    }]));
    repo.tags = Loadable::Ready(Arc::new(vec![Tag {
        name: "release".into(),
        target: commit.clone(),
    }]));
    repo.remote_tags = Loadable::Ready(Arc::new(vec![]));
    repo.remotes = Loadable::Ready(Arc::new(vec![Remote {
        name: "origin".into(),
        url: None,
        default_branch: None,
    }]));
    repo
}

#[gpui::test]
fn history_ref_chooser_keeps_typed_refs_worktrees_and_keyboard_actions(
    cx: &mut gpui::TestAppContext,
) {
    use gitcomet_core::domain::Worktree;

    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let mut repo = ref_repo();
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    let worktree = |path: &str, branch: &str, head: CommitId| Worktree {
        path: path.into(),
        bare: false,
        detached: false,
        head: Some(head),
        branch: Some(branch.into()),
    };
    repo.worktrees = Loadable::Ready(Arc::new(vec![
        worktree("/tmp/combined-refs", "main", commit_id.clone()),
        worktree("/tmp/stale-main", "main", CommitId("other".into())),
        worktree("/tmp/stale-release", "release", CommitId("other".into())),
        worktree("/tmp/linked-release", "release", commit_id.clone()),
        worktree("/tmp/remote-name", "team/alice/release", commit_id.clone()),
    ]));
    // The group's shared branch actions must retain their existing disabled state.
    repo.rebase_in_progress = Loadable::Ready(true);
    let state = Arc::new(AppState {
        active_repo: Some(repo.id),
        repos: vec![repo],
        ..AppState::test_default()
    });
    let release = HistoryMenuRef::Branch(BranchMenuTarget::local("release"));
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.state = state.clone();
            this.ui_model
                .update(cx, |model, cx| model.set_state(state.clone(), cx));
            this.popover_host.update(cx, |host, cx| {
                host.state = state.clone();
                host.open_popover_at(
                    PopoverKind::CommitMenu {
                        repo_id: RepoId(1),
                        commit_id: commit_id.clone(),
                        refs: CommitMenuRefs::Chooser,
                    },
                    point(px(10.0), px(10.0)),
                    window,
                    cx,
                );
                let model = host
                    .context_menu_model(host.popover.as_ref().unwrap(), cx)
                    .unwrap();
                assert!(matches!(&model.items[0], ContextMenuItem::Header(text)
                    if text.as_ref() == "Branches and tags · 01234567"));
                let groups = model
                    .items
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, item)| match item {
                        ContextMenuItem::Entry { label, action, .. } => match action.as_ref() {
                            ContextMenuAction::ToggleHistoryRefGroup { target } => Some((
                                label.as_ref(),
                                target.clone(),
                                model.entry_tooltips[&ix].as_ref(),
                            )),
                            _ => panic!("a collapsed chooser must contain only ref groups"),
                        },
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    groups,
                    [
                        (
                            "main · Local branch",
                            HistoryMenuRef::Branch(BranchMenuTarget::local("main")),
                            "main · Local branch"
                        ),
                        (
                            "release · Local branch · Linked worktree",
                            release.clone(),
                            "release · Local branch · Linked worktree\n/tmp/linked-release\nDouble-click to open worktree"
                        ),
                        (
                            "team/alice/release · Remote branch",
                            HistoryMenuRef::Branch(BranchMenuTarget::remote(
                                "team/alice",
                                "release"
                            )),
                            "team/alice/release · Remote branch\nDouble-click to check out branch"
                        ),
                        (
                            "release · Tag",
                            HistoryMenuRef::Tag("release".into()),
                            "release · Tag"
                        ),
                    ]
                );
                assert_eq!(model.groups.len(), 4);
                assert!(
                    !model
                        .items
                        .iter()
                        .any(|item| matches!(item, ContextMenuItem::Label(_)))
                );
                assert!(host.expanded_history_ref.is_none());
                host.context_menu_selected_ix = Some(model.groups[1].start);
            });
        });
        let _ = window.draw(app);
    });
    // Commit-menu letter shortcuts must not leak into the refs-only chooser.
    simulate_key_press(cx, "c");
    simulate_key_press(cx, "right");
    cx.update(|_, app| {
        view.update(app, |this, cx| this.popover_host.update(cx, |host, cx| {
        assert_eq!(host.expanded_history_ref, Some(release.clone()));
        host.expanded_history_action_group = Some((Some(release.clone()), HistoryActionGroup::History));
        let model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
        let open = model.groups[1].start + 1;
        assert!(matches!(&model.items[open],
            ContextMenuItem::Entry { label, action, disabled: false, .. }
                if label == "Open worktree" && matches!(action.as_ref(),
                    ContextMenuAction::OpenRepo { path } if path == Path::new("/tmp/linked-release"))));
        assert_eq!(model.entry_tooltips[&open].as_ref(), "/tmp/linked-release");
        assert!(!model.entry_depths.contains_key(&model.groups[1].start));
        assert_eq!(model.entry_depths[&open], 1);
        assert!(!model.items.iter().any(|item| matches!(item,
            ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                ContextMenuAction::CheckoutBranch { name, .. } if name == "release"))));
        let rebase = model.items.iter().position(|item| matches!(item,
            ContextMenuItem::Entry { label, disabled: true, .. } if label == "Rebase main onto release")).unwrap();
        assert_eq!(model.entry_depths[&rebase], 2);
        for (ix, item) in model.items.iter().enumerate() {
            if let ContextMenuItem::Entry { action, shortcut, .. } = item {
                assert!(model.groups.iter().any(|group| group.contains(&ix)));
                assert!(shortcut.is_none());
                assert!(!matches!(action.as_ref(), ContextMenuAction::CheckoutCommit { .. }));
            }
        }
        host.expanded_history_ref = Some(HistoryMenuRef::Branch(BranchMenuTarget::local("main")));
        let current_model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
        let current = &current_model.groups[0];
        assert!(matches!(&current_model.items[current.start + 1],
            ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                ContextMenuAction::CheckoutBranch { name, .. } if name == "main")));
        assert!(!current_model.items[current.start..current.end].iter().any(|item|
            matches!(item, ContextMenuItem::Entry { action, .. }
                if matches!(action.as_ref(), ContextMenuAction::OpenRepo { .. }))));
        host.expanded_history_ref = Some(HistoryMenuRef::Tag("release".into()));
        host.expanded_history_action_group = Some((host.expanded_history_ref.clone(), HistoryActionGroup::Delete));
        let tag_model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
        assert!(tag_model.items.iter().any(|item| matches!(item,
            ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                ContextMenuAction::DeleteTag { name, .. } if name == "release"))));
        assert!(!tag_model.items.iter().any(|item| matches!(item,
            ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(), ContextMenuAction::CheckoutBranch { .. }))));
        host.expanded_history_ref = Some(HistoryMenuRef::Branch(BranchMenuTarget::remote("team/alice", "release")));
        let remote_model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
        assert!(remote_model.items.iter().any(|item| matches!(item,
            ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                ContextMenuAction::OpenPopover { kind: PopoverKind::CheckoutRemoteBranchPrompt { remote, branch, .. } }
                    if remote == "team/alice" && branch == "release"))));
        host.expanded_history_ref = Some(release.clone());
        host.expanded_history_action_group = None;
        }));
    });
    simulate_key_press(cx, "left");
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_ref
                .is_none()
        )
    });
    simulate_key_press(cx, "space");
    cx.update(|_, app| {
        assert_eq!(
            view.read(app).popover_host.read(app).expanded_history_ref,
            Some(release)
        )
    });
    simulate_key_press(cx, "escape");
    cx.update(|_, app| assert!(view.read(app).popover_host.read(app).popover.is_none()));
}

#[gpui::test]
fn history_ref_chooser_empty_loading_and_missing_repo_never_fall_back_to_commit_actions(
    cx: &mut gpui::TestAppContext,
) {
    use crate::localization::Language;

    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let mut repo = ref_repo();
    let commit_id = CommitId("unreferenced".into());
    let inspect = |repo: Option<RepoState>,
                   language: Language,
                   expected: &[&str],
                   cx: &mut gpui::VisualTestContext| {
        cx.update(|_, app| {
            app.set_global(language);
            view.update(app, |this, cx| {
                this.popover_host.update(cx, |host, cx| {
                    host.state = Arc::new(AppState {
                        repos: repo.into_iter().collect(),
                        ..AppState::test_default()
                    });
                    // A stale expanded target must not produce actions after refs disappear.
                    host.expanded_history_ref = Some(HistoryMenuRef::Tag("release".into()));
                    let model = host
                        .context_menu_model(
                            &PopoverKind::CommitMenu {
                                repo_id: RepoId(1),
                                commit_id: commit_id.clone(),
                                refs: CommitMenuRefs::Chooser,
                            },
                            cx,
                        )
                        .unwrap();
                    assert!(model.groups.is_empty());
                    assert!(
                        model
                            .items
                            .iter()
                            .all(|item| !matches!(item, ContextMenuItem::Entry { .. }))
                    );
                    let labels = model
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            ContextMenuItem::Label(text) => Some(text.as_ref()),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(labels, expected);
                    if language == Language::TraditionalChinese {
                        assert!(matches!(&model.items[0], ContextMenuItem::Header(text)
                        if text.as_ref() == "分支與標籤 · unrefere"));
                    }
                })
            });
        });
    };
    inspect(
        Some(repo.clone()),
        Language::English,
        &["No branches or tags point to this commit"],
        cx,
    );
    inspect(
        Some(repo.clone()),
        Language::TraditionalChinese,
        &["沒有分支或標籤指向此提交"],
        cx,
    );
    repo.branches = Loadable::Loading;
    repo.remote_branches = Loadable::NotLoaded;
    repo.tags = Loadable::Error("offline".into());
    inspect(
        Some(repo.clone()),
        Language::English,
        &[
            "Loading branches…",
            "Loading remote branches…",
            "Cannot load tags: offline",
        ],
        cx,
    );
    inspect(
        Some(repo),
        Language::TraditionalChinese,
        &[
            "正在載入本機分支…",
            "正在載入遠端分支…",
            "無法載入標籤：offline",
        ],
        cx,
    );
    inspect(None, Language::English, &["Repository unavailable"], cx);
}

#[gpui::test]
fn combined_history_ref_groups_keep_exact_targets_and_toggle_with_keyboard(
    cx: &mut gpui::TestAppContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let repo = ref_repo();
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    let state = Arc::new(AppState {
        active_repo: Some(repo.id),
        repos: vec![repo],
        ..AppState::test_default()
    });
    cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.state = state.clone();
            this.ui_model.update(cx, |model, cx| model.set_state(state.clone(), cx));
            this.popover_host.update(cx, |host, cx| {
                host.state = state.clone();
                host.open_popover_at(PopoverKind::CommitMenu { repo_id: RepoId(1), commit_id: commit_id.clone(), refs: CommitMenuRefs::All }, point(px(10.0), px(10.0)), window, cx);
                let model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
                let groups = model.items.iter().filter_map(|item| match item {
                    ContextMenuItem::Entry { label, action, .. } if matches!(action.as_ref(), ContextMenuAction::ToggleHistoryRefGroup { .. }) => Some(label.as_ref()), _ => None,
                }).collect::<Vec<_>>();
                // The checked-out branch leads and its actions join the first level.
                assert_eq!(groups, ["Local branch release", "Remote branch team/alice/release", "Tag release"]);
                host.context_menu_selected_ix = model.items.iter().position(|item| matches!(item, ContextMenuItem::Entry { label, .. } if label == "Local branch release"));
            });
        });
        let _ = window.draw(app);
    });
    simulate_key_press(cx, "right");
    cx.update(|_, app| {
        let host = view.read(app).popover_host.read(app);
        assert_eq!(
            host.expanded_history_ref,
            Some(HistoryMenuRef::Branch(BranchMenuTarget::local("release")))
        );
    });
    simulate_key_press(cx, "left");
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_ref
                .is_none()
        )
    });
    simulate_key_press(cx, "space");
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_ref
                .is_some()
        )
    });
    simulate_key_press(cx, "escape");
    cx.update(|_, app| assert!(view.read(app).popover_host.read(app).popover.is_none()));
}

#[gpui::test]
fn commit_menu_for_one_picked_ref_lists_only_that_ref(cx: &mut gpui::TestAppContext) {
    #[derive(Debug, PartialEq)]
    struct OpenedMenu {
        /// Ref group headers, plus the tags loading/error label.
        groups: Vec<String>,
        /// Branch names offered across the entire visible menu.
        copied_branch_names: Vec<String>,
        expanded: Option<HistoryMenuRef>,
    }

    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let mut repo = ref_repo();
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    let state_with = |repo: RepoState| {
        Arc::new(AppState {
            active_repo: Some(repo.id),
            repos: vec![repo],
            ..AppState::test_default()
        })
    };
    let open = |state: Arc<AppState>, refs: CommitMenuRefs, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, app| {
            view.update(app, |this, cx| {
                this.state = state.clone();
                this.popover_host.update(cx, |host, cx| {
                    host.state = state.clone();
                    host.open_popover_at(
                        PopoverKind::CommitMenu {
                            repo_id: RepoId(1),
                            commit_id: commit_id.clone(),
                            refs,
                        },
                        point(px(10.0), px(10.0)),
                        window,
                        cx,
                    );
                    let model = host
                        .context_menu_model(host.popover.as_ref().unwrap(), cx)
                        .unwrap();
                    let groups = model
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            ContextMenuItem::Entry { label, action, .. }
                                if matches!(
                                    action.as_ref(),
                                    ContextMenuAction::ToggleHistoryRefGroup { .. }
                                ) =>
                            {
                                Some(label.to_string())
                            }
                            ContextMenuItem::Label(text)
                                if text.as_ref().to_lowercase().contains("tags") =>
                            {
                                Some(text.as_ref().to_string())
                            }
                            _ => None,
                        })
                        .collect();
                    let copied_branch_names = model
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            ContextMenuItem::Entry { label, action, .. }
                                if label.starts_with("Copy branch name") =>
                            {
                                match action.as_ref() {
                                    ContextMenuAction::CopyBranchName { text } => {
                                        Some(text.clone())
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        })
                        .collect();
                    OpenedMenu {
                        groups,
                        copied_branch_names,
                        expanded: host.expanded_history_ref.clone(),
                    }
                })
            })
        })
    };
    let local_release = HistoryMenuRef::Branch(BranchMenuTarget::local("release"));
    let remote_release = HistoryMenuRef::Branch(BranchMenuTarget::remote("team/alice", "release"));
    let tag_release = HistoryMenuRef::Tag("release".into());

    // Same-named refs of every kind: the pick must match its kind, not its name.
    let state = state_with(repo.clone());
    assert_eq!(
        open(state.clone(), CommitMenuRefs::All, cx),
        OpenedMenu {
            groups: vec![
                "Local branch release".into(),
                "Remote branch team/alice/release".into(),
                "Tag release".into(),
            ],
            copied_branch_names: vec!["main".into(), "release".into()],
            expanded: None,
        }
    );
    assert_eq!(
        open(
            state.clone(),
            CommitMenuRefs::Only(local_release.clone()),
            cx
        ),
        OpenedMenu {
            // The picked branch's actions are on the first level.
            groups: vec![],
            copied_branch_names: vec!["release".into()],
            expanded: Some(local_release),
        }
    );
    assert_eq!(
        open(
            state.clone(),
            CommitMenuRefs::Only(remote_release.clone()),
            cx
        ),
        OpenedMenu {
            groups: vec![],
            copied_branch_names: vec!["team/alice/release".into()],
            expanded: Some(remote_release),
        }
    );
    assert_eq!(
        open(state.clone(), CommitMenuRefs::Only(tag_release.clone()), cx),
        OpenedMenu {
            groups: vec!["Tag release".into()],
            copied_branch_names: vec![],
            expanded: Some(tag_release.clone()),
        }
    );
    assert_eq!(
        open(state, CommitMenuRefs::Hidden, cx),
        OpenedMenu {
            groups: vec![],
            copied_branch_names: vec![],
            expanded: None,
        }
    );

    // Unloaded tags only concern menus that would list a tag.
    repo.tags = Loadable::Loading;
    let state = state_with(repo);
    assert_eq!(
        open(
            state.clone(),
            CommitMenuRefs::Only(HistoryMenuRef::Branch(BranchMenuTarget::local("main"))),
            cx,
        )
        .groups,
        Vec::<String>::new()
    );
    assert_eq!(
        open(state.clone(), CommitMenuRefs::Only(tag_release), cx).groups,
        ["Loading tags…"]
    );
    assert_eq!(
        open(state, CommitMenuRefs::All, cx).groups,
        [
            "Local branch release",
            "Remote branch team/alice/release",
            "Loading tags…"
        ]
    );
}

#[gpui::test]
fn history_ref_submenus_share_the_sidebar_header_surface(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let repo = ref_repo();
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    let state = Arc::new(AppState {
        active_repo: Some(repo.id),
        repos: vec![repo],
        ..AppState::test_default()
    });
    // Tall enough to paint the first level and every ref group below it.
    cx.simulate_resize(gpui::size(px(1200.0), px(2600.0)));
    let (model, theme) = cx.update(|window, app| {
        view.update(app, |this, cx| {
            this.state = state.clone();
            this.ui_model
                .update(cx, |model, cx| model.set_state(state.clone(), cx));
            this.popover_host.update(cx, |host, cx| {
                host.state = state.clone();
                host.open_popover_at(
                    PopoverKind::CommitMenu {
                        repo_id: RepoId(1),
                        commit_id: commit_id.clone(),
                        refs: CommitMenuRefs::All,
                    },
                    point(px(10.0), px(10.0)),
                    window,
                    cx,
                );
                host.expanded_history_ref =
                    Some(HistoryMenuRef::Branch(BranchMenuTarget::local("release")));
                host.expanded_history_action_group = Some((
                    host.expanded_history_ref.clone(),
                    HistoryActionGroup::Manage,
                ));
                (
                    host.context_menu_model(host.popover.as_ref().unwrap(), cx)
                        .unwrap(),
                    host.theme,
                )
            })
        })
    });
    crate::view::test_support::redraw(cx);

    // The folded reset and more rows, and every ref but the leading one, are
    // groups; only the open ref carries its actions with it.
    assert_eq!(model.groups.len(), 5);
    let open = model
        .groups
        .iter()
        .find(|range| range.len() > 1)
        .unwrap()
        .clone();
    assert!(model.groups.iter().filter(|range| range.len() == 1).count() == 4);
    assert!(matches!(model.items[open.end], ContextMenuItem::Separator));
    let selector = |ix: usize| -> &'static str {
        match &model.items[ix] {
            ContextMenuItem::Entry { label, .. } => model
                .entry_debug_selectors
                .get(&ix)
                .map(|selector| selector.to_string())
                .unwrap_or_else(|| super::context_menu::context_menu_entry_debug_selector(label))
                .leak(),
            _ => panic!("row {ix} is not an entry"),
        }
    };
    for range in &model.groups {
        let group: &'static str = format!("context_menu_group_{}", range.start).leak();
        assert!(
            crate::test_support::painted_control_quads(cx, group)
                .iter()
                .any(|(fill, _)| *fill == theme.colors.surface.panel.into()),
            "{group} is not on the header surface"
        );
    }
    let block = cx
        .debug_bounds(format!("context_menu_group_{}", open.start).leak())
        .unwrap();
    let header = cx.debug_bounds(selector(open.start)).unwrap();
    let last = (open.clone())
        .rev()
        .find(|ix| matches!(model.items[*ix], ContextMenuItem::Entry { .. }))
        .unwrap();
    let last = cx.debug_bounds(selector(last)).unwrap();
    assert_eq!(block.top(), header.top());
    assert_eq!(block.bottom(), last.bottom());
    // The first-level actions stay on the plain menu surface above.
    let commit_action = (0..open.start)
        .find(|ix| {
            matches!(&model.items[*ix], ContextMenuItem::Entry { label, .. } if label == "Copy commit SHA")
                && !model.groups.iter().any(|range| range.contains(ix))
        })
        .unwrap();
    let commit_action_ix = commit_action;
    let commit_action = cx.debug_bounds(selector(commit_action)).unwrap();
    // The ref groups follow the first level; the folded reset row sits in it.
    for range in model
        .groups
        .iter()
        .filter(|range| range.start > commit_action_ix)
    {
        let group = cx
            .debug_bounds(format!("context_menu_group_{}", range.start).leak())
            .unwrap();
        assert!(commit_action.bottom() <= group.top());
    }

    let entry_at_depth = |depth| {
        open.clone()
            .find(|ix| model.entry_depths.get(ix) == Some(&depth) && model.is_selectable(*ix))
            .expect("expanded branch and action group each have a selectable entry")
    };
    let child = entry_at_depth(1);
    let nested = entry_at_depth(2);
    for theme in [AppTheme::gitcomet_light(), AppTheme::gitcomet_dark()] {
        cx.update(|_, app| {
            view.read(app).popover_host.clone().update(app, |host, cx| {
                host.context_menu_selected_ix = Some(nested);
                host.set_theme(theme, cx);
            });
        });
        crate::view::test_support::redraw(cx);
        for (ix, alpha) in [(child, 0.10), (nested, 0.18)] {
            let tint = crate::theme::with_alpha(theme.colors.accent.foreground, alpha);
            let quads = crate::test_support::painted_control_quads(cx, selector(ix));
            assert!(quads.iter().any(|(fill, _)| *fill == tint.into()));
            if ix == nested {
                assert!(
                    quads
                        .iter()
                        .any(|(fill, _)| *fill == theme.hover_overlay().into())
                );
            }
        }
    }
}

#[gpui::test]
fn the_push_menu_disables_push_without_remotes_and_says_why(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let with_remote = ref_repo();
    let mut without_remotes = ref_repo();
    without_remotes.remotes = Loadable::Ready(Arc::new(Vec::new()));

    for (repo, expected_reason) in [
        (with_remote, None),
        (without_remotes, Some("Add a remote to push to first")),
    ] {
        let state = Arc::new(AppState {
            active_repo: Some(repo.id),
            repos: vec![repo],
            ..AppState::test_default()
        });
        cx.update(|_window, app| {
            view.update(app, |this, cx| {
                this.state = state.clone();
                this.popover_host.update(cx, |host, cx| {
                    host.state = state;
                    let model = host
                        .context_menu_model(&PopoverKind::PushPicker, cx)
                        .expect("expected a push menu");
                    let (ix, disabled) = model
                        .items
                        .iter()
                        .enumerate()
                        .find_map(|(ix, item)| match item {
                            ContextMenuItem::Entry {
                                action, disabled, ..
                            } if matches!(action.as_ref(), ContextMenuAction::Push { .. }) => {
                                Some((ix, *disabled))
                            }
                            _ => None,
                        })
                        .expect("expected a Push entry");
                    assert_eq!(disabled, expected_reason.is_some());
                    assert_eq!(
                        model.entry_tooltips.get(&ix).map(|text| text.as_ref()),
                        expected_reason
                    );
                });
            });
        });
    }
}

/// Force push is the one entry in this menu that rewrites published history, so
/// it sits last and behind a separator rather than among the ordinary pushes a
/// cursor is aimed at.
#[gpui::test]
fn the_push_menu_keeps_force_push_last_and_fenced_off(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let repo = ref_repo();
    let state = Arc::new(AppState {
        active_repo: Some(repo.id),
        repos: vec![repo],
        ..AppState::test_default()
    });

    cx.update(|_window, app| {
        view.update(app, |this, cx| {
            this.state = state.clone();
            this.popover_host.update(cx, |host, cx| {
                host.state = state;
                let model = host
                    .context_menu_model(&PopoverKind::PushPicker, cx)
                    .expect("expected a push menu");

                let force_push = model.items.last().expect("expected a trailing entry");
                assert!(
                    matches!(
                        force_push,
                        ContextMenuItem::Entry { label, action, .. }
                            if label.starts_with("Force push")
                                && matches!(
                                    action.as_ref(),
                                    ContextMenuAction::OpenPopover {
                                        kind: PopoverKind::ForcePushConfirm { .. }
                                    }
                                )
                    ),
                    "force push must be the last entry in the menu"
                );
                assert!(
                    matches!(
                        model.items[model.items.len() - 2],
                        ContextMenuItem::Separator
                    ),
                    "force push must be fenced off from the pushes above it"
                );
                // The ordinary pushes stay above the fence, in their own group.
                assert!(
                    model.items.iter().rev().skip(2).any(|item| matches!(
                        item,
                        ContextMenuItem::Entry { action, .. }
                            if matches!(action.as_ref(), ContextMenuAction::Push { .. })
                    )),
                    "the plain push action must stay above the separator"
                );
            });
        });
    });
}

#[gpui::test]
fn lfs_push_menu_preserves_the_structured_upstream_remote(cx: &mut gpui::TestAppContext) {
    use gitcomet_core::domain::Upstream;
    use gitcomet_core::large_files::{LargeFileCommand, LargeFileSupport};
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    // The first two upstreams have the same display label but target distinct remotes.
    for (remote, branch, expected) in [
        (Some("team/alice"), "main", "team/alice"),
        (Some("team"), "alice/main", "team"),
        (None, "", "origin"),
    ] {
        let mut repo = ref_repo();
        repo.branches = Loadable::Ready(Arc::new(vec![Branch {
            name: "main".into(),
            target: CommitId("0123456789abcdef0123456789abcdef01234567".into()),
            upstream: remote.map(|remote| Upstream {
                remote: remote.into(),
                branch: branch.into(),
            }),
            divergence: None,
        }]));
        repo.remotes = Loadable::Ready(Arc::new(
            ["origin", "team", "team/alice"]
                .map(|name| Remote {
                    name: name.into(),
                    url: None,
                    default_branch: None,
                })
                .into(),
        ));
        let mut support = LargeFileSupport::default();
        support.lfs.has_local_store = true;
        repo.large_file_support = Loadable::Ready(Arc::new(support));
        let state = Arc::new(AppState {
            active_repo: Some(repo.id),
            repos: vec![repo],
            ..AppState::test_default()
        });
        cx.update(|_, app| {
            view.update(app, |this, cx| {
                this.state = state.clone();
                this.popover_host.update(cx, |host, cx| {
                    host.state = state;
                    let model = host
                        .context_menu_model(&PopoverKind::PushPicker, cx)
                        .unwrap();
                    let (label, remote) = model
                        .items
                        .iter()
                        .find_map(|item| match item {
                            ContextMenuItem::Entry { label, action, .. } => match action.as_ref() {
                                ContextMenuAction::RunLargeFileCommand {
                                    command: LargeFileCommand::LfsPushAll { remote },
                                    ..
                                } => Some((label, remote)),
                                _ => None,
                            },
                            _ => None,
                        })
                        .expect("LFS push entry");
                    assert_eq!(remote, expected);
                    assert!(
                        label.starts_with(&format!("Push all LFS objects to {expected}")),
                        "{label}"
                    );
                    let header = if expected == "origin" {
                        "Push"
                    } else {
                        "Push team/alice/main"
                    };
                    assert!(
                        matches!(&model.items[0], ContextMenuItem::Header(label) if label.as_ref() == header)
                    );
                });
            });
        });
    }
}

#[gpui::test]
fn tag_push_menu_keeps_actions_enabled_when_preview_is_unavailable_and_preserves_upstream_mode(
    cx: &mut gpui::TestAppContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let mut repo = ref_repo();
    let request =
        super::super::tag_push::request(&repo, TagPushMode::All, &Default::default()).unwrap();
    repo.tag_push_previews[1] = Some(gitcomet_state::model::TagPushPreviewState {
        request,
        generation: 1,
        cancellation: gitcomet_core::services::CancellationToken::new(),
        result: Loadable::Error("authentication required".into()),
    });
    let state = Arc::new(AppState {
        active_repo: Some(repo.id),
        repos: vec![repo],
        ..AppState::test_default()
    });
    cx.update(|window, app| view.update(app, |this, cx| {
        this.state = state.clone();
        this.popover_host.update(cx, |host, cx| {
            host.state = state;
            let model = host.context_menu_model(&PopoverKind::PushPicker, cx).unwrap();
            assert!(model.items.iter().any(|item| matches!(item, ContextMenuItem::Entry { label, disabled: false, action, .. }
                if label.contains("Preview unavailable") && matches!(action.as_ref(), ContextMenuAction::PushWithTags { mode: TagPushMode::All, .. }))));
            host.context_menu_activate_action(ContextMenuAction::PushWithTags { repo_id: RepoId(1), mode: TagPushMode::All }, window, cx);
            assert_eq!(host.push_upstream_tag_mode, Some(TagPushMode::All));
            assert!(matches!(host.popover, Some(PopoverKind::PushSetUpstreamPrompt { .. })));
            host.close_popover(cx);
            assert!(host.push_upstream_tag_mode.is_none(), "tag mode must not stick to later pushes");
        });
    }));
}

#[test]
fn tag_push_on_adjusted_branch_can_set_upstream_when_annex_takeover_is_disabled() {
    let mut repo = ref_repo();
    let head = "adjusted/main(unlocked)";
    repo.head_branch = Loadable::Ready(head.into());
    repo.branches = Loadable::Ready(Arc::new(vec![Branch {
        name: head.into(),
        target: CommitId("deadbeef".into()),
        upstream: None,
        divergence: None,
    }]));
    let mut support = gitcomet_core::large_files::LargeFileSupport::default();
    support.annex.uuid = Some("u".into());
    repo.large_file_support = Loadable::Ready(Arc::new(support));
    let settings = gitcomet_state::model::LargeFileSettings {
        annex_pull_push: false,
        ..Default::default()
    };
    let request = super::super::tag_push::request(&repo, TagPushMode::All, &settings).unwrap();
    assert!(request.set_upstream);
    assert_eq!(request.local_branch, head);
    assert!(
        super::super::tag_push::request(&repo, TagPushMode::All, &Default::default()).is_none()
    );
}

#[gpui::test]
fn pull_controls_on_adjusted_branches_follow_annex_support_and_settings(
    cx: &mut gpui::TestAppContext,
) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let mut repo = ref_repo();
    let head = "adjusted/main(unlocked)";
    repo.head_branch = Loadable::Ready(head.into());
    repo.branches = Loadable::Ready(Arc::new(vec![Branch {
        name: head.into(),
        target: CommitId("deadbeef".into()),
        upstream: None,
        divergence: None,
    }]));
    let mut annex = gitcomet_core::large_files::LargeFileSupport::default();
    annex.annex.uuid = Some("u".into());
    for support in [
        Loadable::Ready(Arc::new(annex)),
        Loadable::NotLoaded,
        Loadable::Loading,
        Loadable::Error("failed".into()),
        Loadable::Ready(Arc::default()),
    ] {
        repo.large_file_support = support;
        for takeover in [true, false] {
            let settings = gitcomet_state::model::LargeFileSettings {
                annex_pull_push: takeover,
                ..Default::default()
            };
            // An adjusted branch has no upstream, so only the annex takeover pulls.
            let enabled = takeover
                && match &repo.large_file_support {
                    Loadable::Ready(support) => support.annex.in_use(),
                    _ => true,
                };
            let pull_enabled =
                |repo: &RepoState| pull_unavailable_reason(repo, &settings).is_none();
            assert_eq!(pull_enabled(&repo), enabled, "main Pull button");
            let mut loading = repo.clone();
            loading.remotes = Loadable::Loading;
            loading.remote_branches = Loadable::Loading;
            assert_eq!(
                pull_enabled(&loading),
                enabled,
                "annex takeover does not need loaded remotes"
            );
            let state = Arc::new(AppState {
                active_repo: Some(repo.id),
                repos: vec![repo.clone()],
                large_file_settings: settings,
                ..AppState::test_default()
            });
            cx.update(|_, app| {
                view.update(app, |this, cx| {
                    this.popover_host.update(cx, |host, cx| {
                        host.state = state;
                        let model = host
                            .context_menu_model(&PopoverKind::PullPicker, cx)
                            .unwrap();
                        let modes: Vec<_> = model
                            .items
                            .iter()
                            .filter_map(|item| match item {
                                ContextMenuItem::Entry {
                                    disabled, action, ..
                                } if matches!(action.as_ref(), ContextMenuAction::Pull { .. }) => {
                                    Some(!disabled)
                                }
                                _ => None,
                            })
                            .collect();
                        assert_eq!(modes, vec![enabled; 4]);
                    });
                });
            });
        }
    }
}

#[gpui::test]
fn graph_folded_groups_expand_with_keyboard_and_reset_when_reopened(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let mut repo = ref_repo();
    repo.remotes = Loadable::Ready(Arc::new(vec![Remote {
        name: "origin".into(),
        url: Some("https://github.com/example/project".into()),
        default_branch: None,
    }]));
    let repo_id = repo.id;
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    let state = Arc::new(AppState {
        active_repo: Some(repo_id),
        repos: vec![repo],
        ..AppState::test_default()
    });
    store.replace_snapshot_for_test(state);
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let kind = PopoverKind::CommitMenu {
        repo_id,
        commit_id: commit_id.clone(),
        refs: CommitMenuRefs::All,
    };
    cx.update(|window, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.open_popover_at(kind.clone(), point(px(20.0), px(20.0)), window, cx);
            let model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
            // The SHA copy is on the first level; the permalink and the reset
            // modes fold.
            assert!(!model.entry_labels().contains(&"Copy commit permalink"));
            assert!(!model.entry_labels().contains(&"Reset (--hard) to here"));
            assert!(model.items.iter().any(|item| matches!(item,
                ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                    ContextMenuAction::CopyCommitSha { commit_id: target } if target == &commit_id))));
            assert!(model.items.iter().any(|item| matches!(item,
                ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(),
                    ContextMenuAction::OpenPopover { kind: PopoverKind::CreateBranchFromRefPrompt { target, .. } }
                        if target == commit_id.as_ref()))));
            let reset = model.items.iter().position(|item| matches!(item,
                ContextMenuItem::Entry { action, .. } if matches!(action.as_ref(), ContextMenuAction::ToggleHistoryActionGroup {
                    target: None, group: HistoryActionGroup::Reset }))).unwrap();
            host.context_menu_selected_ix = Some(reset);
        });
        let _ = window.draw(app);
    });
    simulate_key_press(cx, "right");
    cx.update(|window, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            assert_eq!(
                host.expanded_history_action_group,
                Some((None, HistoryActionGroup::Reset))
            );
            let model = host.context_menu_model(&kind, cx).unwrap();
            assert!(model.items.iter().any(|item| matches!(item,
                ContextMenuItem::Entry { label, action, .. } if label == "Reset (--hard) to here"
                    && matches!(action.as_ref(), ContextMenuAction::OpenPopover { kind: PopoverKind::ResetPrompt { target, mode: ResetMode::Hard, .. } } if target == commit_id.as_ref())
            )));
            assert_eq!(
                model
                    .entry_labels()
                    .into_iter()
                    .filter(|label| *label == "Copy commit SHA")
                    .count(),
                1,
                "expanding the reset group must not duplicate a first-level action"
            );
        });
        let _ = window.draw(app);
    });
    let group_icon = cx
        .debug_bounds("context_menu_entry_icon_Reset main to this commit")
        .unwrap();
    let child_icon = cx
        .debug_bounds("context_menu_entry_icon_Reset (--soft) to here")
        .unwrap();
    let sibling_icon = cx
        .debug_bounds("context_menu_entry_icon_Copy commit SHA")
        .unwrap();
    assert!(child_icon.origin.x > group_icon.origin.x);
    assert_eq!(sibling_icon.origin.x, group_icon.origin.x);
    simulate_key_press(cx, "left");
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_action_group
                .is_none()
        )
    });
    simulate_key_press(cx, "enter");
    cx.update(|_, app| {
        assert_eq!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_action_group,
            Some((None, HistoryActionGroup::Reset))
        )
    });
    simulate_key_press(cx, "enter");
    cx.update(|_, app| {
        assert!(
            view.read(app)
                .popover_host
                .read(app)
                .expanded_history_action_group
                .is_none()
        )
    });
    simulate_key_press(cx, "right");
    simulate_key_press(cx, "escape");
    cx.update(|window, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.open_popover_at(kind, point(px(20.0), px(20.0)), window, cx);
            assert!(host.expanded_history_action_group.is_none());
        });
    });
}

#[gpui::test]
fn collapsed_graph_action_groups_keep_the_copy_sha_shortcut(cx: &mut gpui::TestAppContext) {
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let repo = ref_repo();
    let repo_id = repo.id;
    let commit_id = repo.branches.ready().unwrap()[0].target.clone();
    store.replace_snapshot_for_test(Arc::new(AppState {
        active_repo: Some(repo_id),
        repos: vec![repo],
        ..AppState::test_default()
    }));
    let (view, cx) =
        cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    cx.update(|window, app| {
        view.read(app).popover_host.clone().update(app, |host, cx| {
            host.open_popover_at(
                PopoverKind::CommitMenu {
                    repo_id,
                    commit_id: commit_id.clone(),
                    refs: CommitMenuRefs::All,
                },
                point(px(20.0), px(20.0)),
                window,
                cx,
            );
            assert!(host.expanded_history_action_group.is_none());
        });
        let _ = window.draw(app);
    });
    simulate_key_press(cx, "c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(commit_id.as_ref().into())
    );
    cx.update(|_, app| assert!(view.read(app).popover_host.read(app).popover.is_none()));
}
