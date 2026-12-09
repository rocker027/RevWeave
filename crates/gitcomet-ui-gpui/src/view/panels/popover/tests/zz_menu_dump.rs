use super::*;
use gitcomet_core::domain::{LogPage, CommitParentIds, Upstream, RepoSpec, RemoteBranch, Remote};

fn c(id: &str, parents: &[&str], summary: &str) -> Commit {
    Commit { id: CommitId(id.into()), parent_ids: parents.iter().map(|p| CommitId((*p).into())).collect::<CommitParentIds>(), summary: summary.into(), author: "rune".into(), time: std::time::SystemTime::UNIX_EPOCH }
}

fn dump(model: &ContextMenuModel) -> String {
    let mut out = String::new();
    for (ix, item) in model.items.iter().enumerate() {
        let depth = model.entry_depths.get(&ix).copied().unwrap_or(0) as usize;
        let pad = "    ".repeat(depth);
        match item {
            ContextMenuItem::Separator => out.push_str("  ----\n"),
            ContextMenuItem::Header(t) => out.push_str(&format!("  [H] {}\n", t.as_ref())),
            ContextMenuItem::Label(t) => out.push_str(&format!("  [L] {}\n", t.as_ref())),
            ContextMenuItem::Entry { label, shortcut, disabled, action, .. } => {
                let toggle = matches!(action.as_ref(), ContextMenuAction::ToggleHistoryActionGroup{..} | ContextMenuAction::ToggleHistoryRefGroup{..});
                out.push_str(&format!("  {pad}{}{}{}{}\n", if toggle {"▸ "} else {"• "}, label, shortcut.as_ref().map(|s| format!("  [{s}]")).unwrap_or_default(), if *disabled {"  (disabled)"} else {""}));
            }
            _ => out.push_str("  [other]\n"),
        }
    }
    let keys: Vec<_> = model.shortcut_actions.iter().map(|(k, d, _)| format!("{k}{}", if *d {"(x)"} else {""})).collect();
    out.push_str(&format!("  shortcuts: {}\n", keys.join(" ")));
    out
}

#[gpui::test]
fn zz_dump_graph_menu(cx: &mut gpui::TestAppContext) {
    use crate::localization::Language;
    let (store, events) = AppStore::new_test(Arc::new(TestBackend));
    let (view, cx) = cx.add_window_view(|window, cx| GitCometView::new(store, events, None, window, cx));
    let target = CommitId("aaaaaaaa11111111aaaaaaaa11111111aaaaaaaa".into());
    let head = CommitId("bbbbbbbb22222222bbbbbbbb22222222bbbbbbbb".into());
    let base = CommitId("cccccccc33333333cccccccc33333333cccccccc".into());
    let up = |b: &str| Some(Upstream{remote:"origin".into(), branch:b.into()});
    let mut repo = RepoState::new_opening(RepoId(1), RepoSpec { workdir: "/tmp/dump".into() });
    repo.open = Loadable::Ready(());
    repo.repository_mode = Some(gitcomet_core::domain::RepositoryMode::WorkingTree);
    repo.head_branch = Loadable::Ready("master".into());
    repo.branches = Loadable::Ready(Arc::new(vec![
        Branch { name: "master".into(), target: head.clone(), upstream: up("master"), divergence: None },
        Branch { name: "release".into(), target: head.clone(), upstream: None, divergence: None },
        Branch { name: "rune/fix_umeng_crash".into(), target: target.clone(), upstream: up("rune/fix_umeng_crash"), divergence: None },
    ]));
    repo.remote_branches = Loadable::Ready(Arc::new(vec![
        RemoteBranch { remote: "origin".into(), name: "rune/fix_umeng_crash".into(), target: target.clone() },
        RemoteBranch { remote: "origin".into(), name: "master".into(), target: head.clone() },
    ]));
    repo.tags = Loadable::Ready(Arc::new(vec![Tag { name: "1.7.5".into(), target: head.clone() }]));
    repo.remote_tags = Loadable::Ready(Arc::new(vec![]));
    repo.remotes = Loadable::Ready(Arc::new(vec![Remote { name: "origin".into(), url: Some("https://github.com/x/y.git".into()), default_branch: None }]));
    repo.log = Loadable::Ready(Arc::new(LogPage { commits: vec![
        c(target.as_ref(), &[base.as_ref()], "fix: 修复 FB 联赛 ID"),
        c(head.as_ref(), &[base.as_ref()], "chore: 1.7.5"),
        c(base.as_ref(), &[], "base"),
    ], next_cursor: None }));
    let state = Arc::new(AppState { active_repo: Some(RepoId(1)), repos: vec![repo], ..AppState::test_default() });
    let mut report = String::new();
    let cases: Vec<(&str, PopoverKind)> = vec![
        ("feature row", PopoverKind::CommitMenu { repo_id: RepoId(1), commit_id: target.clone(), refs: CommitMenuRefs::All }),
        ("tag chip", PopoverKind::CommitMenu { repo_id: RepoId(1), commit_id: head.clone(), refs: CommitMenuRefs::Only(HistoryMenuRef::Tag("1.7.5".into())) }),
    ];
    for (title, kind) in cases {
        let text = cx.update(|window, app| {
            app.set_global(Language::TraditionalChinese);
            view.update(app, |this, cx| {
                this.state = state.clone();
                this.popover_host.update(cx, |host, cx| {
                    host.state = state.clone();
                    host.open_popover_at(kind, point(px(10.0), px(10.0)), window, cx);
                    let model = host.context_menu_model(host.popover.as_ref().unwrap(), cx).unwrap();
                    dump(&model)
                })
            })
        });
        report.push_str(&format!("==== {title}\n{text}\n"));
    }
    // Height at the user's window size: is the last row painted without scrolling?
    cx.simulate_resize(gpui::size(px(1072.0), px(1061.0)));
    cx.update(|window, app| {
        app.set_global(Language::TraditionalChinese);
        view.update(app, |this, cx| {
            this.state = state.clone();
            this.ui_model.update(cx, |model, cx| model.set_state(state.clone(), cx));
            this.popover_host.update(cx, |host, cx| {
                host.state = state.clone();
                host.open_popover_at(PopoverKind::CommitMenu { repo_id: RepoId(1), commit_id: target.clone(), refs: CommitMenuRefs::All }, point(px(400.0), px(120.0)), window, cx);
            });
        });
    });
    crate::view::test_support::redraw(cx);
    for sel in ["context_menu_graph_group_more", "context_menu_graph_group_reset"] {
        report.push_str(&format!("{sel}: {:?}\n", cx.debug_bounds(sel)));
    }
    std::fs::write("/private/tmp/claude-502/-Users-devrune-Documents-code-RevWeave/0c4985db-271a-45af-88ea-e9ffdb3454bf/scratchpad/menu_dump_v3.txt", report).unwrap();
}
