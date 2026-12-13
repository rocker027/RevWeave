//! On-demand, bounded view of agent refs. Nothing here changes graph visibility.
use super::*;
use crate::localization::Language;
use gitcomet_core::domain::AgentCheckpoint;
use gitcomet_core::services::{CancellationToken, ComparisonOptions};
use gitcomet_core::worktree_finish::TreeId;

const LIMIT: usize = 500;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Page {
    #[default]
    Reflog,
    Checkpoints,
    Recovery,
}

pub(super) struct Browser {
    lifetime: u64,
    request: Option<Arc<CancellationToken>>,
    entries: Loadable<Vec<AgentCheckpoint>>,
    selected: Option<usize>,
    anchor: Option<usize>,
    visible: Vec<usize>,
    group: bool,
    hide_unchanged: bool,
    expanded: FxHashSet<TreeId>,
    counts: FxHashMap<usize, usize>,
    // Invalidate callbacks when the visible rows or the active actions change.
    revision: Arc<()>,
    scroll: UniformListScrollHandle,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            lifetime: 0,
            request: None,
            entries: Loadable::NotLoaded,
            selected: None,
            anchor: None,
            visible: Vec::new(),
            group: false,
            hide_unchanged: false,
            expanded: FxHashSet::default(),
            counts: FxHashMap::default(),
            revision: Arc::new(()),
            scroll: UniformListScrollHandle::default(),
        }
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(token) = self.request.take() {
            token.cancel();
        }
    }
}

impl Browser {
    fn start(&mut self, lifetime: u64, token: Arc<CancellationToken>) {
        self.lifetime = lifetime;
        self.request = Some(token);
        self.entries = Loadable::Loading;
    }
    pub(super) fn len(&self) -> Option<usize> {
        self.entries.ready().map(Vec::len)
    }
    pub(super) fn stale(&self, lifetime: u64) -> bool {
        self.lifetime != lifetime
    }
    pub(super) fn filter(&mut self, query: &str) {
        self.revision = Arc::new(());
        self.visible.clear();
        self.counts.clear();
        if let Loadable::Ready(entries) = &self.entries {
            let mut groups = Vec::<Vec<usize>>::new();
            let mut by_tree = FxHashMap::default();
            for (ix, row) in entries.iter().enumerate() {
                if (self.hide_unchanged && row.unchanged_parent)
                    || !(query.is_empty()
                        || row.reference.to_lowercase().contains(query)
                        || row.subject.to_lowercase().contains(query)
                        || row.commit.as_ref().contains(query))
                {
                    continue;
                }
                // Filter first so a match in a collapsed group becomes visible.
                let group = if let Some(tree) = row.tree.as_ref().filter(|_| self.group) {
                    *by_tree.entry(tree).or_insert(groups.len())
                } else {
                    groups.len()
                };
                if group == groups.len() {
                    groups.push(Vec::new());
                }
                groups[group].push(ix);
            }
            for members in groups {
                let first = members[0];
                self.visible.push(first);
                if members.len() > 1 {
                    self.counts.insert(first, members.len());
                    if entries[first]
                        .tree
                        .as_ref()
                        .is_some_and(|tree| self.expanded.contains(tree))
                    {
                        self.visible.extend_from_slice(&members[1..]);
                    }
                }
            }
        }
        if self.selected.is_some_and(|s| !self.visible.contains(&s)) {
            self.selected = None;
        }
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
    }
    #[cfg(test)]
    pub(super) fn seed(&mut self, lifetime: u64, entries: Vec<AgentCheckpoint>) {
        self.lifetime = lifetime;
        self.entries = Loadable::Ready(entries);
        self.filter("");
    }
    fn selected(&self) -> Option<&AgentCheckpoint> {
        self.entries.ready()?.get(self.selected?)
    }
}

pub(super) fn rescue_prompt(repo_id: RepoId, id: &CommitId) -> PopoverKind {
    PopoverKind::CreateBranchFromRefPrompt {
        repo_id,
        target: id.as_ref().to_owned(),
        source_selectable: false,
        name_prefix: format!("rescue/{}", id.short()),
        checkout_on_open: false,
    }
}

