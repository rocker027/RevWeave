//! Open a read-only graph selection from either worktree commit list.
use super::*;
use crate::view::repository_views::MainSlot;
use gitcomet_core::domain::CommitId;

#[derive(Clone, Copy)]
pub(in crate::view::panes::sidebar) enum CommitList {
    Recent,
    Incoming,
}

/// Capture the displayed revision instead of resolving an abbreviated SHA
/// or looking up whatever occupies this row after a background refresh.
#[derive(Clone)]
struct CommitLink {
    repo_id: RepoId,
    lifetime: u64,
    revision: u64,
    mount: WorktreeWorkspaceMount,
    source: CommitList,
    index: usize,
    commit: CommitId,
}

impl CommitLink {
    fn still_visible(&self, pane: &SidebarPaneView, repo: &RepoState, cx: &App) -> bool {
        if self.repo_id != repo.id
            || self.lifetime != repo.lifetime()
            || self.revision != repo.worktrees_rev
            || !pane.workspace_visible(cx)
            || self.mount != pane.worktree_workspace_mount
        {
            return false;
        }
        let commits = match (self.source, pane.worktree_sync.as_ref()) {
            (CommitList::Recent, None) => pane
                .worktree_workspace_status
                .get(&repo.spec.workdir)
                .filter(|s| s.available)
                .map(|s| s.recent.as_slice()),
            (CommitList::Incoming, Some(draft))
                if draft.repo_id == self.repo_id
                    && draft.lifetime == self.lifetime
                    && draft.list_revision == self.revision =>
            {
                draft.incoming.as_deref()
            }
            _ => None,
        };
        commits
            .and_then(|rows| rows.get(self.index))
            .is_some_and(|(id, _)| id.as_str() == self.commit.as_ref())
    }

    fn open(
        self,
        root: &mut GitCometView,
        window: &mut Window,
        cx: &mut gpui::Context<GitCometView>,
    ) {
        let Some(repo) = root.active_repo() else {
            return;
        };
        if root.window_gated
            || root.finish_workspace_is_open(cx)
            || !matches!(
                (self.mount, root.main_slot()),
                (WorktreeWorkspaceMount::Main, MainSlot::Worktrees)
                    | (WorktreeWorkspaceMount::Sidebar, MainSlot::History)
            )
            || !self.still_visible(root.sidebar_pane.read(cx), repo, cx)
        {
            return;
        }
        root.worktree_switch_task = None;
        root.worktree_action = None;
        root.sidebar_pane.update(cx, |pane, cx| {
            pane.cancel_worktree_sync(window, cx);
        });
        root.show_history_view(window, cx);
        root.reveal_commit_in_history(self.repo_id, self.commit, cx);
        let focus = root
            .main_pane
            .read(cx)
            .history_view
            .read(cx)
            .history_panel_focus_handle
            .clone();
        window.focus(&focus, cx);
    }
}

impl SidebarPaneView {
    pub(in crate::view::panes::sidebar) fn workspace_commit_link(
        &self,
        source: CommitList,
        index: usize,
        (oid, subject): &(String, String),
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let language = Language::current(cx);
        let id = match source {
            CommitList::Recent => "worktree_recent_commit",
            CommitList::Incoming => "worktree_sync_commit",
        };
        let title = if subject.is_empty() {
            language.text("(no subject)", "（無標題）")
        } else {
            subject.as_str()
        };
        let hint = language.text("Show in commit graph", "在提交圖譜中顯示");
        let tip = format!("{hint}\n{oid}  {title}");
        let Some(repo) = self.active_repo() else {
            return div().into_any_element();
        };
        let link = CommitLink {
            repo_id: repo.id,
            lifetime: repo.lifetime(),
            revision: repo.worktrees_rev,
            mount: self.worktree_workspace_mount,
            source,
            index,
            commit: CommitId(oid.as_str().into()),
        };
        div()
            .id((id, index))
            .debug_selector(move || format!("{id}_{index}"))
            .min_w_0()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .rounded(px(theme.radii.row))
            .text_size(theme.ui_text(12.0))
            .tab_index(0)
            .control_interaction(
                components::InteractionStyle::link(theme),
                components::InteractionState::default(),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(theme.colors.accent.foreground)
                    .child(oid[..8].to_owned()),
            )
            .child(div().flex_1().min_w_0().truncate().child(title.to_owned()))
            .on_activate(
                false,
                controls::ControlActivation::Action,
                cx.listener(move |this, _, window, cx| {
                    let Some(root) = this.root_view.upgrade() else {
                        return;
                    };
                    let generation = root.read(cx).document_routing.generation;
                    let link = link.clone();
                    // Routing updates this sidebar too. Leave its event handler first.
                    window.defer(cx, move |window, cx| {
                        root.update(cx, |root, cx| {
                            // A later request to open a document can still be resolving its path.
                            if root.document_routing.generation == generation {
                                link.open(root, window, cx);
                            }
                        });
                    });
                }),
            )
            .gitcomet_tooltip(theme, tip.into())
            .into_any_element()
    }
}
