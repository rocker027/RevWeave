//! Preview integration into the active linked checkout before running Git.
mod commits;
mod review;
pub(super) use commits::CommitList;

use super::*;
use gitcomet_core::domain::Worktree;
use gitcomet_core::services::CancellationToken;
use gitcomet_core::worktree_sync::{
    WorktreeSyncBase as Base, WorktreeSyncPreview, WorktreeSyncStrategy as Strategy,
};

pub(super) struct Draft {
    repo_id: RepoId,
    lifetime: u64,
    list_revision: u64,
    base: Base,
    upstream: Option<String>,
    preview: Loadable<Arc<WorktreeSyncPreview>>,
    incoming: Option<Vec<(String, String)>>,
    cancellation: CancellationToken,
    _request: gpui::Task<()>,
    strategy: Option<Strategy>,
    strategy_focus: Vec<FocusHandle>,
}

impl Drop for Draft {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

fn active_linked_checkout(repo: &RepoState) -> Option<&Worktree> {
    repo.worktrees.ready()?.iter().skip(1).find(|tree| {
        tree.path == repo.spec.workdir && !tree.bare && !tree.detached && tree.branch.is_some()
    })
}

fn short_ref(name: &str) -> &str {
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/remotes/"))
        .unwrap_or(name)
}

fn strategy_label(strategy: Strategy, language: Language) -> &'static str {
    match strategy {
        Strategy::FastForward => language.text("Fast-forward only", "僅快轉"),
        Strategy::Rebase => language.text("Rebase", "變基"),
        Strategy::Merge => language.text("Merge", "合併"),
    }
}

#[cfg(test)]
type SyncChoices<'a> = (Strategy, Strategy, &'a [(String, String)]);

