use super::*;

type Key = (RepoId, u64);

pub(in crate::view) struct Panel {
    request: Arc<SequencerRepair>,
    result: Option<Result<Arc<RepairReport>, String>>,
    expanded: bool,
    revision: Arc<()>,
}

impl GitCometView {
    pub(in crate::view) fn show_sequencer_report(
        &mut self,
        key: Key,
        request: Arc<SequencerRepair>,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self
            .state
            .repos
            .iter()
            .any(|r| (r.id, r.lifetime()) == key && r.spec.workdir == request.workdir())
        {
            return;
        }
        self.repair_reports.insert(
            key,
            Panel {
                request,
                result: None,
                expanded: true,
                revision: Arc::new(()),
            },
        );
        self.recheck_sequencer_report(key, None, cx);
    }

    fn recheck_sequencer_report(
        &mut self,
        key: Key,
        inspection: Option<Inspect>,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(panel) = self.repair_reports.get_mut(&key) else {
            return;
        };
        if let Some(open) = &inspection
            && !matches!(&panel.result, Some(Ok(current)) if Arc::ptr_eq(current, &open.report))
        {
            return;
        }
        let revision = Arc::new(());
        panel.revision = revision.clone();
        panel.result = None;
        panel.expanded = true;
        let request = panel.request.clone();
        let store = self.store.clone();
        let nav = self.active_repo().map(|r| r.navigation.canvas_requests);
        let read = cx.background_spawn(async move { request.recheck(&store).map(Arc::new) });
        cx.notify();
        let handle = self.window_handle;
        cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = handle.update(cx, |_, window, app| {
                let _ = view.update(app, |root, cx| {
                    let Some(panel) = root.repair_reports.get_mut(&key) else {
                        return;
                    };
                    if !Arc::ptr_eq(&panel.revision, &revision) {
                        return;
                    }
                    let open = inspection.filter(|open| {
                        panel.expanded && result.as_ref().is_ok_and(|r| *r == open.report)
                    });
                    panel.result = Some(result);
                    cx.notify();
                    let Some(msg) = open.and_then(|o| o.selection(key.0)) else {
                        return;
                    };
                    let current = |r: &RepoState| {
                        (r.id, r.lifetime()) == key && Some(r.navigation.canvas_requests) == nav
                    };
                    let state = root.store.snapshot();
                    if root.window_gated
                        || root.finish_workspace_is_open(cx)
                        || root.main_slot() != repository_views::MainSlot::History
                        || !root.active_repo().is_some_and(current)
                        || state.active_repo != Some(key.0)
                        || !state.repos.iter().any(current)
                    {
                        return;
                    }
                    if let Some(panel) = root.repair_reports.get_mut(&key) {
                        panel.expanded = false;
                    }
                    root.review_local_changes(key.0, window, cx);
                    root.store.dispatch(msg);
                });
            });
        })
        .detach();
    }

    pub(in crate::view) fn with_sequencer_report(
        &mut self,
        main: AnyElement,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        self.repair_reports.retain(|key, _| {
            self.state
                .repos
                .iter()
                .any(|r| (r.id, r.lifetime()) == *key)
        });
        let Some(repo) = self.active_repo() else {
            return main;
        };
        let key = (repo.id, repo.lifetime());
        let Some(panel) = self.repair_reports.get(&key) else {
            return main;
        };
        if self.main_slot() != repository_views::MainSlot::History
            || self.review_notes.is_open()
            || self.window_gated
        {
            return main;
        }
        let lang = Language::current(cx);
        let theme = self.theme;
        let revision = panel.revision.clone();
        let mut bar = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.ui_text(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!(
                        "{} · {} {}",
                        lang.text("Conflict report", "衝突報告"),
                        panel.request.operation(),
                        panel.request.commit().short()
                    )),
            );
        for (id, label) in [
            (
                "repair_toggle",
                if panel.expanded {
                    lang.text("Collapse", "收合")
                } else {
                    lang.text("Show", "展開")
                },
            ),
            ("repair_recheck", lang.text("Recheck Git", "重新檢查 Git")),
            ("repair_close", lang.text("Close", "關閉")),
        ] {
            let token = revision.clone();
            bar = bar.child(
                components::Button::new(id, label)
                    .style(components::ButtonStyle::Subtle)
                    .disabled(id == "repair_recheck" && panel.result.is_none())
                    .on_click(theme, cx, move |root, _, _, cx| {
                        if root.active_repo().map(|r| (r.id, r.lifetime())) != Some(key) {
                            return;
                        }
                        let Some(panel) = root
                            .repair_reports
                            .get_mut(&key)
                            .filter(|p| Arc::ptr_eq(&p.revision, &token))
                        else {
                            return;
                        };
                        match id {
                            "repair_recheck" => root.recheck_sequencer_report(key, None, cx),
                            "repair_toggle" => panel.expanded = !panel.expanded,
                            _ => {
                                root.repair_reports.remove(&key);
                            }
                        }
                        cx.notify();
                    })
                    .debug_selector(move || id.into()),
            );
        }
        let mut report = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap_1()
            .p_2()
            .border_b_1()
            .border_color(theme.colors.stroke.subtle)
            .child(bar);
        if panel.expanded {
            report = match &panel.result {
                None => report.child(lang.text("Checking Git…", "正在檢查 Git…")),
                Some(Err(error)) => report.child(
                    div()
                        .debug_selector(|| "repair_unverified".into())
                        .text_color(theme.colors.status.warning.foreground)
                        .child(error.clone()),
                ),
                Some(Ok(result)) => report.child(render(
                    result.clone(),
                    theme,
                    lang,
                    cx,
                    move |root, open, _, cx| {
                        if root.active_repo().map(|r| (r.id, r.lifetime())) == Some(key) {
                            root.recheck_sequencer_report(key, Some(open), cx);
                        }
                    },
                )),
            };
        }
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .child(report)
            .child(div().flex().flex_1().min_w_0().min_h_0().child(main))
            .into_any_element()
    }
}
