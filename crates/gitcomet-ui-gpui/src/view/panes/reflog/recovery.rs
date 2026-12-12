//! Session journal and recent HEAD snapshots. Only the top entry of each
//! stack can run. Historical entries can be compared or rescued as branches.
use super::*;
use crate::localization::Language;
use gitcomet_state::model::{GitUndoBlock, GitUndoDirection};

fn blocked(
    state: &AppState,
    repo: &RepoState,
    direction: GitUndoDirection,
    lang: Language,
) -> Option<&'static str> {
    if !state.git_runtime.is_available() {
        return Some(lang.text("Git unavailable", "Git 無法使用"));
    }
    if state.worktree_finish_blocks_workdir_mutation(repo.id)
        || repo.git_undo.next(direction).is_some_and(|e| {
            e.changes
                .iter()
                .any(|c| state.worktree_finish_protects_branch(repo.id, &c.reference))
        })
    {
        return Some(lang.text("Protected by Worktree Finish", "工作樹收尾進行中"));
    }
    repo.git_undo_block(direction).map(|block| match lang {
        Language::English => block.reason(),
        Language::TraditionalChinese => match block {
            GitUndoBlock::Nothing(_) => "沒有可執行的紀錄",
            GitUndoBlock::Busy => "請等待目前的 Git 操作完成",
            GitUndoBlock::Loading => "儲存庫尚未載入完成",
            GitUndoBlock::NotCheckedOut(_) => "請先簽出此操作變更的分支",
            GitUndoBlock::CheckedOutElsewhere(_) => "其他工作樹已簽出此分支",
            GitUndoBlock::DeletesCheckedOut(_) => "此動作會刪除已簽出的分支",
        },
    })
}

impl ReflogPaneView {
    pub(super) fn recovery_tab(&self, id: RepoId, cx: &mut gpui::Context<Self>) -> AnyElement {
        let lang = Language::current(cx);
        let active = self.panels[&id].page == Page::Recovery;
        components::Button::new("history_recovery", lang.text("Recovery", "復原中心"))
            .style(components::ButtonStyle::Subtle)
            .selected(active)
            .on_click(self.theme, cx, move |this, _, _, cx| {
                if let Some(panel) = this.panels.get_mut(&id) {
                    panel.page = if active { Page::Reflog } else { Page::Recovery };
                    cx.notify();
                }
            })
            .debug_selector(|| "history_recovery".into())
            .into_any_element()
    }

    fn rescue_action(
        &self,
        repo_id: RepoId,
        id: &CommitId,
        key: String,
        label: &str,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let target = id.clone();
        components::Button::new(key.clone(), format!("{label} {}…", id.short()))
            .style(components::ButtonStyle::Subtle)
            .on_click(self.theme, cx, move |this, e, window, cx| {
                this.open_popover_at(
                    super::checkpoints::rescue_prompt(repo_id, &target),
                    e.position(),
                    window,
                    cx,
                );
            })
            .debug_selector(move || key.clone())
            .into_any_element()
    }

