use super::WorktreeFinishView;
use crate::localization::Language;
use crate::view::worktree_actions::compact_name;
use crate::view::*;
use gitcomet_core::path_utils::canonicalize_or_original;
use gitcomet_state::model::{
    FinishMode, FinishSourceRequest, Loadable, RunPhase, TargetHost, WorktreeFinishRun,
    WorktreeFinishRunId,
};
use gitcomet_state::msg::{Msg, WorktreeFinishMsg};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct SetupSourceRow {
    pub(in crate::view) path: PathBuf,
    pub(in crate::view) branch: Option<String>,
    pub(in crate::view) detached: bool,
    pub(in crate::view) bare: bool,
    pub(in crate::view) is_primary: bool,
    pub(in crate::view) selected: bool,
    pub(in crate::view) squash: bool,
    pub(in crate::view) remove_after: bool,
    pub(in crate::view) squash_message: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PreviewRequest {
    Idle,
    WaitingForFinish,
    Sent(u64),
}

#[derive(Clone, Debug)]
pub(in crate::view) struct SetupDraft {
    pub(in crate::view) lifetime: u64,
    pub(super) shared_pair: Option<[usize; 2]>,
    pub(in crate::view) repo_id: RepoId,
    pub(in crate::view) target_branch: String,
    pub(in crate::view) batch_mode: bool,
    pub(in crate::view) expanded_changes: Vec<PathBuf>,
    pub(super) target_picker_anchor: Option<gpui::Point<Pixels>>,
    pub(in crate::view) mode: FinishMode,
    pub(in crate::view) rows: Vec<SetupSourceRow>,
    pub(in crate::view) editing_squash_row: Option<usize>,
    pub(super) shared_path: Option<PathBuf>,
    pub(super) show_shared: bool,
    preview_request: PreviewRequest,
    superseded_preview: Option<WorktreeFinishRunId>,
    pub(in crate::view) expanded_conflict_paths: Vec<PathBuf>,
}

impl SetupDraft {
    pub(in crate::view) fn belongs_to(&self, state: &AppState) -> bool {
        Some(self.repo_id) == state.active_repo
            && state
                .repos
                .iter()
                .any(|r| r.id == self.repo_id && r.lifetime() == self.lifetime)
    }

    pub(super) fn refresh_after_comparison(&mut self) {
        self.preview_request = PreviewRequest::Idle;
        self.editing_squash_row = None;
        self.target_picker_anchor = None;
    }

    // The list, keyboard navigation and scroll targets must agree on order.
    pub(super) fn display_rows(&self) -> Vec<(usize, &SetupSourceRow)> {
        let mut rows: Vec<_> = self.rows.iter().enumerate().collect();
        rows.sort_by_key(|(_, row)| (!row.selected, !row.eligible(&self.target_branch)));
        rows
    }

    fn next_candidate(&self) -> Option<&SetupSourceRow> {
        self.rows
            .iter()
            .find(|row| !row.selected && row.eligible(&self.target_branch))
    }

    pub(in crate::view) fn selected_requests(&self) -> Vec<FinishSourceRequest> {
        self.rows
            .iter()
            .filter(|row| row.selected)
            .filter_map(|row| {
                let branch = row.branch.as_ref()?.clone();
                if row.detached || row.bare || branch == self.target_branch {
                    return None;
                }
                Some(FinishSourceRequest {
                    path: row.path.clone(),
                    branch,
                    squash: row.squash,
                    remove_after: row.remove_after && !row.is_primary,
                    squash_message: row.squash_message.clone(),
                })
            })
            .collect()
    }

    pub(in crate::view) fn preview_key(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.repo_id.hash(&mut hasher);
        self.target_branch.hash(&mut hasher);
        self.mode.hash(&mut hasher);
        for req in self.selected_requests() {
            req.path.hash(&mut hasher);
            req.branch.hash(&mut hasher);
            req.squash.hash(&mut hasher);
            req.remove_after.hash(&mut hasher);
            req.squash_message.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub(super) fn matching_preview<'a>(
        &self,
        state: &'a AppState,
    ) -> Option<&'a WorktreeFinishRun> {
        state
            .worktree_finish_runs
            .iter()
            .rev()
            .find(|run| run.origin_repo_id == self.repo_id)
            .filter(|run| self.matches_run(run))
    }

    pub(in crate::view) fn matches_run(&self, run: &WorktreeFinishRun) -> bool {
        if !run.is_initial_draft()
            || Some(run.id) == self.superseded_preview
            || run.origin_repo_id != self.repo_id
            || run.mode != self.mode
            || run.target.branch != self.target_branch
        {
            return false;
        }
        let selected = self.selected_requests();
        if selected.len() != run.sources.len() {
            return false;
        }
        selected.iter().zip(run.sources.iter()).all(|(req, src)| {
            req.path == src.path
                && req.branch == src.branch
                && req.squash == src.squash
                && req.remove_after == src.remove_after
                && (!req.squash
                    || req
                        .squash_message
                        .as_ref()
                        .is_none_or(|message| src.squash_message.as_ref() == Some(message)))
        })
    }
}

/// Populate a new setup or resume its preview after another finish releases the repo.
pub(in crate::view) fn sync_pending_setup(
    this: &mut WorktreeFinishView,
    windows_changed: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some((
        repo_id,
        WorktreePopoverKind::FinishSetup {
            preselected,
            target,
            mode,
        },
    )) = this.route.as_ref()
    else {
        return;
    };
    if let Some(draft) = this.worktree_finish_setup.as_mut() {
        if draft.preview_request == PreviewRequest::Idle {
            return;
        }
        if this.state.has_active_worktree_finish_run(*repo_id) {
            draft.preview_request = PreviewRequest::WaitingForFinish;
        } else if draft.preview_request == PreviewRequest::WaitingForFinish
            // The model can coalesce claim and release while a sent preview is rejected.
            || (windows_changed && draft.matching_preview(&this.state).is_none())
        {
            draft.preview_request = PreviewRequest::Idle;
            trigger_preview_if_needed(this);
        }
        return;
    }
    if this.state.repos.iter().any(|repo| {
        repo.id == *repo_id && repo.worktrees.ready().is_some() && repo.branches.ready().is_some()
    }) {
        let (id, paths, target, mode) = (*repo_id, preselected.clone(), target.clone(), *mode);
        prepare_setup_draft(this, id, &paths, target, mode, cx);
        cx.notify();
    }
}

pub(in crate::view) fn prepare_setup_draft(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    preselected: &[PathBuf],
    target: Option<String>,
    mode: Option<FinishMode>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    this.worktree_finish_target_filter_input
        .update(cx, |input, cx| input.set_text(String::new(), cx));
    let Some(repo) = this.state.repos.iter().find(|r| r.id == repo_id) else {
        this.worktree_finish_setup = None;
        return;
    };

    let preselected_canon: Vec<PathBuf> = preselected
        .iter()
        .cloned()
        .map(canonicalize_or_original)
        .collect();

    if matches!(repo.worktrees, Loadable::NotLoaded | Loadable::Error(_)) {
        this.store.dispatch(Msg::LoadWorktrees { repo_id });
    }
    if matches!(repo.branches, Loadable::NotLoaded | Loadable::Error(_)) {
        this.store.dispatch(Msg::RefreshBranches { repo_id });
    }
    let (Some(worktrees), Some(_)) = (repo.worktrees.ready(), repo.branches.ready()) else {
        this.worktree_finish_setup = None;
        return;
    };
    // Never silently choose one of the requested sources as the destination.
    // With no usable primary branch, let the user choose a local branch.
    let target_branch = target
        .filter(|name| !name.is_empty())
        .or_else(|| {
            let primary = worktrees.first()?;
            if primary.bare
                || primary.detached
                || preselected_canon.contains(&canonicalize_or_original(primary.path.clone()))
            {
                return None;
            }
            primary
                .branch
                .clone()
                .filter(|name| !name.is_empty() && name != "HEAD")
        })
        .unwrap_or_default();

    let mut rows = Vec::new();
    for (idx, wt) in worktrees.iter().enumerate() {
        let is_primary = idx == 0;
        let wt_canon = canonicalize_or_original(wt.path.clone());
        let eligible = !wt.bare
            && !wt.detached
            && wt
                .branch
                .as_deref()
                .is_some_and(|b| !b.is_empty() && b != target_branch);
        let selected = eligible && preselected_canon.contains(&wt_canon);
        rows.push(SetupSourceRow {
            path: wt.path.clone(),
            branch: wt.branch.clone(),
            detached: wt.detached,
            bare: wt.bare,
            is_primary,
            selected,
            // Both per-source options default to false.
            squash: false,
            remove_after: false,
            squash_message: None,
        });
    }

    let selected_slots: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| row.selected.then_some(i))
        .collect();
    let mut selected_rows: Vec<_> = selected_slots.iter().map(|&i| rows[i].clone()).collect();
    selected_rows.sort_by_key(|row| {
        preselected_canon
            .iter()
            .position(|path| *path == canonicalize_or_original(row.path.clone()))
    });
    for (slot, row) in selected_slots.into_iter().zip(selected_rows) {
        rows[slot] = row;
    }
    let single = rows.iter().filter(|row| row.selected).count() == 1;
    let draft = SetupDraft {
        lifetime: repo.lifetime(),
        shared_pair: None,
        repo_id,
        batch_mode: !single,
        expanded_changes: Vec::new(),
        target_branch,
        target_picker_anchor: None,
        mode: mode.unwrap_or(FinishMode::MergeInto),
        rows,
        editing_squash_row: None,
        shared_path: None,
        show_shared: false,
        preview_request: PreviewRequest::Idle,
        superseded_preview: None,
        expanded_conflict_paths: Vec::new(),
    };

    this.selected_path = draft
        .rows
        .iter()
        .find(|row| row.selected)
        .or_else(|| draft.next_candidate())
        .or_else(|| draft.rows.first())
        .map(|row| row.path.clone());
    this.worktree_finish_setup = Some(draft);
    trigger_preview_if_needed(this);
}

