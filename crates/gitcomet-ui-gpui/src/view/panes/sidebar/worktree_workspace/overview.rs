//! All repositories already open in this window. One read per common Git
//! directory, using the same worktree registration and status checks as the
//! single-repository page. No background discovery while the page is closed.
use super::super::worktree_workspace_status::{self, WorktreeStatus};
use super::*;
use crate::kit::interaction::ControlInteractionExt as _;
use gitcomet_core::services::CancellationToken;
use gitcomet_core::worktree_finish::AgentSessionState;
use gitcomet_state::model::ItemPhase;
use gitcomet_state::store::finish_temporary::{self, RetainedTarget};

mod activity;

#[derive(Clone)]
struct Source {
    id: RepoId,
    lifetime: u64,
    current: PathBuf,
    common: Option<Arc<Path>>,
}

impl Source {
    fn valid(&self, state: &AppState) -> bool {
        state.repos.iter().any(|r| {
            r.id == self.id
                && r.lifetime() == self.lifetime
                && r.spec.workdir == self.current
                && r.common_dir == self.common
        })
    }
}

fn sources(state: &AppState) -> Vec<Source> {
    let mut seen = FxHashSet::default();
    state
        .repos
        .iter()
        .filter(|r| r.open.ready().is_some() && !r.is_provisional_external_drop_open())
        .filter(|r| seen.insert(r.repository_key()))
        .map(|r| Source {
            id: r.id,
            lifetime: r.lifetime(),
            current: r.spec.workdir.clone(),
            common: r.common_dir.clone(),
        })
        .collect()
}

struct Row {
    source: Source,
    primary: PathBuf,
    tree: Worktree,
    status: WorktreeStatus,
    retained: Option<RetainedTarget>,
    activity: activity::Observation,
}
#[derive(Default)]
struct Snapshot {
    rows: Vec<Row>,
    failures: Vec<String>,
    loaded: usize,
}

fn scan(store: &AppStore, sources: Vec<Source>, cancel: &CancellationToken) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let mut seen = FxHashSet::default();
    for source in sources {
        if cancel.is_cancelled() {
            break;
        }
        let result = (|| {
            let repo = store
                .repository(source.id, source.lifetime)
                .ok_or_else(|| "Repository unavailable".to_owned())?;
            let common = source
                .common
                .as_ref()
                .ok_or_else(|| "Unknown repository identity".to_owned())?;
            let actual = repo
                .common_dir()
                .ok_or_else(|| "Repository unavailable".to_owned())?;
            let actual = std::fs::canonicalize(actual).map_err(|e| e.to_string())?;
            if std::fs::canonicalize(common).ok().as_ref() != Some(&actual) {
                return Err("Repository identity changed".to_owned());
            }
            if !seen.insert(actual) {
                return Ok(());
            }
            let trees = repo.list_worktrees(cancel).map_err(|e| e.to_string())?;
            let Some(primary) = trees.first().map(|t| t.path.clone()) else {
                return Err("No registered worktrees".to_owned());
            };
            let mut statuses =
                worktree_workspace_status::read(Some(common), &trees, &source.current, cancel);
            snapshot.loaded += 1;
            for tree in trees {
                let status = statuses.remove(&tree.path).unwrap_or_default();
                snapshot.rows.push(Row {
                    source: source.clone(),
                    activity: activity::Observation::default(),
                    primary: primary.clone(),
                    retained: store.retained_finish_target(source.id, source.lifetime, &tree),
                    tree,
                    status,
                });
            }
            Ok(())
        })();
        if let Err(reason) = result {
            snapshot
                .failures
                .push(format!("{} · {}", source.current.display(), reason));
        }
    }
    snapshot
}

pub(in super::super) struct Overview {
    token: CancellationToken,
    data: Option<Snapshot>,
    filter: u8,
    navigating: bool,
    stale: bool,
}