impl ReflogPaneView {
    pub(super) fn checkpoint_tab(
        &self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let language = Language::current(cx);
        let active = self.panels[&repo_id].page == Page::Checkpoints;
        components::Button::new(
            "history_checkpoints",
            language.text("AI checkpoints", "AI 檢查點"),
        )
        .style(components::ButtonStyle::Subtle)
        .selected(active)
        .on_click(self.theme, cx, move |this, _, _, cx| {
            if active {
                if let Some(panel) = this.panels.get_mut(&repo_id) {
                    panel.page = Page::Reflog;
                }
            } else {
                this.load_checkpoints(repo_id, cx);
            }
            cx.notify();
        })
        .debug_selector(|| "history_checkpoints".into())
        .into_any_element()
    }

    fn load_checkpoints(&mut self, id: RepoId, cx: &mut gpui::Context<Self>) {
        let Some(repo) = self.state.repos.iter().find(|r| r.id == id) else {
            return;
        };
        let Some(panel) = self.panels.get_mut(&id) else {
            return;
        };
        panel.page = Page::Checkpoints;
        let lifetime = repo.lifetime();
        let token = Arc::new(CancellationToken::new());
        let mut browser = Browser::default();
        if !panel.checkpoints.stale(lifetime) {
            browser.group = panel.checkpoints.group;
            browser.hide_unchanged = panel.checkpoints.hide_unchanged;
        }
        browser.start(lifetime, token.clone());
        panel.checkpoints = browser;
        let store = self.store.clone();
        let cancel = token.clone();
        let task = cx.background_spawn(async move {
            let repo = store
                .repository(id, lifetime)
                .ok_or_else(|| "Repository unavailable".to_string())?;
            repo.agent_checkpoints(LIMIT, &cancel)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this
                    .state
                    .repos
                    .iter()
                    .any(|r| r.id == id && r.lifetime() == lifetime)
                {
                    return;
                }
                let Some(panel) = this.panels.get_mut(&id) else {
                    return;
                };
                if !panel
                    .checkpoints
                    .request
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(&token, t))
                {
                    return;
                }
                panel.checkpoints.request = None;
                panel.checkpoints.entries = match result {
                    Ok(entries) => Loadable::Ready(entries),
                    Err(e) => Loadable::Error(e),
                };
                panel.checkpoints.filter(&panel.query);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn compare_snapshot(
        &self,
        repo_id: RepoId,
        from: CommitId,
        to: CommitId,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self.state.repos.iter().find(|r| r.id == repo_id) else {
            return;
        };
        let lifetime = repo.lifetime();
        let root = self.root_view.clone();
        window.defer(cx, move |window, cx| {
            let _ = root.update(cx, |root, cx| {
                if root.state.active_repo != Some(repo_id)
                    || !root
                        .state
                        .repos
                        .iter()
                        .any(|r| r.id == repo_id && r.lifetime() == lifetime)
                {
                    return;
                }
                root.leave_worktree_page(window, cx);
                root.review_local_changes(repo_id, window, cx);
                root.store.dispatch(Msg::CompareWithOptions {
                    repo_id,
                    from_label: from.short().into(),
                    to_label: to.short().into(),
                    from,
                    to: Some(to),
                    options: ComparisonOptions::direct(),
                });
            });
        });
    }

    fn checkpoints_current(&self, id: RepoId, revision: &Arc<()>) -> bool {
        self.state.active_repo == Some(id)
            && self.panels.get(&id).is_some_and(|panel| {
                panel.page == Page::Checkpoints
                    && Arc::ptr_eq(revision, &panel.checkpoints.revision)
                    && self
                        .state
                        .repos
                        .iter()
                        .any(|repo| repo.id == id && !panel.checkpoints.stale(repo.lifetime()))
            })
    }

    pub(super) fn checkpoint_view(
        &mut self,
        id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let lang = Language::current(cx);
        let page = &self.panels[&id].checkpoints;
        let repo = self.state.repos.iter().find(|r| r.id == id);
        let head = repo.and_then(RepoState::head_commit_id);
        let selected = page.selected().map(|c| c.commit.clone());
        let anchor = page
            .anchor
            .and_then(|i| page.entries.ready()?.get(i))
            .map(|c| c.commit.clone());
        let mut actions = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_1()
            .px_1()
            .child(
                components::Button::new("checkpoint_refresh", lang.text("Refresh", "重新整理"))
                    .style(components::ButtonStyle::Subtle)
                    .on_click(theme, cx, move |this, _, _, cx| {
                        this.load_checkpoints(id, cx)
                    }),
            );
        for (key, label, selected) in [
            (
                "checkpoint_group",
                lang.text("Group identical trees", "合併相同內容"),
                page.group,
            ),
            (
                "checkpoint_hide",
                lang.text("Hide unchanged", "隱藏與父版相同"),
                page.hide_unchanged,
            ),
        ] {
            let revision = page.revision.clone();
            actions = actions.child(
                components::Button::new(key, label)
                    .style(components::ButtonStyle::Subtle)
                    .selected(selected)
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if this.checkpoints_current(id, &revision)
                            && let Some(panel) = this.panels.get_mut(&id)
                        {
                            let page = &mut panel.checkpoints;
                            if key == "checkpoint_group" {
                                page.group = !selected;
                            } else {
                                page.hide_unchanged = !selected;
                            }
                            page.filter(&panel.query);
                            cx.notify();
                        }
                    })
                    .debug_selector(move || key.into()),
            );
        }
        if let Some(base) = anchor.as_ref() {
            actions = actions.child(
                div()
                    .text_size(theme.ui_text(12.))
                    .child(format!("{} →", base.short())),
            );
        }
        if let Some(target) = selected {
            let for_rescue = target.clone();
            let pin = page.selected;
            let pinned = page.anchor == pin;
            let revision = page.revision.clone();
            actions = actions.child(
                components::Button::new(
                    "checkpoint_pin",
                    if pinned {
                        lang.text("Clear base", "清除基準")
                    } else {
                        lang.text("Set base", "設為基準")
                    },
                )
                .style(components::ButtonStyle::Subtle)
                .selected(pinned)
                .on_click(theme, cx, move |this, _, _, cx| {
                    if this.checkpoints_current(id, &revision)
                        && let Some(panel) = this.panels.get_mut(&id)
                    {
                        panel.checkpoints.revision = Arc::new(());
                        panel.checkpoints.anchor = if pinned { None } else { pin };
                        cx.notify();
                    }
                })
                .debug_selector(|| "checkpoint_pin".to_string()),
            );
            let label = if anchor.is_some() {
                lang.text("Compare", "比較")
            } else {
                lang.text("Compare with HEAD", "與 HEAD 比較")
            };
            if let Some(base) = anchor.or(head).filter(|b| b != &target) {
                let revision = page.revision.clone();
                actions = actions.child(
                    components::Button::new("checkpoint_compare", label)
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, move |this, _, window, cx| {
                            if this.checkpoints_current(id, &revision) {
                                this.compare_snapshot(id, base.clone(), target.clone(), window, cx)
                            }
                        })
                        .debug_selector(|| "checkpoint_compare".to_string()),
                );
            }
            let revision = page.revision.clone();
            actions = actions.child(
                components::Button::new(
                    "checkpoint_rescue",
                    lang.text("Rescue branch…", "建立救援分支…"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, move |this, e, window, cx| {
                    if this.checkpoints_current(id, &revision) {
                        this.open_popover_at(
                            rescue_prompt(id, &for_rescue),
                            e.position(),
                            window,
                            cx,
                        )
                    }
                })
                .debug_selector(|| "checkpoint_rescue".to_string()),
            );
        } else {
            actions = actions.child(
                div()
                    .text_size(theme.ui_text(12.))
                    .text_color(theme.colors.foreground.secondary)
                    .child(lang.text(
                        "Select a checkpoint to compare or create a branch.",
                        "選取檢查點後可比較或建立分支。",
                    )),
            );
        }
        let body = match &page.entries {
            Loadable::NotLoaded | Loadable::Loading => {
                reflog_placeholder(theme, lang.text("Loading…", "載入中…"))
            }
            Loadable::Error(error) => {
                reflog_error_placeholder(theme, self.pane_scale(theme), error.clone())
            }
            Loadable::Ready(entries) if entries.is_empty() => reflog_placeholder(
                theme,
                lang.text("No agent checkpoint refs found.", "找不到 AI 檢查點參照。"),
            ),
            Loadable::Ready(_) if page.visible.is_empty() => reflog_placeholder(
                theme,
                lang.text("No matching checkpoints.", "沒有符合的檢查點。"),
            ),
            Loadable::Ready(_) => {
                let list = uniform_list(
                    ("checkpoint_rows", id.0 as usize),
                    page.visible.len(),
                    cx.processor(Self::checkpoint_rows),
                )
                .h_full()
                .min_h(px(0.))
                .track_scroll(&page.scroll);
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(restrict_scroll_to_vertical_axis(list))
                    .child(
                        components::Scrollbar::new("checkpoints_scroll", page.scroll.clone())
                            .render(theme),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .child(actions)
            .child(body)
            .into_any_element()
    }

    fn checkpoint_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(id) = self.state.active_repo else {
            return Vec::new();
        };
        let Some(panel) = self.panels.get(&id) else {
            return Vec::new();
        };
        let page = &panel.checkpoints;
        let Some(entries) = page.entries.ready() else {
            return Vec::new();
        };
        let theme = self.theme;
        let now = SystemTime::now();
        let width = page.scroll.0.borrow().base_handle.bounds().size.width;
        let scale = self.pane_scale(theme);
        range
            .filter_map(|row| {
                let ix = *page.visible.get(row)?;
                let entry = entries.get(ix)?;
                let mut date = self.reflog_entry_date_display(entry.time, now);
                let reference = entry
                    .reference
                    .strip_prefix("refs/")
                    .unwrap_or(&entry.reference);
                let text = format!(
                    "{}   {}   {}   {}",
                    entry.commit.short(),
                    reference,
                    entry.subject,
                    date
                );
                // Keep the full timestamp in the tooltip. In narrow panels the
                // subject needs more space than the timezone and relative age.
                if let Some(time) = entry.time
                    && width < reflog_column(scale, 920.)
                {
                    crate::view::date_time::format_datetime_into(
                        &mut date,
                        time,
                        self.date_time_format,
                        self.timezone,
                        false,
                    );
                    if width < reflog_column(scale, 560.)
                        && let Some(end) = date.find(' ')
                    {
                        date.truncate(end);
                    }
                }
                let revision = page.revision.clone();
                let group = page.counts.get(&ix).zip(entry.tree.as_ref());
                Some(
                    div()
                        .id(("checkpoint_row", ix))
                        .debug_selector(move || format!("checkpoint_row_{ix}"))
                        .h(self
                            .pane_scale(theme)
                            .row_height(REFLOG_ROW_HEIGHT_PX, REFLOG_ROW_COMFORTABLE_HEIGHT_PX))
                        .flex()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .px_2()
                        .control_interaction(
                            controls::InteractionStyle::new(theme)
                                .resting_background(theme.colors.surface.canvas),
                            controls::InteractionState::default().selected(
                                page.selected == Some(ix),
                                theme.colors.interaction.selected_background,
                            ),
                        )
                        .text_size(theme.ui_text(12.))
                        .when_some(group, |row_element, (count, tree)| {
                            let toggle = page.revision.clone();
                            let tree = tree.clone();
                            let indicator = if page.expanded.contains(&tree) {
                                "▾"
                            } else {
                                "▸"
                            };
                            row_element.child(
                                div()
                                    .id(("checkpoint_members", ix))
                                    .debug_selector(move || format!("checkpoint_members_{ix}"))
                                    .flex_none()
                                    .rounded_sm()
                                    .px_1()
                                    .control_interaction(
                                        controls::InteractionStyle::new(theme)
                                            .resting_background(theme.colors.surface.raised),
                                        controls::InteractionState::default(),
                                    )
                                    .text_color(theme.colors.accent.foreground)
                                    .child(format!("{indicator} {count}"))
                                    .on_activate(
                                        false,
                                        controls::ControlActivation::Nested,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.checkpoints_current(id, &toggle)
                                                && let Some(panel) = this.panels.get_mut(&id)
                                            {
                                                let page = &mut panel.checkpoints;
                                                if !page.expanded.remove(&tree) {
                                                    page.expanded.insert(tree.clone());
                                                }
                                                page.filter(&panel.query);
                                                page.scroll
                                                    .scroll_to_item(row, gpui::ScrollStrategy::Top);
                                                cx.notify();
                                            }
                                        }),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.colors.accent.foreground)
                                .child(entry.commit.short().to_string()),
                        )
                        .child(
                            div()
                                .max_w(relative(0.22))
                                .truncate()
                                .text_ellipsis_middle()
                                .text_color(theme.colors.foreground.secondary)
                                .child(reference.to_owned()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .min_w_0()
                                .debug_selector(move || format!("checkpoint_subject_{ix}"))
                                .child(entry.subject.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w(relative(0.26))
                                .truncate()
                                .text_color(theme.colors.foreground.secondary)
                                .debug_selector(move || format!("checkpoint_date_{ix}"))
                                .child(date),
                        )
                        .gitcomet_tooltip(theme, text.into())
                        .on_activate(
                            false,
                            controls::ControlActivation::Composite,
                            cx.listener(move |this, _, _, cx| {
                                if this.checkpoints_current(id, &revision)
                                    && let Some(panel) = this.panels.get_mut(&id)
                                {
                                    panel.checkpoints.revision = Arc::new(());
                                    panel.checkpoints.selected = Some(ix);
                                    cx.notify();
                                }
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }
}

#[test]
fn checkpoint_grouping_filters_original_indices_before_grouping() {
    let mut page = Browser::default();
    let rows = ["a", "", "b", "a", "", "b"]
        .into_iter()
        .enumerate()
        .map(|(ix, tree)| AgentCheckpoint {
            reference: format!("refs/claude/item-{ix}"),
            subject: format!("title {ix}"),
            commit: CommitId(format!("{ix:040}").into()),
            tree: (!tree.is_empty()).then(|| tree.into()),
            unchanged_parent: ix == 3,
            time: None,
        })
        .collect();
    page.seed(9, rows);
    assert_eq!(page.visible, [0, 1, 2, 3, 4, 5]);
    let revision = page.revision.clone();
    page.group = true;
    page.selected = Some(3);
    page.anchor = Some(5);
    page.filter("");
    assert!(!Arc::ptr_eq(&revision, &page.revision));
    assert_eq!(page.visible, [0, 1, 2, 4]);
    assert_eq!(page.counts[&0], 2);
    assert_eq!(page.counts[&2], 2);
    assert!(page.selected().is_none());
    page.expanded.insert("a".into());
    page.filter("");
    assert_eq!(page.visible, [0, 3, 1, 2, 4]);
    page.expanded.clear();
    page.filter("item-3");
    assert_eq!(page.visible, [3]);
    page.selected = Some(3);
    assert_eq!(page.selected().unwrap().subject, "title 3");
    page.hide_unchanged = true;
    page.filter("item-3");
    assert!(page.visible.is_empty());
    assert!(page.selected().is_none());
    assert_eq!(page.anchor, Some(5));
    page.group = false;
    page.filter("");
    assert_eq!(page.visible, [0, 1, 2, 4, 5]);
}