/// Ticks "remove folder" for the selected source at `path`, a worktree made
/// only for this finish.
pub(in crate::view) fn remove_source_after(this: &mut WorktreeFinishView, path: &std::path::Path) {
    let wanted = canonicalize_or_original(path.to_path_buf());
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    let mut changed = false;
    for row in draft.rows.iter_mut().filter(|row| {
        row.selected && !row.is_primary && canonicalize_or_original(row.path.clone()) == wanted
    }) {
        row.remove_after = true;
        changed = true;
    }
    if changed {
        trigger_preview_if_needed(this);
    }
}

impl SetupSourceRow {
    fn eligible(&self, target: &str) -> bool {
        !self.bare
            && !self.detached
            && self
                .branch
                .as_deref()
                .is_some_and(|b| !b.is_empty() && b != target)
    }
}

fn toggle_source(
    this: &mut WorktreeFinishView,
    index: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    let Some(row) = draft.rows.get_mut(index) else {
        return;
    };
    if !draft.batch_mode || !row.eligible(&draft.target_branch) {
        return;
    }
    row.selected = !row.selected;
    this.selected_path = Some(row.path.clone());
    draft.editing_squash_row = None;
    // Append in click order, keeping options with their source and leaving
    // unselected slots in place.
    if row.selected {
        let mut last = index;
        for next in index + 1..draft.rows.len() {
            if draft.rows[next].selected {
                draft.rows.swap(last, next);
                last = next;
            }
        }
    }
    scroll_to_focus(this);
    trigger_preview_if_needed(this);
    cx.notify();
}

fn scroll_to_focus(this: &WorktreeFinishView) {
    let Some(draft) = &this.worktree_finish_setup else {
        return;
    };
    let rows = draft.display_rows();
    if let Some(index) = rows
        .iter()
        .position(|(_, r)| Some(&r.path) == this.selected_path.as_ref())
    {
        let header = rows[0].1.selected && !rows[index].1.selected;
        this.sources_scroll
            .scroll_to_item(index + usize::from(header));
    }
}

fn move_source(
    this: &mut WorktreeFinishView,
    index: usize,
    up: bool,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    if !draft.batch_mode || !draft.rows.get(index).is_some_and(|row| row.selected) {
        return;
    }
    let next = if up {
        (0..index).rev().find(|&i| draft.rows[i].selected)
    } else {
        (index + 1..draft.rows.len()).find(|&i| draft.rows[i].selected)
    };
    let Some(next) = next else {
        return;
    };
    this.selected_path = Some(draft.rows[index].path.clone());
    draft.rows.swap(index, next);
    draft.editing_squash_row = None;
    scroll_to_focus(this);
    trigger_preview_if_needed(this);
    cx.notify();
}

pub(super) fn handle_source_key(
    this: &mut WorktreeFinishView,
    event: &gpui::KeyDownEvent,
    window: &Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> bool {
    let key = &event.keystroke;
    let toggle = key.key == "space" && !key.modifiers.modified() && this.focus.is_focused(window);
    let reorder = key.modifiers.alt
        && key.modifiers.number_of_modifiers() == 1
        && matches!(key.key.as_str(), "up" | "down");
    if !toggle && !reorder {
        return false;
    }
    let Some(draft) = &this.worktree_finish_setup else {
        return false;
    };
    if !draft.batch_mode
        || draft.target_picker_anchor.is_some()
        || this
            .worktree_finish_squash_input
            .read(cx)
            .focus_handle()
            .is_focused(window)
    {
        return false;
    }
    let Some(index) = draft
        .rows
        .iter()
        .position(|row| this.selected_path.as_ref() == Some(&row.path))
    else {
        return false;
    };
    if toggle {
        toggle_source(this, index, cx);
    } else {
        move_source(this, index, key.key == "up", cx);
    }
    true
}

pub(in crate::view) fn trigger_preview_if_needed(this: &mut WorktreeFinishView) {
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    let sources = draft.selected_requests();
    if sources.is_empty() || draft.target_branch.is_empty() {
        this.simulation = None;
        draft.show_shared = false;
        draft.shared_path = None;
        draft.shared_pair = None;
        draft.expanded_conflict_paths.clear();
        draft.preview_request = PreviewRequest::Idle;
        return;
    }
    let key = draft.preview_key();
    if draft.preview_request == PreviewRequest::Sent(key) {
        return;
    }
    this.simulation = None;
    draft.show_shared = false;
    draft.shared_path = None;
    draft.shared_pair = None;
    draft.expanded_conflict_paths.clear();
    if this.state.has_active_worktree_finish_run(draft.repo_id) {
        draft.preview_request = PreviewRequest::WaitingForFinish;
        return;
    }
    draft.preview_request = PreviewRequest::Sent(key);
    // A previously confirmed preview can still be on screen while this request
    // reaches the store, especially when only the squash message changed.
    draft.superseded_preview = this
        .state
        .worktree_finish_runs
        .iter()
        .rev()
        .find(|run| run.origin_repo_id == draft.repo_id)
        .map(|run| run.id);
    let repo_id = draft.repo_id;
    let target_branch = draft.target_branch.clone();
    let mode = draft.mode;
    let running_terminal_paths = running_terminal_paths(this);
    this.store
        .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Preview {
            repo_id,
            target_branch,
            mode,
            sources,
            running_terminal_paths,
        }));
}