    pub(super) fn recovery_view(
        &self,
        repo: &RepoState,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let id = repo.id;
        let lifetime = repo.lifetime();
        let lang = Language::current(cx);
        let theme = self.theme;
        let query = &self.panels[&id].query;
        let caption = |s: &'static str| {
            div()
                .flex_none()
                .px_2()
                .py_1()
                .text_size(theme.ui_text(12.))
                .text_color(theme.colors.foreground.secondary)
                .child(s)
        };
        let mut body=div().id(("recovery_history",id.0)).flex_1().min_h_0().overflow_y_scroll()
            .child(caption(lang.text("This session · Only the latest undo and redo are available. Rescue opens a branch prompt.","本次工作階段 · 僅能復原或重做各自的最新一筆。救援會開啟建立分支視窗。")));
        let mut shown = 0;
        for (direction, verb, key) in [
            (
                GitUndoDirection::Undo,
                lang.text("Undo", "復原"),
                "recovery_undo",
            ),
            (
                GitUndoDirection::Redo,
                lang.text("Redo", "重做"),
                "recovery_redo",
            ),
        ] {
            for (index, (entry_id, entry)) in repo.git_undo.entries(direction).enumerate() {
                if !query.is_empty()
                    && !entry.label.to_lowercase().contains(query)
                    && !entry.changes.iter().any(|c| {
                        c.reference.to_lowercase().contains(query)
                            || c.before
                                .iter()
                                .chain(&c.after)
                                .any(|s| s.as_ref().contains(query))
                    })
                {
                    continue;
                }
                shown += 1;
                let mut title = div().flex().items_center().gap_2().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.label.clone()),
                );
                if index == 0 {
                    let reason = blocked(&self.state, repo, direction, lang);
                    title = title
                        .when_some(reason, |row, why| row.child(caption(why)))
                        .child(
                            components::Button::new(key, verb)
                                .style(components::ButtonStyle::Outlined)
                                .disabled(reason.is_some())
                                .on_click(theme, cx, move |this, _, _, _| {
                                    this.store.dispatch(Msg::RecoverGitOperation {
                                        repo_id: id,
                                        lifetime,
                                        direction,
                                        entry_id,
                                    });
                                })
                                .debug_selector(move || key.to_string()),
                        );
                } else {
                    title = title.child(caption(if direction == GitUndoDirection::Undo {
                        lang.text("Earlier operation", "較早的操作")
                    } else {
                        lang.text("Undone", "已復原")
                    }));
                }
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.colors.stroke.subtle)
                    .child(title);
                for (i, change) in entry.changes.iter().enumerate() {
                    let key = format!("recovery_{entry_id}_{i}");
                    let mut row = div().flex().flex_wrap().gap_1().items_center().child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(change.reference.clone()),
                    );
                    if let Some(before) = &change.before {
                        row = row.child(self.rescue_action(
                            id,
                            before,
                            format!("{key}_before"),
                            lang.text("Rescue before", "救援變更前"),
                            cx,
                        ));
                    }
                    if let Some(after) = &change.after {
                        row = row.child(self.rescue_action(
                            id,
                            after,
                            format!("{key}_after"),
                            lang.text("Rescue after", "救援變更後"),
                            cx,
                        ));
                    }
                    if let Some((from, to)) = change.before.clone().zip(change.after.clone()) {
                        row = row.child(
                            components::Button::new(
                                format!("{key}_compare"),
                                lang.text("Compare", "比較"),
                            )
                            .style(components::ButtonStyle::Subtle)
                            .on_click(theme, cx, move |this, _, window, cx| {
                                this.compare_snapshot(id, from.clone(), to.clone(), window, cx);
                            })
                            .debug_selector(move || format!("{key}_compare")),
                        );
                    }
                    card = card.child(row);
                }
                body = body.child(card);
            }
        }
        if shown == 0 {
            body = body.child(caption(if query.is_empty() {
                lang.text(
                    "No undoable operations in this session. Check the HEAD history below.",
                    "本次沒有可復原的操作，可查看下方 HEAD 歷史。",
                )
            } else {
                lang.text("No matching journal entries.", "沒有符合的操作紀錄。")
            }));
        }
        body = body.child(caption(lang.text(
            "Recent HEAD snapshots · Up to 30 matches. Open Reflog for the full list.",
            "最近的 HEAD 快照 · 顯示最多 30 筆符合項目，完整清單請開啟 Reflog。",
        )));
        match &repo.reflog {
            Loadable::Ready(entries) => {
                let mut count = 0;
                for entry in entries
                    .iter()
                    .filter(|r| reflog_entry_matches(r, query))
                    .take(30)
                {
                    count += 1;
                    let label = format!("{}   {}", entry.selector, entry.message);
                    let row = div()
                        .flex()
                        .items_center()
                        .px_2()
                        .gap_1()
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(self.rescue_action(
                            id,
                            &entry.new_id,
                            format!("recovery_snapshot_{}", entry.index),
                            lang.text("Rescue", "救援"),
                            cx,
                        ));
                    body = body.child(row);
                }
                if count == 0 {
                    body = body.child(caption(
                        lang.text("No matching snapshots.", "沒有符合的快照。"),
                    ));
                }
            }
            Loadable::Error(error) => {
                body = body.child(
                    div()
                        .px_2()
                        .text_color(theme.colors.status.danger.foreground)
                        .child(error.clone()),
                )
            }
            _ => body = body.child(caption(lang.text("Loading…", "載入中…"))),
        }
        body.into_any_element()
    }
}
