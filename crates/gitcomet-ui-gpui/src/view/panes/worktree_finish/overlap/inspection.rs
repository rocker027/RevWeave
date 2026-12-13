//! A single path at two pinned source tips. The setup stays mounted logically
//! while the diff is visible. Re-check Git before opening either comparison.
use super::*;
use gitcomet_core::services::{CancellationToken, ComparisonOptions, GitRepository};
use gitcomet_core::worktree_identity::is_registered_worktree;
use gitcomet_extension_api::{DiffPane, DiffSnapshot};
use gitcomet_state::model::WorktreeFinishRunId;

#[derive(Clone, PartialEq, Eq)]
struct Tip {
    worktree: PathBuf,
    branch: String,
    commit: CommitId,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Selection {
    repo: RepoId,
    lifetime: u64,
    run: WorktreeFinishRunId,
    fingerprint: u64,
    target: (String, CommitId),
    file: PathBuf,
    tips: [Tip; 2],
}

impl Selection {
    pub(super) fn capture(
        run: &WorktreeFinishRun,
        draft: &SetupDraft,
        path: &Path,
        [left, right]: [usize; 2],
    ) -> Option<Self> {
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            return None;
        };
        let tip = |ix: usize| {
            let source = run.sources.get(ix)?;
            Some(Tip {
                branch: source.branch.clone(),
                commit: source.locked_head.clone()?,
                worktree: source.path.clone(),
            })
        };
        Some(Self {
            repo: run.origin_repo_id,
            lifetime: draft.lifetime,
            run: run.id,
            fingerprint,
            target: (run.target.branch.clone(), run.target.locked_head.clone()?),
            file: path.to_owned(),
            tips: [tip(left)?, tip(right)?],
        })
    }

    pub(super) fn current(&self, view: &WorktreeFinishView) -> bool {
        let Some(draft) = &view.worktree_finish_setup else {
            return false;
        };
        if !draft.show_shared
            || draft.shared_path.as_ref() != Some(&self.file)
            || !matches!(view.route, Some((id, WorktreePopoverKind::FinishSetup { .. })) if id==self.repo)
            || view.state.active_repo != Some(self.repo)
            || !view
                .state
                .repos
                .iter()
                .any(|r| r.id == self.repo && r.lifetime() == self.lifetime)
        {
            return false;
        }
        let Some(run) = draft.matching_preview(&view.state) else {
            return false;
        };
        let paths = shared_paths(run);
        let Some(owners) = paths.get(self.file.as_path()) else {
            return false;
        };
        Self::capture(run, draft, &self.file, chosen_pair(draft, owners)).as_ref() == Some(self)
    }

    fn verify(&self, repo: &dyn GitRepository, cancel: &CancellationToken) -> bool {
        if cancel.is_cancelled() {
            return false;
        }
        let Some(common) = repo.common_dir() else {
            return false;
        };
        let Ok(trees) = repo.list_worktrees(cancel) else {
            return false;
        };
        self.tips.iter().all(|tip| {
            trees.iter().any(|tree| {
                tree.path == tip.worktree
                    && !tree.bare
                    && !tree.detached
                    && tree.branch.as_ref() == Some(&tip.branch)
                    && tree.head.as_ref() == Some(&tip.commit)
                    && is_registered_worktree(&common, tree)
            })
        }) && !cancel.is_cancelled()
            && repo
                .resolve_ref_commit(&format!("refs/heads/{}", self.target.0))
                .is_ok_and(|id| id.as_ref() == Some(&self.target.1))
    }

    fn read(&self, repo: &dyn GitRepository, full: bool, cancel: &CancellationToken) -> Read {
        if !self.verify(repo, cancel) {
            return Read::Stale;
        }
        if full {
            return Read::Full;
        }
        let [old, new] = self
            .tips
            .each_ref()
            .map(|tip| repo.review_file_at_commit(&tip.commit, &self.file, cancel));
        if !self.verify(repo, cancel) {
            return Read::Stale;
        }
        let (Ok(old), Ok(new)) = (old, new) else {
            return Read::Unavailable;
        };
        if old.is_none() && new.is_none() {
            return Read::Missing;
        }
        if old == new {
            return Read::Same;
        }
        let mode = |side: &Option<(gitcomet_core::domain::FileMode, String)>| match side {
            None => "∅",
            Some((gitcomet_core::domain::FileMode::Executable, _)) => "100755",
            Some(_) => "100644",
        };
        let modes = format!("{} → {}", mode(&old), mode(&new));
        let old = old.map(|(_, text)| text).unwrap_or_default();
        let new = new.map(|(_, text)| text).unwrap_or_default();
        if old == new {
            return Read::Metadata(modes);
        }
        Read::Text(DiffSnapshot::new(self.file.clone(), old, new), modes)
    }
}

enum Read {
    Stale,
    Full,
    Text(DiffSnapshot, String),
    Same,
    Metadata(String),
    Missing,
    Unavailable,
}

enum Body {
    Loading,
    Stale,
    Same,
    Metadata(String),
    Missing,
    Unavailable,
    Pane(DiffPane, String),
}

pub(in crate::view::panes::worktree_finish) struct Inspection {
    selection: Selection,
    token: CancellationToken,
    body: Body,
}