/// Worktrees with an open embedded terminal, from the store's live set that the root view
/// refreshes whenever a terminal opens or closes. Never read the root view here: the dialog
/// also opens while the root view is being updated (command palette), where that read panics.
pub(in crate::view) fn running_terminal_paths(this: &WorktreeFinishView) -> Vec<PathBuf> {
    this.store.running_terminal_paths()
}

pub(in crate::view) fn execution_location_summary(
    language: Language,
    mode: FinishMode,
    has_sources: bool,
    matching_run: Option<&WorktreeFinishRun>,
) -> String {
    match matching_run {
        Some(run) if mode == FinishMode::MergeInto && run.phase == RunPhase::Previewing => language
            .text("Confirming execution location…", "正在確認執行地點…")
            .to_string(),
        Some(run) => match &run.target.host {
            TargetHost::OpenTab { path, .. } => match language {
                Language::English => format!("Execution worktree: {} (open tab)", path.display()),
                Language::TraditionalChinese => format!("執行地點：{}（已開分頁）", path.display()),
            },
            TargetHost::LinkedWorktree { path } => match language {
                Language::English => {
                    format!("Execution worktree: {} (linked worktree)", path.display())
                }
                Language::TraditionalChinese => {
                    format!("執行地點：{}（連結工作樹）", path.display())
                }
            },
            TargetHost::Temporary { path, .. } => match language {
                Language::English => format!(
                    "Target branch is not checked out; a temporary worktree will be created after confirm at {}",
                    path.display()
                ),
                Language::TraditionalChinese => format!(
                    "目標分支尚未簽出，確認後將於 {} 建立專用暫時工作樹",
                    path.display()
                ),
            },
            TargetHost::NotNeeded if mode == FinishMode::MergeInto => language
                .text("Execution location is unavailable; check the preview errors.", "無法確認執行地點，請查看預覽錯誤。")
                .to_string(),
            TargetHost::NotNeeded => language
                .text(
                    "Execution location: each selected source worktree (target branch will not move)",
                    "執行地點：各個選取的來源工作樹（目標分支不會移動）",
                )
                .to_string(),
        },
        None if has_sources && mode == FinishMode::MergeInto => language
            .text("Confirming execution location…", "正在確認執行地點…")
            .to_string(),
        None => match mode {
            FinishMode::MergeInto => language
                .text(
                    "Select source worktrees to preview merge into the target branch.",
                    "請選取來源工作樹以預覽合併至目標分支。",
                )
                .to_string(),
            FinishMode::RebaseOnto => language
                .text(
                    "Select source worktrees to preview rebasing onto the target branch.",
                    "請選取來源工作樹以預覽變基至目標分支。",
                )
                .to_string(),
        },
    }
}

fn confirm_label(
    language: Language,
    mode: FinishMode,
    sources: &[FinishSourceRequest],
    target: &str,
) -> String {
    if sources.is_empty() || target.is_empty() {
        return match mode {
            FinishMode::MergeInto => language.text("Merge", "合併"),
            FinishMode::RebaseOnto => language.text("Rebase", "變基"),
        }
        .to_owned();
    }
    match language {
        Language::English => {
            let source = match sources {
                [only] => only.branch.clone(),
                batch => format!("{} branches", batch.len()),
            };
            match mode {
                FinishMode::MergeInto => format!("Merge {source} into {target}"),
                FinishMode::RebaseOnto => format!("Rebase {source} onto {target}"),
            }
        }
        Language::TraditionalChinese => {
            let action = match mode {
                FinishMode::MergeInto => "合併至",
                FinishMode::RebaseOnto => "變基至",
            };
            match sources {
                [only] => format!("將 {} {action} {target}", only.branch),
                batch => format!("將 {} 個分支{action} {target}", batch.len()),
            }
        }
    }
}

fn finish_impact(
    language: Language,
    mode: FinishMode,
    sources: &[FinishSourceRequest],
    target: &str,
) -> Vec<String> {
    if sources.is_empty() || target.is_empty() {
        return Vec::new();
    }
    let separator = language.text(", ", "、");
    let branches = sources
        .iter()
        .map(|source| source.branch.as_str())
        .collect::<Vec<_>>()
        .join(separator);
    let mut lines = Vec::new();
    // The merge action already names the one source and destination.
    if sources.len() > 1 || mode == FinishMode::RebaseOnto {
        lines.push(match (language, mode) {
            (Language::English, FinishMode::MergeInto) => {
                format!("{target} receives commits from {branches}, in the listed order.")
            }
            (Language::TraditionalChinese, FinishMode::MergeInto) => {
                format!("目標分支「{target}」會依序整合 {branches} 的提交。")
            }
            (Language::English, FinishMode::RebaseOnto) => format!(
                "Replay {branches} in their worktrees on top of {target}. The target branch stays at its current commit."
            ),
            (Language::TraditionalChinese, FinishMode::RebaseOnto) => format!(
                "各來源工作樹會把 {branches} 的提交重放到「{target}」上。「{target}」維持原有提交。"
            ),
        });
    }
    if mode == FinishMode::RebaseOnto {
        lines.push(language.text(
            "Commit IDs can change. The preview checks the final tree. Individual commits may still conflict during replay.",
            "變基可能改寫提交識別碼。預覽檢查最終檔案狀態，逐筆重放時仍可能衝突。",
        ).to_owned());
    } else if sources.iter().any(|source| source.squash) {
        lines.push(
            language
                .text(
                    "A squash merge does not record the source branch as merged in Git.",
                    "壓成單筆合併後，Git 不會將該來源分支標記為已合併。",
                )
                .to_owned(),
        );
    }
    let remove_paths: Vec<_> = sources
        .iter()
        .filter(|source| source.remove_after)
        .map(|source| source.path.display().to_string())
        .collect();
    if remove_paths.is_empty() {
        lines.push(
            language
                .text(
                    "Keep all source worktree folders.",
                    "保留所有來源工作樹的資料夾。",
                )
                .to_owned(),
        );
    } else {
        let paths = remove_paths.join(separator);
        lines.push(match language {
            Language::English => format!("Remove after batch verification: {paths}"),
            Language::TraditionalChinese => {
                format!("整批完成並通過清理檢查後才會移除以下資料夾：{paths}")
            }
        });
        lines.push(language.text(
            "Other source folders and all local branches are kept. Removing a folder also deletes its Git-ignored files.",
            "保留其他來源資料夾及所有本機分支。移除資料夾也會刪除其中被 Git 忽略的檔案。",
        ).to_owned());
    }
    lines
}