impl SidebarPaneView {
    #[cfg(test)]
    pub(in crate::view) fn sync_choices_for_test(&self) -> Option<SyncChoices<'_>> {
        let draft = self.worktree_sync.as_ref()?;
        Some((
            draft.preview.ready()?.recommended?,
            draft.strategy?,
            draft.incoming.as_deref()?,
        ))
    }

    pub(in crate::view) fn preview_primary_sync(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.preview_worktree_sync(Base::Primary, cx);
        window.focus(&self.sidebar_focus, cx);
    }

    pub(super) fn worktree_sync_entry(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let repo = self.active_repo()?;
        let tree = active_linked_checkout(repo)?;
        let available = self
            .worktree_workspace_status
            .get(&tree.path)
            .is_some_and(|status| status.available);
        Some(
            components::Button::new(
                "worktree_sync_open",
                text(cx, "Sync with primary…", "與主工作樹同步…"),
            )
            .style(components::ButtonStyle::Outlined)
            .disabled(!available || repo.git_operation_in_flight())
            .on_click(theme, cx, |pane, _, window, cx| {
                pane.preview_primary_sync(window, cx);
            })
            .debug_selector(|| "worktree_sync_open".to_owned())
            .w_full()
            .into_any_element(),
        )
    }

    pub(super) fn reconcile_worktree_sync(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(draft) = self.worktree_sync.as_ref() else {
            return;
        };
        let Some(repo) = self.active_repo().filter(|repo| {
            repo.id == draft.repo_id
                && repo.lifetime() == draft.lifetime
                && active_linked_checkout(repo).is_some()
        }) else {
            self.worktree_sync = None;
            cx.notify();
            return;
        };
        if repo.worktrees_rev != draft.list_revision {
            self.preview_worktree_sync(draft.base, cx);
        }
    }

    pub(super) fn cancel_worktree_sync(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if self.worktree_sync.take().is_none() {
            return false;
        }
        window.focus(&self.sidebar_focus, cx);
        cx.notify();
        true
    }

    fn preview_worktree_sync(&mut self, base: Base, cx: &mut gpui::Context<Self>) {
        let Some(repo) = self
            .active_repo()
            .filter(|repo| active_linked_checkout(repo).is_some())
        else {
            return;
        };
        let repo_id = repo.id;
        let lifetime = repo.lifetime();
        let list_revision = repo.worktrees_rev;
        let upstream = self
            .worktree_sync
            .as_ref()
            .and_then(|draft| draft.upstream.clone());
        let previous_strategy = self
            .worktree_sync
            .as_ref()
            .filter(|draft| draft.base == base)
            .and_then(|draft| draft.strategy);
        let store = self.store.clone();
        let unavailable = text(cx, "The checkout is no longer open.", "這個工作樹已關閉。");
        let cancellation = CancellationToken::new();
        let token = cancellation.clone();
        let read = cx.background_spawn(async move {
            let preview = store
                .repository(repo_id, lifetime)
                .ok_or_else(|| unavailable.to_owned())?
                .preview_worktree_sync(base)
                .map_err(|err| err.to_string())?;
            let incoming = worktree_workspace_status::incoming_commits(&preview, &token);
            Ok::<_, String>((Arc::new(preview), incoming))
        });
        // Replacing the draft drops its foreground task. A slow read for a
        // previous checkout or source can never publish into the new panel.
        let request = cx.spawn(async move |pane, cx| {
            let result = read.await;
            let _ = pane.update(cx, |pane, cx| {
                let Some(draft) = pane.worktree_sync.as_mut() else {
                    return;
                };
                if let Ok((preview, _)) = &result {
                    draft.upstream.clone_from(&preview.upstream_ref);
                    draft.strategy_focus = preview
                        .available
                        .iter()
                        .map(|_| cx.focus_handle())
                        .collect();
                    draft.strategy = previous_strategy
                        .filter(|s| preview.available.contains(s))
                        .or(preview.recommended);
                }
                draft.preview = match result {
                    Ok((preview, incoming)) => {
                        draft.incoming = incoming;
                        Loadable::Ready(preview)
                    }
                    Err(reason) => Loadable::Error(reason),
                };
                cx.notify();
            });
        });
        self.worktree_sync = Some(Draft {
            repo_id,
            lifetime,
            list_revision,
            base,
            upstream,
            preview: Loadable::Loading,
            incoming: None,
            cancellation,
            _request: request,
            strategy: None,
            strategy_focus: Vec::new(),
        });
        cx.notify();
    }

    pub(super) fn step_sync_strategy(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(draft) = self.worktree_sync.as_mut() else {
            return false;
        };
        let Some(preview) = draft.preview.ready() else {
            return false;
        };
        let focused = draft
            .strategy_focus
            .iter()
            .position(|focus| focus.is_focused(window));
        if focused.is_none() && !self.sidebar_focus.is_focused(window) {
            return false;
        }
        let Some(index) = focused.or_else(|| {
            preview
                .available
                .iter()
                .position(|s| Some(*s) == draft.strategy)
        }) else {
            return false;
        };
        let next = match key {
            "left" => index.saturating_sub(1),
            "right" => (index + 1).min(preview.available.len() - 1),
            _ => return false,
        };
        draft.strategy = Some(preview.available[next]);
        window.focus(&draft.strategy_focus[next], cx);
        cx.notify();
        true
    }

    fn confirm_worktree_sync(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(draft) = self.worktree_sync.as_ref() else {
            return;
        };
        let (Loadable::Ready(preview), Some(strategy)) = (&draft.preview, draft.strategy) else {
            return;
        };
        if !self.workspace_visible(cx)
            || !self.active_repo().is_some_and(|repo| {
                repo.id == draft.repo_id
                    && repo.lifetime() == draft.lifetime
                    && repo.spec.workdir == preview.worktree
                    && repo.worktrees_rev == draft.list_revision
                    && !repo.git_operation_in_flight()
            })
            || !preview.available.contains(&strategy)
            || draft.incoming.is_none()
            || preview.blocked_reason.is_some()
            || preview.behind == 0
        {
            return;
        }
        let preview = Arc::clone(preview);
        let repo_id = draft.repo_id;
        let lifetime = draft.lifetime;
        let root = self.root_view.clone();
        self.worktree_sync = None;
        cx.notify();
        cx.defer(move |cx| {
            let _ = root.update(cx, |root, cx| {
                if root
                    .active_repo()
                    .is_some_and(|repo| repo.id == repo_id && repo.lifetime() == lifetime)
                    && root.sidebar_pane.read(cx).workspace_visible(cx)
                {
                    root.start_worktree_sync(repo_id, preview, strategy, cx);
                }
            });
        });
    }

    pub(super) fn render_worktree_sync(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let draft = self.worktree_sync.as_ref()?;
        let repo = self.active_repo()?;
        let language = Language::current(cx);
        let checkout = self.cached_path_display(&repo.spec.workdir);
        let mut body = div()
            .id("worktree_sync_scroll")
            .min_w_0()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .text_size(theme.ui_text(13.0));
        let mut sources = div().flex().flex_wrap().gap_1();
        for (base, id, label) in [
            (
                Base::Primary,
                "worktree_sync_source_primary",
                language.text("Primary branch", "主工作樹分支"),
            ),
            (
                Base::Upstream,
                "worktree_sync_source_upstream",
                language.text("Tracking branch", "上游追蹤分支"),
            ),
        ] {
            let hint = match base {
                Base::Primary => language
                    .text(
                        "Use the branch checked out in the primary worktree.",
                        "以主工作樹目前所在的分支為基準。",
                    )
                    .to_owned(),
                Base::Upstream => match draft.upstream.as_deref().map(short_ref) {
                    Some(name) => match language {
                        Language::English => {
                            format!("Use the locally available tracking branch {name}.")
                        }
                        Language::TraditionalChinese => {
                            format!("使用本機已有的上游追蹤分支 {name}。")
                        }
                    },
                    None if matches!(draft.preview, Loadable::Ready(_)) => language
                        .text(
                            "The primary branch has no upstream.",
                            "主工作樹分支尚未設定上游。",
                        )
                        .to_owned(),
                    None => label.to_owned(),
                },
            };
            sources = sources.child(
                components::Button::new(id, label)
                    .style(components::ButtonStyle::Outlined)
                    .selected(draft.base == base)
                    .disabled(
                        base == Base::Upstream && draft.upstream.is_none() && draft.base != base,
                    )
                    .on_click(theme, cx, move |pane, _, _, cx| {
                        if pane
                            .worktree_sync
                            .as_ref()
                            .is_some_and(|draft| draft.base != base)
                        {
                            pane.preview_worktree_sync(base, cx);
                        }
                    })
                    .debug_selector(move || id.to_owned())
                    .gitcomet_tooltip(theme, hint.into()),
            );
        }
        body = body
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(language.text("Sync source", "同步來源")),
            )
            .child(sources)
            .when(draft.base == Base::Upstream, |body| {
                body.child(
                    div()
                        .text_size(theme.ui_text(12.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(language.text(
                            "Using the locally stored tracking branch. No fetch is performed.",
                            "使用本機記錄的上游追蹤分支，本次不會抓取遠端更新。",
                        )),
                )
            });
        body = body.child(
            div()
                .id("worktree_sync_destination_path")
                .min_w_0()
                .truncate()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(checkout.clone())
                .gitcomet_tooltip(theme, checkout),
        );

        let preview = draft.preview.ready();
        let can_confirm = preview.is_some_and(|p| {
            draft.incoming.is_some()
                && p.blocked_reason.is_none()
                && p.behind > 0
                && draft.strategy.is_some_and(|s| p.available.contains(&s))
        }) && !repo.git_operation_in_flight();
        if matches!(draft.preview, Loadable::Loading) {
            body = body.child(language.text(
                "Checking commits and local changes…",
                "正在檢查提交與本機改動…",
            ));
        } else if let Some(preview) = preview {
            body = body.child(self.sync_preview_details(preview, draft, theme, language, cx));
        } else if let Loadable::Error(reason) = &draft.preview {
            body = body.child(
                div()
                    .child(language.text("Could not preview this sync.", "無法預覽這次同步。"))
                    .child(div().child(reason.clone())),
            );
        }
        if !matches!(draft.preview, Loadable::Loading) {
            let base = draft.base;
            body = body.child(
                components::Button::new(
                    "worktree_sync_retry",
                    if preview.is_some() {
                        language.text("Refresh preview", "更新預覽")
                    } else {
                        language.text("Retry", "重試")
                    },
                )
                .on_click(theme, cx, move |pane, _, _, cx| {
                    pane.preview_worktree_sync(base, cx)
                })
                .debug_selector(|| "worktree_sync_retry".to_owned()),
            );
        }
        Some(
            div()
                .id("worktree_sync_panel")
                .debug_selector(|| "worktree_sync_panel".to_owned())
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(body)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .justify_end()
                        .gap_1()
                        .p_2()
                        .border_t_1()
                        .border_color(theme.colors.stroke.default)
                        .child(
                            components::Button::new(
                                "worktree_sync_cancel",
                                language.text("Cancel", "取消"),
                            )
                            .on_click(theme, cx, |pane, _, window, cx| {
                                pane.cancel_worktree_sync(window, cx);
                            })
                            .debug_selector(|| "worktree_sync_cancel".to_owned()),
                        )
                        .child(
                            components::Button::new(
                                "worktree_sync_confirm",
                                review::confirm_label(draft.strategy, language),
                            )
                            .style(components::ButtonStyle::Filled)
                            .disabled(!can_confirm)
                            .on_click(theme, cx, |pane, _, _, cx| pane.confirm_worktree_sync(cx))
                            .debug_selector(|| "worktree_sync_confirm".to_owned()),
                        ),
                )
                .into_any_element(),
        )
    }

    fn sync_preview_details(
        &self,
        preview: &WorktreeSyncPreview,
        draft: &Draft,
        theme: AppTheme,
        language: Language,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let selected = draft.strategy;
        let (behind, ahead) = (preview.behind, preview.ahead);
        let counts = match language {
            Language::English => format!("↓ {behind} behind   ↑ {ahead} ahead"),
            Language::TraditionalChinese => format!("↓ 落後 {behind} 筆   ↑ 領先 {ahead} 筆"),
        };
        let mut details = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .flex_none()
            .child(review::direction(preview, theme, language))
            .child(
                div()
                    .id("worktree_sync_counts")
                    .debug_selector(|| "worktree_sync_counts".to_owned())
                    .child(counts),
            );
        let incoming = (behind > 0)
            .then(|| review::incoming(self, draft.incoming.as_deref(), behind, language, cx));
        if let Some(reason) = &preview.blocked_reason {
            let translated = match reason.as_str() {
                "Finish the current Git operation first" => "請先完成目前進行中的 Git 操作。",
                "The linked worktree is locked or read-only" => "這個工作樹已鎖定或僅供讀取。",
                "The local edits could not be verified" => "無法確認本機改動，請更新預覽後再試。",
                "Save local edits before merging a branch with merge commits" => {
                    "這個分支包含合併提交，請先提交或貯藏本機改動。"
                }
                _ => reason,
            };
            return details
                .child(
                    div()
                        .child(language.text("Sync unavailable", "目前無法同步"))
                        .child(div().child(language.text(reason, translated).to_owned())),
                )
                .children(incoming)
                .into_any_element();
        }
        if behind == 0 {
            let message = language.text(
                "This worktree already contains all source commits.",
                "這個工作樹已包含來源的所有提交，無需同步。",
            );
            return details
                .child(
                    div()
                        .id("worktree_sync_noop")
                        .debug_selector(|| "worktree_sync_noop".to_owned())
                        .child(message),
                )
                .into_any_element();
        }
        let mut strategies = div().flex().flex_wrap().gap_1();
        for (&strategy, focus) in preview.available.iter().zip(&draft.strategy_focus) {
            let id = match strategy {
                Strategy::FastForward => "worktree_sync_strategy_ff",
                Strategy::Merge => "worktree_sync_strategy_merge",
                Strategy::Rebase => "worktree_sync_strategy_rebase",
            };
            strategies = strategies.child(
                components::Button::new(id, strategy_label(strategy, language))
                    .focus_handle(focus.clone())
                    .style(components::ButtonStyle::Outlined)
                    .selected(selected == Some(strategy))
                    .on_click(theme, cx, move |pane, _, _, cx| {
                        if let Some(draft) = &mut pane.worktree_sync {
                            draft.strategy = Some(strategy);
                            cx.notify();
                        }
                    })
                    .debug_selector(move || id.to_owned()),
            );
        }
        details = details
            .child(review::advice(preview, theme, language))
            .child(strategies);
        if let Some(strategy) = selected {
            let description = match strategy {
                Strategy::FastForward => language.text(
                    "Move the worktree branch directly to the source commit.",
                    "將工作樹分支直接快轉至來源提交。",
                ),
                Strategy::Merge => language.text(
                    "Join both histories with a merge commit.",
                    "建立合併提交，保留雙方的提交歷史。",
                ),
                Strategy::Rebase => language.text(
                    "Replay this branch’s commits on the source. This rewrites their commit IDs.",
                    "在來源分支上重新套用這個分支的提交，這些提交的識別碼會改變。",
                ),
            };
            details = details.child(description);
        }
        if preview.dirty && selected == Some(Strategy::Rebase) {
            details = details.child(language.text(
                "Rebase uses --autostash to save tracked edits and reapply them afterward. Reapplying can cause conflicts. Untracked files stay in place.",
                "變基會用 --autostash 暫存已追蹤檔案的改動，完成後還原。還原時可能發生衝突。未追蹤檔案留在原處。",
            ));
        } else if preview.dirty {
            details = details.child(language.text(
                "Untracked files stay in place. Sync stops if an incoming file would overwrite them.",
                "未追蹤檔案會留在原處，若同步可能覆寫這些檔案就會停止。",
            ));
        }
        details.children(incoming).into_any_element()
    }
}