impl Drop for Inspection {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

pub(super) fn open(
    view: &mut WorktreeFinishView,
    selection: Selection,
    full: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let token = CancellationToken::new();
    let cancel = token.clone();
    let store = view.store.clone();
    view.inspection = Some(Inspection {
        selection: selection.clone(),
        token: token.clone(),
        body: Body::Loading,
    });
    let read = cx.background_spawn(async move {
        let Some(repo) = store.repository(selection.repo, selection.lifetime) else {
            return Read::Stale;
        };
        selection.read(repo.as_ref(), full, &cancel)
    });
    cx.spawn(async move |view, cx| {
        let result = read.await;
        let _ = view.update_in(cx, |this, window, cx| {
            let Some(inspection) = this.inspection.as_ref() else {
                return;
            };
            if token.is_cancelled() || !inspection.current(this) {
                return;
            }
            let body = match result {
                Read::Stale => Body::Stale,
                Read::Same => Body::Same,
                Read::Missing => Body::Missing,
                Read::Metadata(modes) => Body::Metadata(modes),
                Read::Unavailable => Body::Unavailable,
                Read::Full => {
                    open_full(this, inspection.selection.clone(), window, cx);
                    return;
                }
                Read::Text(snapshot, modes) => {
                    let pane = this.root_view.upgrade().and_then(|root| {
                        root.update(cx, |root, cx| root.review_snapshot_pane(snapshot, cx))
                    });
                    pane.map_or(Body::Unavailable, |pane| Body::Pane(pane, modes))
                }
            };
            if let Some(inspection) = &mut this.inspection {
                inspection.body = body;
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn open_full(
    view: &mut WorktreeFinishView,
    selection: Selection,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(root) = view.root_view.upgrade() else {
        return;
    };
    view.inspection = None;
    view.route = None;
    view.focus_return = None;
    cx.emit(VisibilityChanged);
    cx.notify();
    window.defer(cx, move |window, cx| {
        root.update(cx, |root, cx| {
            if !root.active_repo().is_some_and(|repo| {
                repo.id == selection.repo && repo.lifetime() == selection.lifetime
            }) || !root.state.worktree_finish_runs.iter().any(|run| {
                run.id == selection.run
                    && run.phase
                        == RunPhase::AwaitingConfirm {
                            fingerprint: selection.fingerprint,
                        }
            }) {
                return;
            }
            let [left, right] = selection.tips;
            root.leave_worktree_page(window, cx);
            root.review_local_changes(selection.repo, window, cx);
            root.store.dispatch(Msg::CompareWithOptions {
                repo_id: selection.repo,
                from: left.commit,
                to: Some(right.commit),
                from_label: left.branch,
                to_label: right.branch,
                options: ComparisonOptions::direct(),
            });
        });
    });
}

impl Inspection {
    pub(in crate::view::panes::worktree_finish) fn current(
        &self,
        view: &WorktreeFinishView,
    ) -> bool {
        self.selection.current(view)
    }

    pub(in crate::view::panes::worktree_finish) fn panel(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<WorktreeFinishView>,
    ) -> gpui::Div {
        let lang = Language::current(cx);
        let selection = self.selection.clone();
        let [left, right] = &selection.tips;
        let title = format!(
            "{} {} → {} {}   ·   {}",
            left.branch,
            left.commit.short(),
            right.branch,
            right.commit.short(),
            selection.file.display()
        );
        let mut bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .child(
                components::Button::new(
                    "finish_shared_back",
                    lang.text("‹ Back to Finish", "‹ 返回收尾"),
                )
                .on_click(theme, cx, |this, _, window, cx| {
                    this.inspection = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                })
                .debug_selector(|| "finish_shared_back".into()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .id("finish_shared_title")
                    .child(title.clone())
                    .gitcomet_tooltip(theme, title.into()),
            );
        if matches!(self.body, Body::Stale) {
            bar = bar.child(
                components::Button::new(
                    "finish_shared_reload",
                    lang.text("Refresh preview", "重新預覽"),
                )
                .on_click(theme, cx, |this, _, _, cx| {
                    this.inspection = None;
                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                        draft.refresh_after_comparison();
                    }
                    super::super::setup::trigger_preview_if_needed(this);
                    cx.notify();
                })
                .debug_selector(|| "finish_shared_reload".into()),
            );
        } else if !matches!(self.body, Body::Loading) {
            bar = bar.child(compare_button(
                "finish_shared_full".into(),
                lang.text("Full comparison", "完整比較"),
                selection,
                true,
                theme,
                cx,
            ));
        }
        let message = |key: &'static str, text: String| {
            div().debug_selector(move || key.into()).p_3().child(text)
        };
        let body = match &self.body {
            Body::Loading => message(
                "finish_shared_loading",
                lang.text("Checking source tips…", "正在確認來源版本…")
                    .into(),
            ),
            Body::Stale => message(
                "finish_shared_stale",
                lang.text(
                    "Could not verify the pinned checkouts. Refresh the preview.",
                    "無法確認來源或目標仍為預覽版本，請重新預覽。",
                )
                .into(),
            ),
            Body::Missing => message(
                "finish_shared_missing",
                lang.text(
                    "This path is absent from both tips.",
                    "兩個來源都已沒有這個路徑。",
                )
                .into(),
            ),
            Body::Same => message(
                "finish_shared_same",
                lang.text(
                    "Both tips contain the same file.",
                    "這個檔案在兩個來源完全相同。",
                )
                .into(),
            ),
            Body::Metadata(modes) => message(
                "finish_shared_metadata",
                format!(
                    "{}  {modes}",
                    lang.text(
                        "Only the mode or file presence changed.",
                        "只有檔案模式或檔案是否存在不同。"
                    )
                ),
            ),
            Body::Unavailable => message(
                "finish_shared_unavailable",
                lang.text(
                    "Text preview is unavailable. Open the full comparison for other file types.",
                    "無法預覽文字。可開啟完整比較檢視其他檔案類型。",
                )
                .into(),
            ),
            Body::Pane(pane, modes) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().px_2().text_xs().child(modes.clone()))
                .child(
                    div()
                        .min_h_0()
                        .flex_1()
                        .debug_selector(|| "finish_shared_diff".into())
                        .child(pane.view()),
                ),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(bar)
            .child(body)
    }
}
