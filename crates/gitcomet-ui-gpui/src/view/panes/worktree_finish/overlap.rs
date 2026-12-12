//! Path intersection is a review hint, independent of merge-tree conflicts.
use super::{VisibilityChanged, WorktreeFinishView, setup::SetupDraft};
use crate::localization::Language;
use crate::view::*;
use gitcomet_state::model::{FinishMode, RunPhase, WorktreeFinishRun};
use std::collections::BTreeMap;
use std::path::Path;

fn shared_paths(run: &WorktreeFinishRun) -> BTreeMap<&Path, Vec<usize>> {
    let mut paths = BTreeMap::<&Path, Vec<usize>>::new();
    if run.mode != FinishMode::MergeInto
        || run.sources.len() < 2
        || !matches!(run.phase, RunPhase::AwaitingConfirm { .. })
        || run
            .sources
            .iter()
            .any(|source| source.locked_head.is_none() || source.preview.ready().is_none())
    {
        return paths;
    }
    for (i, source) in run.sources.iter().enumerate() {
        if let Some(preview) = source.preview.ready() {
            for path in &preview.touched_paths {
                let owners = paths.entry(path).or_default();
                if owners.last() != Some(&i) {
                    owners.push(i);
                }
            }
        }
    }
    paths.retain(|_, owners| owners.len() > 1);
    paths
}

pub(super) fn section(
    run: &WorktreeFinishRun,
    draft: &SetupDraft,
    theme: AppTheme,
    language: Language,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> Option<gpui::Div> {
    let paths = shared_paths(run);
    if paths.is_empty() {
        return None;
    }
    let mut section = div().flex_none().flex().flex_col().gap_1().min_w_0().child(
        components::Button::new(
            "finish_shared_toggle",
            format!(
                "{} {} ({})",
                if draft.show_shared { "▾" } else { "▸" },
                language.text("Paths changed by multiple sources", "多個來源共同修改"),
                paths.len()
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .on_click(theme, cx, |this, _, _, cx| {
            if let Some(draft) = this.worktree_finish_setup.as_mut() {
                draft.show_shared = !draft.show_shared;
                cx.notify();
            }
        })
        .debug_selector(|| "finish_shared_toggle".to_string()),
    );
    if !draft.show_shared {
        return Some(section);
    }
    section = section.child(div().text_size(theme.ui_text(12.0)).text_color(theme.colors.foreground.secondary)
        .child(language.text("Shared paths may merge cleanly. Compare source tips, then reopen Finish to return.","共同改檔不一定衝突。比較分支後可從「收尾」返回。")));
    let mut list = div()
        .id("finish_shared_paths")
        .flex()
        .flex_col()
        .gap_1()
        .max_h(ui_scale::scaler(ui_scale::UiScale::current(cx))(180.))
        .overflow_y_scroll();
    for (i, (path, owners)) in paths.into_iter().enumerate() {
        let selected = draft.shared_path.as_deref() == Some(path);
        let key = path.to_path_buf();
        let label = path.display().to_string();
        list = list.child(
            div()
                .id(("finish_shared_path", i))
                .flex_none()
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .text_size(theme.ui_text(12.))
                .text_color(theme.colors.accent.foreground)
                .child(format!(
                    "{} {} ({})",
                    if selected { "▾" } else { "▸" },
                    label,
                    owners.len()
                ))
                .debug_selector(move || format!("finish_shared_path_{i}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(draft) = this.worktree_finish_setup.as_mut() {
                        draft.shared_path = (!selected).then(|| key.clone());
                        cx.notify();
                    }
                }))
                .gitcomet_tooltip(theme, label.into()),
        );
        if !selected {
            continue;
        }
        for &index in &owners {
            list = list.child(
                div()
                    .flex_none()
                    .text_size(theme.ui_text(12.))
                    .child(run.sources[index].branch.clone())
                    .debug_selector(move || format!("finish_shared_source_{index}")),
            );
        }
        for (offset, &left) in owners.iter().enumerate() {
            for &right in &owners[offset + 1..] {
                let (a, b) = (&run.sources[left], &run.sources[right]);
                let run_id = run.id;
                let id = format!("finish_compare_{left}_{right}");
                list = list.child(
                    components::Button::new(
                        id.clone(),
                        format!(
                            "{} {} → {}",
                            language.text("Compare", "比較"),
                            a.branch,
                            b.branch
                        ),
                    )
                    .style(components::ButtonStyle::Outlined)
                    .on_click(theme, cx, move |this, _, window, cx| {
                        let Some(draft) = this.worktree_finish_setup.as_ref() else {
                            return;
                        };
                        let Some(current) = this.state.worktree_finish_runs.iter().find(|r| {
                            r.id == run_id
                                && draft.matches_run(r)
                                && matches!(r.phase, RunPhase::AwaitingConfirm { .. })
                        }) else {
                            return;
                        };
                        let (a, b) = (&current.sources[left], &current.sources[right]);
                        let (Some(from), Some(to)) = (a.locked_head.clone(), b.locked_head.clone())
                        else {
                            return;
                        };
                        let repo_id = current.origin_repo_id;
                        let message = Msg::CompareWithOptions {
                            repo_id,
                            from,
                            to: Some(to),
                            options: gitcomet_core::services::ComparisonOptions::direct(),
                            from_label: a.branch.clone(),
                            to_label: b.branch.clone(),
                        };
                        let Some(root) = this.root_view.upgrade() else {
                            return;
                        };
                        this.route = None;
                        this.focus_return = None;
                        cx.emit(VisibilityChanged);
                        cx.notify();
                        window.defer(cx, move |window, cx| {
                            root.update(cx, |root, cx| {
                                if root.state.active_repo == Some(repo_id) {
                                    root.leave_worktree_page(window, cx);
                                    root.review_local_changes(repo_id, window, cx);
                                    root.store.dispatch(message);
                                }
                            })
                        });
                    })
                    .debug_selector(move || id.clone()),
                );
            }
        }
    }
    Some(section.child(list))
}