pub(in crate::view) fn check_slot(
    theme: AppTheme,
    checked: bool,
    ui_scale: ui_scale::UiScale,
) -> components::ButtonSlot {
    components::ButtonSlot::custom(move |disabled| {
        let color = if checked {
            theme.colors.accent.foreground
        } else {
            theme.colors.foreground.secondary
        };
        let color = theme.disabled_color_if(disabled, color);
        div()
            .size(ui_scale.px(15.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(theme.radii.control.min(4.0)))
            .border_1()
            .border_color(color)
            .when(checked, |d| {
                d.bg(color).child(icons::svg_icon(
                    "icons/check.svg",
                    theme.colors.surface.canvas,
                    ui_scale.px(12.0),
                ))
            })
    })
}

fn title(theme: AppTheme, label: &'static str) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .text_size(theme.ui_text(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn description(theme: AppTheme, label: String) -> gpui::Div {
    div()
        .px_2()
        .py_1()
        .text_size(theme.ui_text(12.0))
        .text_color(theme.colors.foreground.secondary)
        .child(label)
}

fn close_target_picker(
    this: &mut WorktreeFinishView,
    window: &mut Window,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    if let Some(draft) = &mut this.worktree_finish_setup {
        draft.target_picker_anchor = None;
    }
    window.focus(&this.target_picker_focus, cx);
    cx.notify();
}

fn target_branch_menu(
    this: &WorktreeFinishView,
    target: &str,
    branches: &[String],
    anchor: gpui::Point<Pixels>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let filter = this
        .worktree_finish_target_filter_input
        .read(cx)
        .text()
        .trim()
        .to_ascii_lowercase();
    let mut list = div()
        .id("worktree_finish_target_list")
        .debug_selector(|| "worktree_finish_target_list".to_string())
        .flex()
        .flex_col()
        .gap_0p5()
        .max_h(scaled_px(232.0))
        .overflow_y_scroll();
    let mut count = 0;
    for (ix, branch) in branches
        .iter()
        .enumerate()
        .filter(|(_, name)| filter.is_empty() || name.to_ascii_lowercase().contains(&filter))
    {
        count += 1;
        let name = branch.clone();
        list = list.child(
            components::Button::new(format!("worktree_finish_target_{ix}"), branch.clone())
                .style(components::ButtonStyle::Subtle)
                .selected(branch == target)
                .truncate_label()
                .on_click(theme, cx, move |this, _, window, cx| {
                    if let Some(draft) = &mut this.worktree_finish_setup {
                        draft.target_branch.clone_from(&name);
                        for row in &mut draft.rows {
                            if row.branch.as_deref() == Some(name.as_str()) && row.selected {
                                row.selected = false;
                                draft.batch_mode = true;
                                draft.editing_squash_row = None;
                            }
                        }
                        if draft.rows.iter().any(|r| {
                            Some(&r.path) == this.selected_path.as_ref()
                                && r.branch.as_ref() == Some(&name)
                        }) {
                            this.selected_path = draft
                                .rows
                                .iter()
                                .find(|r| r.selected)
                                .or_else(|| draft.next_candidate())
                                .or_else(|| draft.rows.first())
                                .map(|r| r.path.clone());
                            scroll_to_focus(this);
                        }
                    }
                    trigger_preview_if_needed(this);
                    close_target_picker(this, window, cx);
                })
                .w_full()
                .justify_start()
                .flex_shrink_0()
                .gitcomet_tooltip(theme, branch.clone().into())
                .debug_selector(move || format!("worktree_finish_target_{ix}")),
        );
    }
    if count == 0 {
        list = list.child(
            div()
                .p_1()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("No matching local branches.", "找不到符合的本機分支。")),
        );
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    close_target_picker(this, window, cx);
                    cx.stop_propagation();
                })),
        )
        .child(
            gpui::anchored()
                .position(anchor)
                .anchor(gpui::Anchor::TopRight)
                .snap_to_window_with_margin(scaled_px(4.0))
                .child(
                    components::popover_surface(theme)
                        .id("worktree_finish_target_menu")
                        .occlude()
                        .w(scaled_px(280.0))
                        .p_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .capture_key_down(cx.listener(
                            |this, event: &gpui::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape"
                                    && event.keystroke.modifiers == gpui::Modifiers::default()
                                {
                                    close_target_picker(this, window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .child(
                            div()
                                .debug_selector(|| "worktree_finish_target_filter".to_string())
                                .child(this.worktree_finish_target_filter_input.clone()),
                        )
                        .child(list),
                ),
        )
}

pub(in crate::view) fn panel(
    this: &mut WorktreeFinishView,
    repo_id: RepoId,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let scale = ui_scale::UiScale::current(cx);
    let scaled_px = ui_scale::scaler(scale);

    let repo = this.state.repos.iter().find(|r| r.id == repo_id);
    let local_branches: Vec<String> = repo
        .and_then(|r| r.branches.ready())
        .map(|list| list.iter().map(|b| b.name.clone()).collect())
        .unwrap_or_default();

    let Some(draft) = this.worktree_finish_setup.clone() else {
        return div()
            .flex()
            .flex_col()
            .size_full()
            .child(title(
                theme,
                language.text("Finish worktrees", "收尾工作樹"),
            ))
            .child(description(
                theme,
                match repo {
                    Some(repo) => match (&repo.worktrees, &repo.branches) {
                        (Loadable::Error(err), _) | (_, Loadable::Error(err)) => err.to_string(),
                        _ => language
                            .text(
                                "Loading worktrees and local branches…",
                                "正在載入工作樹與本機分支…",
                            )
                            .to_owned(),
                    },
                    None => language
                        .text(
                            "No repository is available for worktree finish.",
                            "目前沒有可用的儲存庫可進行工作樹收尾。",
                        )
                        .to_owned(),
                },
            ))
            .child(
                div().p_2().child(
                    components::Button::new(
                        "worktree_finish_setup_cancel",
                        language.text("Close", "關閉"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, |this, _event, _window, cx| this.close(cx)),
                ),
            );
    };

    let busy = this.state.has_active_worktree_finish_run(repo_id);
    let matching_run = if busy {
        None
    } else {
        draft.matching_preview(&this.state).cloned()
    };

    let selected_requests = draft.selected_requests();
    let host_summary = matching_run
        .as_ref()
        .filter(|run| draft.mode == FinishMode::MergeInto && run.phase != RunPhase::Previewing)
        .map(|run| execution_location_summary(language, draft.mode, true, Some(run)));

    let mut mode_row = div()
        .flex()
        .items_center()
        .gap_0p5()
        .rounded(px(theme.radii.row))
        .border_1()
        .border_color(theme.colors.stroke.default);
    for (mode, id, label) in [
        (
            FinishMode::MergeInto,
            "worktree_finish_mode_merge",
            language.text("Merge", "合併"),
        ),
        (
            FinishMode::RebaseOnto,
            "worktree_finish_mode_rebase",
            language.text("Rebase", "變基"),
        ),
    ] {
        mode_row = mode_row.child(
            components::Button::new(id, label)
                .style(components::ButtonStyle::Subtle)
                .selected(draft.mode == mode)
                .on_click(theme, cx, move |this, _, _, cx| {
                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                        draft.mode = mode;
                    }
                    trigger_preview_if_needed(this);
                    cx.notify();
                })
                .debug_selector(move || id.to_owned()),
        );
    }

    let target_label = if draft.target_branch.is_empty() {
        language.text("Choose a branch", "選擇分支").to_owned()
    } else {
        draft.target_branch.clone()
    };
    let target_button =
        components::Button::new("worktree_finish_target_picker", compact_name(&target_label))
            .style(components::ButtonStyle::Outlined)
            .open(draft.target_picker_anchor.is_some())
            .focus_handle(this.target_picker_focus.clone())
            .truncate_label()
            .end_slot(icons::svg_icon(
                "icons/chevron_down.svg",
                theme.colors.foreground.secondary,
                scaled_px(12.0),
            ))
            .on_click_with_bounds(theme, cx, |this, _, bounds, window, cx| {
                if let Some(draft) = &mut this.worktree_finish_setup {
                    draft.target_picker_anchor = Some(bounds.bottom_right());
                    this.worktree_finish_target_filter_input
                        .update(cx, |input, cx| input.set_text(String::new(), cx));
                    window.focus(
                        &this
                            .worktree_finish_target_filter_input
                            .read(cx)
                            .focus_handle(),
                        cx,
                    );
                    cx.notify();
                }
            })
            .max_w(scaled_px(220.0))
            .gitcomet_tooltip(theme, target_label.into())
            .debug_selector(|| "worktree_finish_target_picker".to_string());
    let target_menu = draft
        .target_picker_anchor
        .map(|anchor| target_branch_menu(this, &draft.target_branch, &local_branches, anchor, cx));

    let mut detail = div()
        .id("worktree_finish_source_detail")
        .debug_selector(|| "worktree_finish_source_detail".to_string())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p_2()
        .flex()
        .flex_col()
        .gap_2();
    if let Some(run) = matching_run.as_ref()
        && let Some(section) = super::overlap::section(run, &draft, theme, language, cx)
    {
        detail = detail.child(section);
    }
    if let Some(run) = matching_run.as_ref()
        && let Some(section) = super::sequence::section(this, run, &draft, language, cx)
    {
        detail = detail.child(section);
    }
    let mut rows_container = div()
        .id("worktree_finish_sources_list")
        .track_scroll(&this.sources_scroll)
        .debug_selector(|| "worktree_finish_sources_list".to_string())
        .px_2()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();

    if draft.rows.is_empty() {
        rows_container = rows_container.child(
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("No worktrees loaded yet.", "尚未載入工作樹清單。")),
        );
    }

    let mut order = 0;
    let mut showing_candidates = false;
    for (ix, row) in draft.display_rows() {
        if row.selected {
            order += 1;
        } else if order > 0 && !showing_candidates {
            showing_candidates = true;
            rows_container =
                rows_container.child(title(theme, language.text("Other worktrees", "其他工作樹")));
        }
        let ineligible_reason: Option<&'static str> = if row.bare {
            Some(language.text("Bare worktree", "Bare 工作樹"))
        } else if row.detached {
            Some(language.text("Detached HEAD", "分離 HEAD"))
        } else if row.branch.as_deref() == Some(draft.target_branch.as_str()) {
            Some(language.text("Same as target branch", "與目標分支相同"))
        } else if row.branch.as_deref().is_none_or(str::is_empty) {
            Some(language.text("No local branch", "無本機分支"))
        } else {
            None
        };

        let preview_summary: Option<String> = matching_run.as_ref().and_then(|run| {
            let src = run.sources.iter().find(|s| s.path == row.path)?;
            match &src.preview {
                Loadable::Loading | Loadable::NotLoaded => {
                    Some(language.text("Previewing…", "預覽中…").to_string())
                }
                Loadable::Error(err) => Some(format!("⚠ {err}")),
                Loadable::Ready(p) => Some(super::preview::summary(
                    language,
                    draft.mode,
                    p,
                    row.squash,
                    run.sources
                        .iter()
                        .position(|source| source.path == row.path)
                        .is_some_and(|position| position > 0),
                )),
            }
        });

        let branch_label = row
            .branch
            .clone()
            .unwrap_or_else(|| language.text("(detached)", "（分離 HEAD）").to_string());
        let short_path = row
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| row.path.display().to_string());

        let can_select = row.eligible(&draft.target_branch);
        let can_remove = can_select && !row.is_primary;

        let focused = this.selected_path.as_ref() == Some(&row.path);
        let compact = compact_name(&branch_label);
        let path = row.path.clone();
        let selection_hint = if row.selected {
            language.text("Exclude source (Space)", "取消選取（空白鍵）")
        } else {
            language.text("Include source (Space)", "選取來源（空白鍵）")
        };
        let mut list_row = div()
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .border_l_2()
            .border_color(if focused {
                theme.colors.interaction.selected_indicator
            } else {
                theme.colors.surface.panel
            })
            .when(focused, |d| {
                d.bg(theme.colors.interaction.selected_background)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        components::Button::new(format!("worktree_finish_src_select_{ix}"), "")
                            .start_slot(check_slot(theme, row.selected, scale))
                            .style(components::ButtonStyle::Subtle)
                            .disabled(!can_select)
                            .on_click(theme, cx, move |this, _, window, cx| {
                                toggle_source(this, ix, cx);
                                window.focus(&this.focus, cx);
                            })
                            .gitcomet_tooltip(
                                theme,
                                ineligible_reason.unwrap_or(selection_hint).into(),
                            )
                            .debug_selector(move || format!("worktree_finish_src_select_{ix}")),
                    )
                    .child(
                        components::Button::new(
                            format!("worktree_finish_src_inspect_{ix}"),
                            if row.selected {
                                format!("{order}. {compact}")
                            } else {
                                compact
                            },
                        )
                        .truncate_label()
                        .style(components::ButtonStyle::Subtle)
                        .on_click(theme, cx, move |this, _, window, cx| {
                            this.selected_path = Some(path.clone());
                            if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                draft.editing_squash_row = None;
                            }
                            window.focus(&this.focus, cx);
                            cx.notify();
                        })
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .gitcomet_tooltip(theme, branch_label.clone().into())
                        .debug_selector(move || format!("worktree_finish_src_inspect_{ix}")),
                    ),
            )
            .when(short_path != branch_label, |d| {
                d.child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .truncate()
                        .child(short_path),
                )
            });
        if let Some(status) = ineligible_reason.or(preview_summary.as_deref()) {
            list_row = list_row.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(status.to_owned()),
            );
        }
        rows_container = rows_container.child(list_row);
        if !focused {
            continue;
        }

        let mut row_el = div()
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .when(draft.batch_mode, |detail| {
                detail.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_size(theme.ui_text(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .id("worktree_finish_source_branch")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(if row.selected {
                                    format!("{order}. {branch_label}")
                                } else {
                                    branch_label.clone()
                                })
                                .gitcomet_tooltip(theme, branch_label.into()),
                        )
                        .when(row.selected && selected_requests.len() > 1, |buttons| {
                            buttons
                                .child(
                                    components::Button::new(
                                        format!("worktree_finish_src_up_{ix}"),
                                        language.text("Move up", "上移"),
                                    )
                                    .style(components::ButtonStyle::Subtle)
                                    .disabled(order == 1)
                                    .on_click(theme, cx, move |this, _e, _w, cx| {
                                        move_source(this, ix, true, cx);
                                    })
                                    .debug_selector(move || format!("worktree_finish_src_up_{ix}")),
                                )
                                .child(
                                    components::Button::new(
                                        format!("worktree_finish_src_down_{ix}"),
                                        language.text("Move down", "下移"),
                                    )
                                    .style(components::ButtonStyle::Subtle)
                                    .disabled(order == selected_requests.len())
                                    .on_click(theme, cx, move |this, _e, _w, cx| {
                                        move_source(this, ix, false, cx);
                                    })
                                    .debug_selector(
                                        move || format!("worktree_finish_src_down_{ix}"),
                                    ),
                                )
                        }),
                )
            })
            .child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.foreground.secondary)
                    .id("worktree_finish_source_path")
                    .min_w_0()
                    .truncate()
                    .child(row.path.display().to_string())
                    .gitcomet_tooltip(theme, row.path.display().to_string().into()),
            )
            .when(row.selected, |detail| {
                detail.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            components::Button::new(
                                format!("worktree_finish_src_squash_{ix}"),
                                language.text("Squash", "壓成單筆提交"),
                            )
                            .start_slot(check_slot(theme, row.squash, scale))
                            .style(components::ButtonStyle::Subtle)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                if let Some(draft) = this.worktree_finish_setup.as_mut()
                                    && let Some(r) = draft.rows.get_mut(ix)
                                {
                                    r.squash = !r.squash;
                                }
                                trigger_preview_if_needed(this);
                                cx.notify();
                            })
                            .debug_selector(move || format!("worktree_finish_src_squash_{ix}")),
                        )
                        .child(
                            components::Button::new(
                                format!("worktree_finish_src_remove_{ix}"),
                                language.text("Remove folder after finish", "完成後移除資料夾"),
                            )
                            .start_slot(check_slot(theme, row.remove_after, scale))
                            .style(components::ButtonStyle::Subtle)
                            .disabled(!can_remove)
                            .on_click(theme, cx, move |this, _e, _w, cx| {
                                if let Some(draft) = this.worktree_finish_setup.as_mut()
                                    && let Some(r) = draft.rows.get_mut(ix)
                                    && !r.is_primary
                                {
                                    r.remove_after = !r.remove_after;
                                }
                                trigger_preview_if_needed(this);
                                cx.notify();
                            })
                            .debug_selector(move || format!("worktree_finish_src_remove_{ix}")),
                        ),
                )
            });
        if let Some(reason) = ineligible_reason {
            row_el = row_el.child(
                div()
                    .text_size(theme.ui_text(11.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(reason),
            );
        } else if !row.selected {
            row_el = row_el.child(
                div().flex().child(
                    components::Button::new(
                        format!("worktree_finish_add_source_{ix}"),
                        language.text("Include in this finish", "加入本次收尾"),
                    )
                    .style(components::ButtonStyle::Filled)
                    .on_click(theme, cx, move |this, _, window, cx| {
                        toggle_source(this, ix, cx);
                        window.focus(&this.focus, cx);
                    })
                    .debug_selector(move || format!("worktree_finish_add_source_{ix}")),
                ),
            );
        } else if let Some(summary) = preview_summary {
            row_el = row_el.child(
                div()
                    .border_t_1()
                    .border_color(theme.colors.stroke.subtle)
                    .pt_2()
                    .text_size(theme.ui_text(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(summary),
            );
        }

        let conflict_paths = matching_run
            .as_ref()
            .filter(|run| matches!(run.phase, RunPhase::AwaitingConfirm { .. }))
            .and_then(|run| run.sources.iter().find(|source| source.path == row.path))
            .and_then(|source| source.preview.ready())
            .map(|preview| preview.conflict_paths.as_slice())
            .unwrap_or_default();
        if row.selected && !conflict_paths.is_empty() {
            let expanded = draft.expanded_conflict_paths.contains(&row.path);
            let source_path = row.path.clone();
            row_el = row_el.child(
                components::Button::new(
                    format!("worktree_finish_conflicts_toggle_{ix}"),
                    language.text(
                        if expanded {
                            "Hide conflict files"
                        } else {
                            "Show conflict files"
                        },
                        if expanded {
                            "收合衝突檔案"
                        } else {
                            "查看衝突檔案"
                        },
                    ),
                )
                .style(components::ButtonStyle::Subtle)
                .on_click(theme, cx, move |this, _e, _w, cx| {
                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                        if draft.expanded_conflict_paths.contains(&source_path) {
                            draft
                                .expanded_conflict_paths
                                .retain(|path| path != &source_path);
                        } else {
                            draft.expanded_conflict_paths.push(source_path.clone());
                        }
                    }
                    cx.notify();
                })
                .debug_selector(move || format!("worktree_finish_conflicts_toggle_{ix}")),
            );
            if expanded {
                let mut paths = div()
                    .id(("worktree_finish_conflicts", ix))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(scaled_px(120.0))
                    .overflow_y_scroll();
                for (path_ix, path) in conflict_paths.iter().enumerate() {
                    paths = paths.child(
                        div()
                            .text_size(theme.ui_text(11.0))
                            .text_color(theme.colors.status.warning.foreground)
                            .debug_selector(move || {
                                format!("worktree_finish_conflict_path_{ix}_{path_ix}")
                            })
                            .child(path.display().to_string()),
                    );
                }
                row_el = row_el.child(paths).child(
                    div()
                        .text_size(theme.ui_text(11.0))
                        .text_color(theme.colors.foreground.secondary)
                        .child(language.text(
                            "If a conflict occurs, the run pauses at its execution worktree. Open it from the queue to resolve conflicts, then recheck and continue.",
                            "若發生衝突，執行會在該工作樹暫停。可從佇列開啟分頁處理衝突，再重新檢查並繼續。",
                        )),
                );
            }
        }

        if row.selected && row.squash {
            let preview_msg = matching_run
                .as_ref()
                .and_then(|run| run.sources.iter().find(|s| s.path == row.path))
                .and_then(|s| s.squash_message.clone());
            let display_msg = row
                .squash_message
                .clone()
                .or(preview_msg)
                .unwrap_or_else(|| {
                    format!(
                        "Squash merge {} into {}",
                        row.branch.as_deref().unwrap_or(""),
                        draft.target_branch
                    )
                });
            let is_editing = draft.editing_squash_row == Some(ix);
            if is_editing {
                row_el = row_el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .child(this.worktree_finish_squash_input.clone()),
                        )
                        .child(
                            components::Button::new(
                                format!("worktree_finish_squash_msg_save_{ix}"),
                                language.text("Apply", "套用"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, cx| {
                                    let text = this
                                        .worktree_finish_squash_input
                                        .read_with(cx, |i, _| i.text().to_string());
                                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                        if let Some(r) = draft.rows.get_mut(ix) {
                                            r.squash_message =
                                                (!text.trim().is_empty()).then_some(text);
                                        }
                                        draft.editing_squash_row = None;
                                    }
                                    trigger_preview_if_needed(this);
                                    cx.notify();
                                },
                            ),
                        ),
                );
            } else {
                let msg_for_edit = display_msg.clone();
                row_el = row_el.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .text_size(theme.ui_text(11.0))
                                .text_color(theme.colors.foreground.secondary)
                                .child(format!(
                                    "{} {}",
                                    language.text("Squash message:", "Squash 訊息："),
                                    display_msg.lines().next().unwrap_or("")
                                )),
                        )
                        .child(
                            components::Button::new(
                                format!("worktree_finish_squash_msg_edit_{ix}"),
                                language.text("Edit", "編輯"),
                            )
                            .style(components::ButtonStyle::Subtle)
                            .on_click(
                                theme,
                                cx,
                                move |this, _e, _w, cx| {
                                    this.worktree_finish_squash_input.update(cx, |input, cx| {
                                        input.set_text(msg_for_edit.clone(), cx);
                                    });
                                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                        draft.editing_squash_row = Some(ix);
                                    }
                                    cx.notify();
                                },
                            ),
                        ),
                );
            }
        }

        if let Some(preview) = matching_run
            .as_ref()
            .and_then(|run| run.sources.iter().find(|source| source.path == row.path))
            .and_then(|source| source.preview.ready())
        {
            let expanded = draft.expanded_changes.contains(&row.path);
            let change_path = row.path.clone();
            let label = match language {
                Language::English => format!(
                    "{} commits · {} changed paths {}",
                    preview.ahead,
                    preview.touched_paths.len(),
                    if expanded { "▴" } else { "▾" }
                ),
                Language::TraditionalChinese => format!(
                    "{} 筆提交 · {} 個變更路徑 {}",
                    preview.ahead,
                    preview.touched_paths.len(),
                    if expanded { "▴" } else { "▾" }
                ),
            };
            let can_expand = preview.commit_subjects.len() > 3 || !preview.touched_paths.is_empty();
            if can_expand {
                row_el = row_el.child(
                    div().flex().child(
                        components::Button::new(format!("worktree_finish_changes_{ix}"), label)
                            .style(components::ButtonStyle::Subtle)
                            .on_click(theme, cx, move |this, _, _, cx| {
                                if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                    if draft.expanded_changes.contains(&change_path) {
                                        draft.expanded_changes.retain(|path| path != &change_path);
                                    } else {
                                        draft.expanded_changes.push(change_path.clone());
                                    }
                                }
                                cx.notify();
                            })
                            .debug_selector(move || format!("worktree_finish_changes_{ix}")),
                    ),
                );
            }
            let limit = if expanded {
                preview.commit_subjects.len()
            } else {
                3
            };
            for (index, subject) in preview.commit_subjects.iter().take(limit).enumerate() {
                row_el = row_el.child(
                    div()
                        .id(("worktree_finish_commit", index))
                        .debug_selector(move || format!("worktree_finish_commit_{index}"))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icons::svg_icon(
                            "icons/git_commit.svg",
                            theme.colors.foreground.secondary,
                            scaled_px(14.0),
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .when(!expanded, |d| d.truncate())
                                .text_size(theme.ui_text(12.0))
                                .child(subject.clone()),
                        )
                        .gitcomet_tooltip(theme, subject.clone().into()),
                );
            }
            if expanded {
                if !preview.touched_paths.is_empty() {
                    row_el = row_el.child(title(theme, language.text("Changed paths", "變更路徑")));
                }
                for path in &preview.touched_paths {
                    row_el = row_el.child(
                        div()
                            .text_size(theme.ui_text(12.0))
                            .child(path.display().to_string()),
                    );
                }
            }
        }
        detail = detail.child(row_el);
    }

    let mut summary_box = div()
        .debug_selector(|| "worktree_finish_confirm_summary".to_string())
        .px_2()
        .py_1()
        .flex()
        .flex_col()
        .gap_1();

    let mut effective_requests = selected_requests.clone();
    if let Some(run) = &matching_run {
        for request in &mut effective_requests {
            if run
                .sources
                .iter()
                .any(|source| source.path == request.path && source.cleanup_disqualified.is_some())
            {
                request.remove_after = false;
            }
        }
    }
    for line in finish_impact(
        language,
        draft.mode,
        &effective_requests,
        &draft.target_branch,
    ) {
        summary_box = summary_box.child(
            div()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.primary)
                .child(line),
        );
    }

    if draft.mode == FinishMode::MergeInto && selected_requests.len() > 1 {
        summary_box = summary_box.child(description(
            theme,
            language
                .text(
                    "Individual previews use the initial target. Earlier merges may affect later results.",
                    "各來源的個別預覽以起始目標為準。之前的合併可能影響後續結果。",
                )
                .to_owned(),
        ));
    }
    if let Some(run) = &matching_run {
        for source in run.sources.iter().filter(|source| source.remove_after) {
            if let Some(reason) = &source.cleanup_disqualified {
                summary_box = summary_box.child(description(
                    theme,
                    format!(
                        "{} · {} · {}",
                        source.path.display(),
                        language.text("Folder will be kept", "將保留資料夾"),
                        super::queue::blocker_text(reason, language)
                    ),
                ));
            }
        }
        for blocker in &run.preview_blockers {
            summary_box = summary_box.child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.status.danger.foreground)
                    .child(format!("✕ {blocker}")),
            );
        }
        for warning in &run.preview_warnings {
            summary_box = summary_box.child(
                div()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.status.warning.foreground)
                    .child(format!("⚠ {warning}")),
            );
        }
    }

    let confirm_label: SharedString = confirm_label(
        language,
        draft.mode,
        &selected_requests,
        &draft.target_branch,
    )
    .into();
    let confirm_ready = matching_run.as_ref().and_then(|run| {
        if !run.can_confirm() {
            return None;
        }
        let RunPhase::AwaitingConfirm { fingerprint } = run.phase else {
            return None;
        };
        Some((run.id, fingerprint))
    });

    let blocked_preview = matching_run
        .as_ref()
        .filter(|run| matches!(run.phase, RunPhase::AwaitingConfirm { .. }) && !run.can_confirm());
    let confirmation_hint = if confirm_ready.is_some() {
        None
    } else if busy {
        Some(
            language
                .text(
                    "A finish run is already in progress. Open its queue to continue.",
                    "收尾作業進行中，可開啟佇列繼續。",
                )
                .to_owned(),
        )
    } else if draft.target_branch.is_empty() {
        Some(
            language
                .text("Choose a local target branch.", "請先選擇本機目標分支。")
                .to_owned(),
        )
    } else if selected_requests.is_empty() && draft.next_candidate().is_none() {
        Some(language.text(
            "No available source. Choose a different target or check out a local branch in another worktree.",
            "目前沒有可用來源。請改選目標，或在其他工作樹簽出本機分支。",
        ).to_owned())
    } else if selected_requests.is_empty() {
        Some(
            language
                .text(
                    "Select a source worktree to preview the operation.",
                    "勾選來源工作樹即可預覽收尾。",
                )
                .to_owned(),
        )
    } else if let Some(run) = blocked_preview {
        Some(run.preview_blockers.first().cloned().unwrap_or_else(|| {
            language
                .text(
                    "The target commit or a source preview could not be verified.",
                    "無法確認目標提交或來源工作樹的預覽。",
                )
                .to_owned()
        }))
    } else {
        Some(
            language
                .text(
                    "Checking the selected branches and worktrees…",
                    "正在檢查所選分支與工作樹…",
                )
                .to_owned(),
        )
    };

    div()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .relative()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1()
                .px_2()
                .py_1()
                .bg(theme.colors.surface.panel)
                .child(title(
                    theme,
                    language.text("Finish worktrees", "收尾工作樹"),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(mode_row)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(theme.ui_text(12.0))
                                        .text_color(theme.colors.foreground.secondary)
                                        .child(language.text("Target branch", "目標分支")),
                                )
                                .child(target_button),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("worktree_finish_direction")
                        .debug_selector(|| "worktree_finish_direction".into())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme.ui_text(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if draft.batch_mode {
                            match language {
                                Language::English => {
                                    format!("Sources · {} selected", selected_requests.len())
                                }
                                Language::TraditionalChinese => {
                                    format!("來源工作樹 · 已選 {} 筆", selected_requests.len())
                                }
                            }
                        } else {
                            selected_requests
                                .first()
                                .map(|s| {
                                    format!("{}  {}", language.text("Source", "來源"), s.branch)
                                })
                                .unwrap_or_default()
                        })
                        .gitcomet_tooltip(theme, confirm_label.clone()),
                )
                .when(
                    !draft.batch_mode && draft.next_candidate().is_some(),
                    |bar| {
                        bar.child(
                            components::Button::new(
                                "worktree_finish_batch_mode",
                                language.text("+ Add sources", "＋ 加入來源"),
                            )
                            .style(components::ButtonStyle::Outlined)
                            .on_click(theme, cx, |this, _, window, cx| {
                                if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                    draft.batch_mode = true;
                                    draft.editing_squash_row = None;
                                    this.selected_path =
                                        draft.next_candidate().map(|r| r.path.clone());
                                    scroll_to_focus(this);
                                    window.focus(&this.focus, cx);
                                }
                                cx.notify();
                            })
                            .debug_selector(|| "worktree_finish_batch_mode".to_owned()),
                        )
                    },
                )
                .when(draft.batch_mode && selected_requests.len() == 1, |bar| {
                    bar.child(
                        components::Button::new(
                            "worktree_finish_single_mode",
                            language.text("Hide list", "收合清單"),
                        )
                        .style(components::ButtonStyle::Subtle)
                        .on_click(theme, cx, |this, _, _, cx| {
                            if let Some(draft) = this.worktree_finish_setup.as_mut() {
                                draft.batch_mode = false;
                                this.selected_path = draft
                                    .rows
                                    .iter()
                                    .find(|row| row.selected)
                                    .map(|row| row.path.clone());
                            }
                            cx.notify();
                        })
                        .debug_selector(|| "worktree_finish_single_mode".to_owned()),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .border_t_1()
                .border_b_1()
                .border_color(theme.colors.stroke.default)
                .when(draft.batch_mode, |body| {
                    body.child(
                        div()
                            .w(relative(0.36))
                            .max_w(scaled_px(380.0))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .border_r_1()
                            .border_color(theme.colors.stroke.default)
                            .child(rows_container),
                    )
                })
                .child(detail),
        )
        .child(
            div()
                .id("worktree_finish_batch_summary")
                .max_h(scaled_px(140.0))
                .overflow_y_scroll()
                .when(!selected_requests.is_empty(), |summary| {
                    summary.child(summary_box)
                })
                .children(host_summary.map(|summary| description(theme, summary))),
        )
        .child(
            div()
                .flex_none()
                .px_3()
                .py_2()
                .bg(theme.colors.surface.panel)
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .when_some(confirmation_hint, |footer, hint| {
                    footer.child(
                        div()
                            .id("worktree_finish_confirm_hint")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme.ui_text(12.0))
                            .text_color(if blocked_preview.is_some() {
                                theme.colors.status.danger.foreground
                            } else {
                                theme.colors.foreground.secondary
                            })
                            .debug_selector(|| "worktree_finish_confirm_hint".to_string())
                            .child(hint.clone())
                            .gitcomet_tooltip(theme, hint.into()),
                    )
                })
                .when(blocked_preview.is_some(), |footer| {
                    footer.child(
                        components::Button::new(
                            "worktree_finish_preview_again",
                            language.text("Refresh preview", "重新預覽"),
                        )
                        .style(components::ButtonStyle::Outlined)
                        .on_click(theme, cx, |this, _, _, cx| {
                            if let Some(draft) = &mut this.worktree_finish_setup {
                                draft.preview_request = PreviewRequest::Idle;
                            }
                            trigger_preview_if_needed(this);
                            cx.notify();
                        })
                        .debug_selector(|| "worktree_finish_preview_again".to_string()),
                    )
                })
                .child(
                    components::Button::new(
                        "worktree_finish_setup_cancel",
                        language.text("Cancel", "取消"),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, |this, _event, _window, cx| this.close(cx)),
                )
                .child(
                    components::Button::new("worktree_finish_confirm_go", confirm_label.clone())
                        .style(components::ButtonStyle::Filled)
                        .truncate_label()
                        .disabled(confirm_ready.is_none())
                        .on_click(theme, cx, move |this, _e, _window, cx| {
                            let Some((run_id, fingerprint)) = confirm_ready else {
                                return;
                            };
                            let terminals = running_terminal_paths(this);
                            this.store
                                .dispatch(Msg::WorktreeFinish(WorktreeFinishMsg::Confirm {
                                    run_id,
                                    fingerprint,
                                    running_terminal_paths: terminals,
                                }));
                            this.open_queue(repo_id, run_id, cx);
                        })
                        .max_w(relative(0.58))
                        .gitcomet_tooltip(theme, confirm_label)
                        .debug_selector(|| "worktree_finish_confirm_go".to_string()),
                ),
        )
        .children(target_menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_finish_impact_tracks_source_order_target_and_cleanup_opt_ins() {
        let mut sources = [
            FinishSourceRequest::new(
                PathBuf::from("/work/first checkout"),
                "feature/first".into(),
            ),
            FinishSourceRequest::new(PathBuf::from("/work/second"), "feature/second".into()),
        ];
        let merge = finish_impact(
            Language::English,
            FinishMode::MergeInto,
            &sources,
            "release/v2",
        );
        assert_eq!(
            merge[0],
            "release/v2 receives commits from feature/first, feature/second, in the listed order."
        );
        assert_eq!(merge[1], "Keep all source worktree folders.");
        sources[0].remove_after = true;
        sources[0].squash = true;
        sources.reverse();
        let rebase = finish_impact(
            Language::TraditionalChinese,
            FinishMode::RebaseOnto,
            &sources,
            "trunk",
        );
        assert!(rebase[0].contains("feature/second、feature/first"));
        assert!(rebase[0].contains("「trunk」維持原有提交"));
        let cleanup = rebase
            .iter()
            .find(|line| line.contains("/work/first checkout"))
            .unwrap();
        assert!(!cleanup.contains("/work/second"));
        assert!(
            rebase
                .iter()
                .any(|line| line.contains("其他來源資料夾及所有本機分支"))
        );
        assert!(!rebase.iter().any(|line| line.contains("標記為已合併")));
        assert!(finish_impact(Language::English, FinishMode::MergeInto, &[], "trunk").is_empty());
    }

    #[test]
    fn githalo_gui_finish_label_names_the_operation_sources_and_target() {
        let sources = ["feature/login", "feature/logout"]
            .map(|name| FinishSourceRequest::new(PathBuf::from(name), name.to_owned()));
        assert_eq!(
            confirm_label(
                Language::English,
                FinishMode::MergeInto,
                &sources[..1],
                "main"
            ),
            "Merge feature/login into main"
        );
        assert_eq!(
            confirm_label(
                Language::TraditionalChinese,
                FinishMode::RebaseOnto,
                &sources[..1],
                "main"
            ),
            "將 feature/login 變基至 main"
        );
        assert_eq!(
            confirm_label(
                Language::TraditionalChinese,
                FinishMode::MergeInto,
                &sources,
                "develop"
            ),
            "將 2 個分支合併至 develop"
        );
        assert_eq!(
            confirm_label(Language::English, FinishMode::RebaseOnto, &[], "main"),
            "Rebase"
        );
    }
}
