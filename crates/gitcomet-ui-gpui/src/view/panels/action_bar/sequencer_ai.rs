use super::*;
use gitcomet_core::services::SequencerState;
use gitcomet_state::store::orca_merge_repair;

impl ActionBarView {
    pub(super) fn can_request_sequencer_ai(&self) -> bool {
        self.active_repo().is_some_and(|repo| {
            repo.has_unstaged_conflicts
                && !repo.is_bare()
                && active_sequencer_state(repo) != SequencerState::None
                && repo.sequencer_actions_in_flight == 0
                && !self.state.has_active_worktree_finish_run(repo.id)
                && !self
                    .state
                    .git_blocks_ai_repair(repo.id, &repo.spec.workdir, None)
        })
    }

    pub(super) fn request_sequencer_ai(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.can_request_sequencer_ai() {
            return;
        }
        let Some(repo) = self.active_repo() else {
            return;
        };
        let kind = active_sequencer_state(repo);
        let key = (repo.id, repo.lifetime());
        if !self.sequencer_ai_running.insert(key) {
            return;
        }
        cx.notify();
        let store = self.store.clone();
        let lang = Language::current(cx);
        let worker = store.clone();
        let inspection =
            cx.background_spawn(async move { worker.preview_sequencer_repair(key.0, key.1, kind) });
        cx.spawn_in(window, async move |view, cx| {
            let preview = inspection.await;
            let still_here = |this: &Self| this.active_repo().is_some_and(|r| (r.id, r.lifetime()) == key);
            let mut submitted = None;
            let result = async {
                let request = match preview {
                    Ok(request) => Arc::new(request),
                    Err(error) => return Some(Err(error)),
                };
                let mut retry = None;
                loop {
                    let answer = view.update_in(cx, |this, window, cx| {
                        if !still_here(this) || !this.can_request_sequencer_ai() {
                            return None;
                        }
                        let message = format!(
                            "{}{} · {}\n{:?}\n{}\n\n{}",
                            retry.as_deref().unwrap_or(""),
                            request.operation(), request.commit().short(), request.workdir(),
                            request.paths_json(),
                            lang.text(
                                "The local Orca agent has access to this worktree without isolation. Ask it to resolve and stage only these paths. Review its changes and continue manually.",
                                "本機 Orca 代理可存取這個工作樹，沒有隔離。只會請它解決並暫存列出的衝突。請自行檢查變更並手動繼續。",
                            )
                        );
                        Some(window.prompt(
                            gpui::PromptLevel::Warning,
                            lang.text("Ask AI to resolve this step?", "要請 AI 處理目前這一步嗎？"),
                            Some(&message),
                            &[
                                gpui::PromptButton::cancel(lang.text("Cancel", "取消")),
                                gpui::PromptButton::new(if retry.is_some() {
                                    lang.text("Start new chat", "開啟新對話")
                                } else { lang.text("Send to Orca", "傳送給 Orca") }),
                            ],
                            cx,
                        ))
                    }).ok()??;
                    if answer.await.ok() != Some(1) {
                        return None;
                    }
                    let worker = store.clone();
                    let confirmed = request.clone();
                    let new_chat = retry.is_some();
                    let reply = cx.background_spawn(async move {
                        worker.run_sequencer_repair(&confirmed, new_chat)
                    }).await;
                    if store.snapshot().repos.iter().any(|r| (r.id, r.lifetime()) == key) {
                        store.dispatch(Msg::RepoExternallyChanged {
                            repo_id: key.0,
                            change: gitcomet_state::msg::RepoExternalChange::all(),
                        });
                    }
                    if !new_chat && let Err(error) = &reply && orca_merge_repair::offers_new_chat(error) {
                        retry = Some(format!("{error}\n\n"));
                        continue;
                    }
                    submitted = Some(request);
                    return Some(reply);
                }
            }.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.sequencer_ai_running.remove(&key);
                cx.notify();
                if let Some(request) = submitted {
                    let _ = this.root_view.update(cx, |root, cx| root.show_sequencer_report(key, request, cx));
                }
                if let Some(result) = result && still_here(this) {
                    let (level, msg) = match result {
                        Ok(report) => (gpui::PromptLevel::Info, report),
                        Err(error) => (gpui::PromptLevel::Warning, error),
                    };
                    let _answer = window.prompt(
                        level,
                        lang.text("Check the current Git step", "檢查目前的 Git 步驟"),
                        Some(&msg),
                        &[gpui::PromptButton::ok(lang.text("OK", "確定"))],
                        cx,
                    );
                }
            });
        }).detach();
    }
}
