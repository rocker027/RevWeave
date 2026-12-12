//! Manual resolution and a fresh Git check come before optional agent dispatch.
use super::*;

pub(super) fn paused_actions(
    mut card: gpui::Div,
    run: &WorktreeFinishRun,
    item: usize,
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let run_id = run.id;
    let src = &run.sources[item];
    let ItemPhase::PausedConflict {
        site,
        stops,
        before_head,
        snapshot,
    } = &src.phase
    else {
        return card;
    };
    if run.mode == FinishMode::MergeInto && src.squash {
        card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.status.warning.foreground)
                        .child(language.text(
                            "Squash merge conflict (no MERGE_HEAD). Resolve and stage the files, then recheck. To discard this step, choose Restore this item and continue.",
                            "壓縮合併發生衝突（無 MERGE_HEAD）。解決並暫存後請重新檢查。若要放棄這一步，請選「還原此筆並繼續」。",
                        )),
                );
    }
    let site_open = site.clone();
    let ai_site = site.clone();
    let ai_head = before_head.clone();
    let ai_stops = *stops;
    let has_conflicts = !snapshot.unmerged.is_empty() || !snapshot.conflict_marker_paths.is_empty();
    if let Some(error) = &run.agent_dispatch.last_error {
        card = card.child(
            div()
                .text_color(theme.colors.status.danger.foreground)
                .child(error.clone()),
        );
    }

    card = card
        .child(div().text_size(theme.ui_text(12.0)).child(language.text(
            "Resolve and stage the files, then recheck to continue.",
            "解決衝突並暫存檔案後，點「重新檢查」繼續收尾。",
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    components::Button::new(
                        "worktree_finish_open_site",
                        language.text("Open conflict worktree", "開啟衝突工作樹"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _e, _w, cx| {
                        this.store.dispatch(Msg::OpenRepo(site_open.clone()));
                        this.close(cx);
                    })
                    .debug_selector(|| "worktree_finish_open_site".to_string()),
                )
                .child(
                    components::Button::new(
                        "worktree_finish_recheck",
                        language.text("Recheck", "重新檢查"),
                    )
                    .style(components::ButtonStyle::Filled)
                    .on_click(theme, cx, move |this, _e, _w, _cx| {
                        this.store
                            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Recheck { run_id }));
                    })
                    .debug_selector(|| "worktree_finish_recheck".to_string()),
                ),
        )
        .child(
            div()
                .border_t_1()
                .border_color(theme.colors.stroke.subtle)
                .pt_2()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("Delegate conflict resolution", "委派衝突處理")),
        );
    let mut action_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(
            components::Button::new(
                "worktree_finish_resolve_with_ai",
                language.text("Resolve with AI", "讓 AI 解決衝突"),
            )
            .style(components::ButtonStyle::Outlined)
            .disabled(src.agent_receipt_unknown || !has_conflicts)
            .on_click(theme, cx, move |this, _, _, _| {
                this.store
                    .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::ResolveWithAi {
                        run_id,
                        item,
                        site: ai_site.clone(),
                        stops: ai_stops,
                        before_head: ai_head.clone(),
                    }));
            })
            .debug_selector(|| "worktree_finish_resolve_with_ai".to_string()),
        )
        .child(
            components::Button::new(
                "worktree_finish_load_agents",
                language.text("Orca agents…", "派給 Orca agent…"),
            )
            .style(components::ButtonStyle::Outlined)
            .on_click(theme, cx, move |this, _e, _w, _cx| {
                this.store
                    .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::LoadAgents {
                        run_id,
                    }));
            })
            .debug_selector(|| "worktree_finish_load_agents".to_string()),
        );
    if src.agent_receipt_unknown {
        card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.status.warning.foreground)
                        .child(language.text(
                            "A previous agent launch receipt is uncertain or still active; fresh dispatch is disabled to prevent duplicate agents.",
                            "先前派工收據不明或代理可能仍在執行，已停用重複派工；請先檢查工作區或重新檢查 Git。",
                        )),
                );
    }
    match &run.agent_dispatch.installed {
        Loadable::Ready(agents) if !agents.is_empty() => {
            for (ix, agent) in agents.iter().enumerate() {
                let agent_id = agent.id.clone();
                let label = format!("▶ {}", agent.name);
                action_row = action_row.child(
                    components::Button::new(format!("worktree_finish_dispatch_agent_{ix}"), label)
                        .style(components::ButtonStyle::Outlined)
                        .disabled(src.agent_receipt_unknown || !has_conflicts)
                        .on_click(theme, cx, move |this, _e, _w, _cx| {
                            this.store.dispatch(Msg::WorktreeFinish(
                                WorktreeFinishMsg::DispatchAgent {
                                    run_id,
                                    agent_id: agent_id.clone(),
                                },
                            ));
                        })
                        .debug_selector(move || format!("worktree_finish_dispatch_agent_{ix}")),
                );
            }
        }
        Loadable::Loading => {
            action_row = action_row.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(language.text("Querying Orca…", "查詢 Orca agent 中…")),
            );
        }
        Loadable::Error(_) | Loadable::Ready(_) => {
            if matches!(
                run.agent_dispatch.availability,
                Some(AgentDispatchAvailability::NotFound)
            ) {
                card = card.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(language.text(
                            "Orca CLI not found — resolve conflicts manually in tab.",
                            "找不到 Orca CLI，請在分頁手動解決衝突。",
                        )),
                );
            }
        }
        Loadable::NotLoaded => {}
    }

    card.child(action_row)
}

pub(super) fn restore(
    run_id: WorktreeFinishRunId,
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> impl IntoElement {
    components::Button::new(
        "worktree_finish_skip",
        language.text("Restore this item and continue", "還原此筆並繼續"),
    )
    .style(components::ButtonStyle::Danger)
    .on_click(theme, cx, move |this, _e, _w, _cx| {
        this.store
            .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::SkipItem { run_id }));
    })
    .debug_selector(|| "worktree_finish_skip".to_string())
}
