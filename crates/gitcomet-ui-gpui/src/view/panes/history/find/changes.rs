//! A separate on-demand Git search. The regular find bar continues to own
//! metadata matching and its keyboard navigation.
use super::*;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use gitcomet_core::history_find::{ChangeMatch, ChangeQuery, ChangeResults};
use gitcomet_core::services::CancellationToken;

pub(super) struct Search {
    path: Entity<components::TextInput>,
    _subscription: gpui::Subscription,
    mode: ChangeMatch,
    all: bool,
    run: Option<Run>,
}

struct Run {
    repo: RepoId,
    lifetime: u64,
    query: ChangeQuery,
    token: Arc<CancellationToken>,
    result: Option<Result<ChangeResults, String>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

impl Search {
    fn query(&self, input: &Entity<components::TextInput>, cx: &App) -> ChangeQuery {
        let path = self.path.read(cx).text();
        ChangeQuery {
            text: input.read(cx).text().to_owned(),
            path: (!path.is_empty()).then(|| path.into()),
            mode: self.mode,
            all_local_branches: self.all,
        }
    }
}

impl HistoryView {
    pub(super) fn open_change_search(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.stop_history_find_request();
        self.set_history_find_query("", false);
        let Some(find) = self.find.as_mut().filter(|f| f.open) else {
            return;
        };
        find.settling = None;
        let path = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: text(
                        cx,
                        "Optional file or directory · relative to repo",
                        "選填檔案或目錄，使用儲存庫相對路徑",
                    )
                    .into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });
        let subscription = cx.observe_in(&path, window, |this, path, window, cx| {
            let (escape, enter) = path.update(cx, |input, _| {
                (input.take_escape_pressed(), input.take_enter_pressed())
            });
            if escape {
                this.close_history_find(window, cx);
            } else {
                this.change_search_input(enter, cx);
            }
        });
        find.changes = Some(Search {
            path,
            _subscription: subscription,
            mode: ChangeMatch::ChangedLines,
            all: false,
            run: None,
        });
        self.focus_history_find_input(window, cx);
        cx.notify();
    }

    pub(in crate::view::panes::history) fn end_change_search(
        &mut self,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.changes.take().is_some() {
            let value = find.input.read(cx).text().to_owned();
            self.set_history_find_query(&value, false);
            cx.notify();
        }
    }

    pub(super) fn change_search_input(&mut self, submit: bool, cx: &mut gpui::Context<Self>) {
        let Some((id, lifetime)) = self.active_repo().map(|r| (r.id, r.lifetime())) else {
            return;
        };
        let Some(find) = self.find.as_mut().filter(|f| f.open) else {
            return;
        };
        let Some(search) = &mut find.changes else {
            return;
        };
        let query = search.query(&find.input, cx);
        if !submit {
            if search.run.as_ref().is_some_and(|r| r.query != query) {
                search.run = None;
                cx.notify();
            }
            return;
        }
        let token = Arc::new(CancellationToken::new());
        search.run = Some(Run {
            repo: id,
            lifetime,
            query: query.clone(),
            token: token.clone(),
            result: None,
        });
        let store = self.store.clone();
        let cancel = token.clone();
        let task = cx.background_spawn(async move {
            let repo = store
                .repository(id, lifetime)
                .ok_or_else(|| "Repository unavailable".to_string())?;
            repo.search_changes(&query, &cancel)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !this
                    .active_repo()
                    .is_some_and(|r| r.id == id && r.lifetime() == lifetime)
                {
                    return;
                }
                if let Some(run) = this
                    .find
                    .as_mut()
                    .and_then(|f| f.changes.as_mut())
                    .and_then(|s| s.run.as_mut())
                    .filter(|r| Arc::ptr_eq(&r.token, &token))
                {
                    run.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn change_search_mut(&mut self) -> Option<&mut Search> {
        self.find.as_mut()?.changes.as_mut()
    }

    fn choose_change(
        &mut self,
        token: &Arc<CancellationToken>,
        ix: usize,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(find) = &self.find else { return };
        let Some(search) = &find.changes else { return };
        let Some(run) = &search.run else { return };
        if !Arc::ptr_eq(token, &run.token)
            || run.query != search.query(&find.input, cx)
            || !self
                .active_repo()
                .is_some_and(|r| r.id == run.repo && r.lifetime() == run.lifetime)
        {
            return;
        }
        let Some(row) = run
            .result
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(|r| r.commits.get(ix))
        else {
            return;
        };
        let (repo_id, commit) = (run.repo, row.id.clone());
        self.close_history_find(window, cx);
        self.store.dispatch(Msg::RevealCommit {
            repo_id,
            reference: commit.clone(),
        });
        self.request_reveal_commit(
            repo_id,
            commit,
            Some(gitcomet_core::domain::LogScope::AllBranches),
            cx,
        );
    }

    pub(super) fn change_search_panel(
        &self,
        search: &Search,
        input: Entity<components::TextInput>,
        gutter: Pixels,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let lang = Language::current(cx);
        let ui =
            ui_scale::UiScale::from_percent(self.ui_scale_percent).with_appearance(theme.metrics);
        input.update(cx, |i, cx| {
            i.set_placeholder(
                lang.text("Literal text · case sensitive", "按原文搜尋，區分大小寫"),
                cx,
            )
        });
        let mut controls = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .flex_none()
            .child(
                components::Button::new("changes_metadata", lang.text("Commits", "提交"))
                    .style(components::ButtonStyle::Subtle)
                    .on_click(theme, cx, |this, _, window, cx| {
                        this.end_change_search(cx);
                        this.focus_history_find_input(window, cx);
                    })
                    .debug_selector(|| "changes_metadata".into()),
            );
        for (mode, key, label) in [
            (
                ChangeMatch::ChangedLines,
                "changes_lines",
                lang.text("Changed lines", "異動行"),
            ),
            (
                ChangeMatch::OccurrenceCount,
                "changes_count",
                lang.text("Count changed", "出現次數變化"),
            ),
        ] {
            controls = controls.child(
                components::Button::new(key, label)
                    .style(components::ButtonStyle::Subtle)
                    .selected(search.mode == mode)
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if let Some(search) = this.change_search_mut() {
                            search.mode = mode;
                            this.change_search_input(false, cx);
                            cx.notify();
                        }
                    })
                    .debug_selector(move || key.into()),
            );
        }
        let scope = if search.all {
            lang.text("All local branches", "所有本機分支")
        } else {
            "HEAD"
        };
        controls = controls.child(
            components::Button::new("changes_scope", format!("{scope} ⇄"))
                .on_click(theme, cx, |this, _, _, cx| {
                    if let Some(search) = this.change_search_mut() {
                        search.all = !search.all;
                        this.change_search_input(false, cx);
                        cx.notify();
                    }
                })
                .debug_selector(|| "changes_scope".into()),
        );
        let loading = search.run.as_ref().is_some_and(|run| run.result.is_none());
        let go = if loading {
            lang.text("Cancel", "取消")
        } else {
            lang.text("Search", "搜尋")
        };
        let mut panel = div()
            .id("history_find")
            .debug_selector(|| "history_change_search".into())
            .absolute()
            .top(ui.px(FIND_BAR_TOP_GAP_PX))
            .left(ui.px(FIND_BAR_RIGHT_GAP_PX))
            .right(gutter + ui.px(FIND_BAR_RIGHT_GAP_PX))
            .max_h(relative(0.92))
            .bg(theme.colors.surface.raised)
            .occlude()
            .rounded_md()
            .border_1()
            .border_color(theme.colors.stroke.subtle)
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .min_h_0()
            .overflow_y_scroll()
            .child(controls)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .border_b_1()
                            .border_color(theme.colors.stroke.subtle)
                            .child(input),
                    )
                    .child(
                        components::Button::new("changes_go", go)
                            .style(components::ButtonStyle::Filled)
                            .on_click(theme, cx, move |this, _, _, cx| {
                                if loading {
                                    if let Some(s) = this.change_search_mut() {
                                        s.run = None;
                                        cx.notify();
                                    }
                                } else {
                                    this.change_search_input(true, cx);
                                }
                            })
                            .debug_selector(|| "changes_go".into()),
                    )
                    .child(
                        components::Button::new("changes_close", lang.text("Close", "關閉"))
                            .style(components::ButtonStyle::Subtle)
                            .on_click(theme, cx, |this, _, window, cx| {
                                this.close_history_find(window, cx)
                            })
                            .debug_selector(|| "changes_close".into()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "changes_path".into())
                    .child(search.path.clone()),
            );
        let Some(run) = &search.run else {
            return panel.into_any_element();
        };
        match &run.result {
            None => panel = panel.child(lang.text("Searching history…", "正在搜尋歷史…")),
            Some(Err(e)) => {
                panel = panel.child(
                    div()
                        .debug_selector(|| "changes_error".into())
                        .child(e.clone()),
                )
            }
            Some(Ok(result)) => {
                let suffix = if result.truncated {
                    lang.text(" · refine to see more", "，請縮小範圍")
                } else {
                    ""
                };
                panel = panel.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .debug_selector(|| "changes_total".into())
                        .child(format!(
                            "{} {}{suffix}",
                            result.commits.len(),
                            lang.text("commits", "筆提交")
                        )),
                );
                for (ix, row) in result.commits.iter().enumerate() {
                    let token = run.token.clone();
                    panel = panel.child(
                        div()
                            .id(("changes_match", ix))
                            .debug_selector(move || format!("changes_match_{ix}"))
                            .flex_none()
                            .py_1()
                            .px_1()
                            .rounded_sm()
                            .truncate()
                            .text_sm()
                            .control_interaction(
                                controls::InteractionStyle::new(theme),
                                controls::InteractionState::default(),
                            )
                            .child(format!("{}  {}", row.id.short(), row.subject))
                            .on_activate(
                                false,
                                controls::ControlActivation::PreserveFocus,
                                cx.listener(move |this, _, window, cx| {
                                    this.choose_change(&token, ix, window, cx)
                                }),
                            ),
                    );
                }
            }
        }
        panel.into_any_element()
    }
}
