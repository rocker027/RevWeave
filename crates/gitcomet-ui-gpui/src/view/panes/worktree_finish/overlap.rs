//! Path intersection is a review hint, independent of merge-tree conflicts.
use super::{VisibilityChanged, WorktreeFinishView, setup::SetupDraft};
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::Language;
use crate::view::*;
use gitcomet_state::model::{FinishMode, RunPhase, WorktreeFinishRun};
use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
mod inspection;
pub(super) use inspection::Inspection;
use inspection::Selection;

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
    section = section.child(
        div()
            .text_size(theme.ui_text(12.0))
            .text_color(theme.colors.foreground.secondary)
            .child(language.text(
                "Shared paths may merge cleanly. Pick the two source tips to inspect.",
                "共同改檔不一定衝突。請選擇要比較的左右兩個來源。",
            )),
    );
    let mut list = div()
        .id("finish_shared_paths")
        .flex()
        .flex_col()
        .gap_1()
        .max_h(ui_scale::scaler(ui_scale::UiScale::current(cx))(246.))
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
                .control_interaction(
                    controls::InteractionStyle::new(theme),
                    controls::InteractionState::default()
                        .selected(selected, theme.colors.interaction.selected_background),
                )
                .text_size(theme.ui_text(12.))
                .text_color(theme.colors.accent.foreground)
                .child(format!(
                    "{} {} ({})",
                    if selected { "▾" } else { "▸" },
                    label,
                    owners.len()
                ))
                .debug_selector(move || format!("finish_shared_path_{i}"))
                .on_activate(
                    false,
                    controls::ControlActivation::Action,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = this.worktree_finish_setup.as_mut() {
                            draft.shared_path = (!selected).then(|| key.clone());
                            draft.shared_pair = None;
                            cx.notify();
                        }
                    }),
                )
                .gitcomet_tooltip(theme, label.into()),
        );
        if !selected {
            continue;
        }
        let pair = chosen_pair(draft, &owners);
        let Some(selection) = Selection::capture(run, draft, path, pair) else {
            continue;
        };
        let [left, right] = pair;
        let controls = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .child(compare_button(
                "finish_shared_file".to_string(),
                language.text("Compare file", "比較此檔"),
                selection.clone(),
                false,
                theme,
                cx,
            ))
            .child(compare_button(
                format!("finish_compare_{left}_{right}"),
                language.text("Full comparison", "完整比較"),
                selection.clone(),
                true,
                theme,
                cx,
            ));
        list = list.child(controls);
        for &index in &owners {
            let mut row = div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .debug_selector(move || format!("finish_shared_source_{index}"));
            for (side, label) in [language.text("Left", "左"), language.text("Right", "右")]
                .into_iter()
                .enumerate()
            {
                let id = format!("finish_shared_side_{side}_{index}");
                let previous = selection.clone();
                row = row.child(
                    components::Button::new(id.clone(), label)
                        .style(components::ButtonStyle::Subtle)
                        .selected(pair[side] == index)
                        .on_click(theme, cx, move |this, _, _, cx| {
                            if previous.current(this)
                                && let Some(draft) = this.worktree_finish_setup.as_mut()
                            {
                                let mut next = pair;
                                if pair[1 - side] == index {
                                    next.swap(0, 1);
                                } else {
                                    next[side] = index;
                                }
                                draft.shared_pair = Some(next);
                                cx.notify();
                            }
                        })
                        .debug_selector(move || id.clone()),
                );
            }
            let source = &run.sources[index];
            let text = format!(
                "{}  {}",
                source.branch,
                source.locked_head.as_ref().expect("pinned").short()
            );
            list = list.child(
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme.ui_text(12.))
                        .id(("finish_shared_name", index))
                        .child(text.clone())
                        .gitcomet_tooltip(theme, text.into()),
                ),
            );
        }
    }
    Some(section.child(list))
}

fn chosen_pair(draft: &SetupDraft, owners: &[usize]) -> [usize; 2] {
    draft
        .shared_pair
        .filter(|[a, b]| a != b && owners.contains(a) && owners.contains(b))
        .unwrap_or([owners[0], owners[1]])
}

fn compare_button(
    id: String,
    label: impl Into<SharedString>,
    selection: Selection,
    full: bool,
    theme: AppTheme,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> AnyElement {
    components::Button::new(id.clone(), label)
        .style(if full {
            components::ButtonStyle::Outlined
        } else {
            components::ButtonStyle::Filled
        })
        .on_click(theme, cx, move |this, _, window, cx| {
            if selection.current(this) {
                // The clicked control unmounts as soon as the preview opens.
                window.focus(&this.focus, cx);
                inspection::open(this, selection.clone(), full, cx);
            }
        })
        .debug_selector(move || id.clone())
        .into_any_element()
}