impl Drop for Overview {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

fn agent_status(state: &AppState, path: &Path, lang: Language) -> Option<String> {
    state
        .worktree_finish_runs
        .iter()
        .filter(|run| run.is_active())
        .flat_map(|run| &run.sources)
        .find_map(|source| {
            let ItemPhase::AgentDispatched {
                site,
                agent_id,
                agent_state: Some(status),
                last_polled_at: Some(_),
                timed_out: false,
                ..
            } = &source.phase
            else {
                return None;
            };
            if site != path {
                return None;
            }
            let label = match status {
                AgentSessionState::Working => lang.text("working", "處理中"),
                AgentSessionState::Blocked => lang.text("blocked", "受阻"),
                AgentSessionState::Waiting => lang.text("waiting", "等待中"),
                AgentSessionState::Done => lang.text("done", "已完成"),
                AgentSessionState::Unknown(_) => return None,
            };
            Some(format!(
                "{} {agent_id} · {label}",
                lang.text("Last report", "上次回報")
            ))
        })
}

impl SidebarPaneView {
    pub(super) fn load_overview(&mut self, cx: &mut gpui::Context<Self>) {
        let sources = sources(&self.state);
        let store = self.store.clone();
        let token = CancellationToken::new();
        let cancel = token.clone();
        let filter = self.worktree_overview.as_ref().map_or(0, |o| o.filter);
        self.worktree_overview = Some(Overview {
            token: token.clone(),
            data: None,
            filter,
            navigating: false,
            stale: false,
        });
        self.worktree_workspace_scan = None;
        self.worktree_workspace_tick = None;
        self.worktree_workspace_loading = false;
        let task = cx.background_spawn(async move { scan(&store, sources, &cancel) });
        cx.spawn(async move |pane, cx| {
            let data = task.await;
            let _ = pane.update(cx, |this, cx| {
                if !token.is_cancelled()
                    && let Some(overview) = this.worktree_overview.as_mut()
                {
                    overview.data = Some(data);
                    this.check_overview_agents(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn exit_overview(&mut self, cx: &mut gpui::Context<Self>) {
        self.worktree_overview = None;
        self.sync_worktree_workspace(cx);
        cx.notify();
    }

    fn visit_overview_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(overview) = self.worktree_overview.as_mut() else {
            return;
        };
        let Some(row) = overview.data.as_ref().and_then(|data| data.rows.get(index)) else {
            return;
        };
        if overview.navigating || !row.status.available || !row.source.valid(&self.state) {
            return;
        }
        let Some(common) = row.source.common.clone() else {
            return;
        };
        let source = row.source.clone();
        let tree = row.tree.clone();
        let path = tree.path.clone();
        let window_id = window.window_handle().window_id();
        let token = overview.token.clone();
        let active = self.state.active_repo;
        overview.navigating = true;
        let check = cx.background_spawn(async move {
            crate::worktree_identity::is_registered_worktree(&common, &tree)
        });
        cx.spawn(async move |pane, cx| {
            let registered = check.await;
            let _ = pane.update(cx, |this, cx| {
                if token.is_cancelled() {
                    return;
                }
                let current = this.store.snapshot();
                if !registered || !source.valid(&current) || current.active_repo != active {
                    if let Some(page) = this.worktree_overview.as_mut() {
                        page.stale = true;
                        page.navigating = false;
                    }
                    cx.notify();
                    return;
                }
                this.exit_overview(cx);
                crate::app::open_repository_from_view(cx, window_id, path);
            });
        })
        .detach();
    }

    fn confirm_retained_cleanup(
        &mut self,
        target: RetainedTarget,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(page) = self.worktree_overview.as_mut() else {
            return;
        };
        if page.navigating || target.changed() {
            return;
        }
        let token = page.token.clone();
        page.navigating = true;
        let lang = Language::current(cx);
        let detail = format!("{}\n{}\n{:?}\n\n{}", target.branch(), target.head(), target.path(),
            lang.text("Only this checkout will be removed. The branch and its commits will be kept. If any safety check fails, the directory will remain in place.",
                "只移除這個工作樹，保留分支及提交。任何檢查未通過，都會保留目錄。"));
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            lang.text(
                "Remove this temporary worktree?",
                "要移除這個暫存工作樹嗎？",
            ),
            Some(&detail),
            &[
                gpui::PromptButton::cancel(lang.text("Cancel", "取消")),
                gpui::PromptButton::new(lang.text("Remove worktree", "移除工作樹")),
            ],
            cx,
        );
        let store = self.store.clone();
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.ok() == Some(1);
            if token.is_cancelled() {
                return;
            }
            let result = if confirmed {
                let cancel = token.clone();
                Some(
                    cx.background_spawn(async move {
                        store.remove_retained_finish_target(&target, &cancel)
                    })
                    .await,
                )
            } else {
                None
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if token.is_cancelled() {
                    return;
                }
                if let Some(reply) = result {
                    this.load_overview(cx);
                    if let Err(reason) = reply {
                        let detail = match reason.as_str() {
                            finish_temporary::ORCA_SESSION_ACTIVE => lang.text(
                                &reason,
                                "Orca 工作階段仍在使用這個工作樹。請等工作階段結束，再重新整理工作樹清單並重試。",
                            ),
                            finish_temporary::ORCA_SESSION_UNVERIFIED => lang.text(
                                &reason,
                                "無法確認 Orca 是否正在使用這個工作樹。請確認 Orca 已啟動且能找到這個工作樹，再重新整理工作樹清單並重試。",
                            ),
                            _ => &reason,
                        };
                        let _answer = window.prompt(
                            gpui::PromptLevel::Warning,
                            lang.text("Temporary worktree kept", "已保留暫存工作樹"),
                            Some(detail),
                            &[gpui::PromptButton::ok(lang.text("OK", "確定"))],
                            cx,
                        );
                    }
                } else if let Some(page) = this.worktree_overview.as_mut() {
                    page.navigating = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn overview_page(
        &mut self,
        mut previous: BTreeMap<PathBuf, FocusHandle>,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let lang = Language::current(cx);
        let overview = self.worktree_overview.as_ref().expect("visible overview");
        let mut toolbar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .p_2()
            .child(
                components::Button::new(
                    "worktree_overview_back",
                    lang.text("‹ Current repository", "‹ 目前儲存庫"),
                )
                .style(components::ButtonStyle::Subtle)
                .on_click(theme, cx, |this, _, _, cx| this.exit_overview(cx))
                .debug_selector(|| "worktree_overview_back".into()),
            )
            .child(
                components::Button::new(
                    "worktree_overview_refresh",
                    lang.text("Refresh", "重新整理"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, |this, _, _, cx| this.load_overview(cx))
                .debug_selector(|| "worktree_overview_refresh".into()),
            )
            .child(
                components::Button::new(
                    "worktree_activity_refresh",
                    lang.text("Recheck Orca", "重查 Orca"),
                )
                .style(components::ButtonStyle::Subtle)
                .disabled(overview.data.is_none())
                .on_click(theme, cx, |this, _, _, cx| this.check_overview_agents(cx))
                .debug_selector(|| "worktree_activity_refresh".into()),
            );
        for (filter, id, label) in [
            (0, "worktree_overview_all", lang.text("All", "全部")),
            (
                1,
                "worktree_overview_changes",
                lang.text("Changes", "有改動"),
            ),
            (2, "worktree_overview_behind", lang.text("Behind", "落後")),
            (
                3,
                "worktree_overview_conflicts",
                lang.text("Conflicts", "有衝突"),
            ),
            (
                6,
                "worktree_overview_active",
                lang.text("Active Orca", "Orca 占用中"),
            ),
            (
                7,
                "worktree_overview_unknown",
                lang.text("Unverified", "占用未確認"),
            ),
            (
                4,
                "worktree_overview_agent",
                lang.text("Finish reports", "收尾回報"),
            ),
            (
                5,
                "worktree_overview_temporary",
                lang.text("Retained targets", "保留的暫存工作樹"),
            ),
        ] {
            toolbar = toolbar.child(
                components::Button::new(id, label)
                    .style(components::ButtonStyle::Subtle)
                    .selected(overview.filter == filter)
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if let Some(page) = this.worktree_overview.as_mut() {
                            page.filter = filter;
                            cx.notify();
                        }
                    })
                    .debug_selector(move || id.into()),
            );
        }
        let page = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(toolbar)
            .child(self.workspace_search_field(cx));
        let Some(data) = &overview.data else {
            return page
                .child(
                    div()
                        .p_2()
                        .child(lang.text("Checking open repositories…", "正在檢查已開啟的儲存庫…")),
                )
                .into_any_element();
        };
        let query = self.workspace_search.read(cx).text().to_lowercase();
        let mut list = div()
            .id("worktree_overview_list")
            .track_scroll(&self.workspace_scroll)
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut visible = 0;
        let mut stale = overview.stale;
        let now = cx.background_executor().now();
        for (index, row) in data.rows.iter().enumerate() {
            if !row.source.valid(&self.state) {
                stale = true;
                continue;
            }
            let label = checkout_label(&row.tree, lang);
            let path = self.cached_path_display(&row.tree.path);
            let primary = self.cached_path_display(&row.primary);
            let agent = agent_status(&self.state, &row.tree.path, lang);
            let activity = row.activity.label(now, lang);
            let status = &row.status;
            let matches = match overview.filter {
                1 => status.dirty.is_some_and(|n| n > 0),
                2 => status.divergence.is_some_and(|d| d.behind > 0),
                3 => status.conflicts.is_some_and(|n| n > 0),
                4 => agent.is_some(),
                5 => row.retained.is_some(),
                6 => activity.kind == "active",
                7 => !matches!(activity.kind, "active" | "none"),
                _ => true,
            };
            if !matches
                || !query.split_whitespace().all(|word| {
                    label.to_lowercase().contains(word)
                        || path.to_lowercase().contains(word)
                        || primary.to_lowercase().contains(word)
                        || activity.text.to_lowercase().contains(word)
                })
            {
                continue;
            }
            let mut details = if status.available {
                status_label(
                    lang,
                    row.tree.bare,
                    row.tree.path == row.primary,
                    status.dirty,
                    status.divergence,
                )
            } else {
                lang.text("Worktree unavailable", "工作樹無法使用")
                    .to_owned()
            };
            if let Some(n) = status.conflicts.filter(|n| *n > 0) {
                details += &format!("   ⚠ {n} {}", lang.text("conflicts", "項衝突"));
            }
            let kind = activity.kind;
            let mut occupancy = activity.text;
            if let Some(agent) = agent {
                occupancy += &format!("   ·   {agent}");
            }
            let disabled = !status.available || overview.navigating;
            let selector = visible;
            let title = format!("{label}  ·  {primary}");
            let control = div()
                .id(("worktree_overview_row", index))
                .debug_selector(move || format!("worktree_overview_row_{selector}"))
                .when(!disabled, |el| {
                    el.track_focus(&keyboard::RowFocus::register(
                        &mut self.workspace_rows,
                        &mut previous,
                        &row.tree.path,
                        visible,
                        cx,
                    ))
                })
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .p_2()
                .control_interaction(
                    controls::InteractionStyle::new(theme),
                    controls::InteractionState::default().disabled(disabled),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(theme.ui_text(12.))
                                .text_color(theme.colors.accent.foreground)
                                .child(details),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.ui_text(12.))
                        .text_color(theme.colors.foreground.secondary)
                        .child(path.clone()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("worktree_activity_{kind}_{selector}"))
                        .truncate()
                        .text_size(theme.ui_text(12.))
                        .text_color(if kind == "active" {
                            theme.colors.accent.foreground
                        } else {
                            theme.colors.foreground.secondary
                        })
                        .child(occupancy.clone()),
                )
                .gitcomet_tooltip(theme, format!("{primary}\n{path}\n{occupancy}").into())
                .on_activate(
                    disabled,
                    controls::ControlActivation::ManagedFocus,
                    cx.listener(move |this, _, window, cx| {
                        this.visit_overview_row(index, window, cx)
                    }),
                );
            if let Some(target) = row.retained.clone() {
                let changed = target.changed();
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pr_2()
                        .child(div().flex_1().min_w_0().child(control))
                        .child(
                            components::Button::new(
                                format!("worktree_temp_cleanup_{index}"),
                                if changed {
                                    lang.text("Changed · kept", "已變更，保留")
                                } else {
                                    lang.text("Clean up temporary tree…", "清理暫存工作樹…")
                                },
                            )
                            .style(components::ButtonStyle::Outlined)
                            .disabled(disabled || changed)
                            .on_click(theme, cx, move |this, _, window, cx| {
                                this.confirm_retained_cleanup(target.clone(), window, cx);
                            })
                            .debug_selector(move || format!("worktree_temp_cleanup_{selector}")),
                        ),
                );
            } else {
                list = list.child(control);
            }
            visible += 1;
        }
        if visible == 0 {
            list = list.child(
                div()
                    .p_2()
                    .child(lang.text("No matching worktrees.", "沒有符合的工作樹。")),
            );
        }
        for failure in &data.failures {
            list = list.child(
                div()
                    .p_2()
                    .text_color(theme.colors.status.danger.foreground)
                    .child(failure.clone()),
            );
        }
        let summary = if stale {
            lang.text(
                "Repository list changed. Refresh to check again.",
                "儲存庫清單有變更，請重新整理。",
            )
            .to_owned()
        } else {
            match lang {
                Language::English => format!(
                    "{} repositories · {visible} worktrees · ↑↓ relative to each primary checkout · Refresh for latest status",
                    data.loaded
                ),
                Language::TraditionalChinese => format!(
                    "{} 個儲存庫 · {visible} 個工作樹 · ↑↓ 以各自主工作樹為基準 · 重新整理以取得最新狀態",
                    data.loaded
                ),
            }
        };
        page.child(
            div()
                .px_2()
                .py_1()
                .text_size(theme.ui_text(12.))
                .text_color(theme.colors.foreground.secondary)
                .child(summary),
        )
        .child(list)
        .into_any_element()
    }
}
