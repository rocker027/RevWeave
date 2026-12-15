//! The finish plan list: the target, the sources in execution order, the
//! other worktrees and those that cannot be finished, each with its reason.
use super::WorktreeFinishView;
use super::setup::{
    SetupDraft, SetupSourceRow, check_slot, move_source, toggle_source, trigger_preview_if_needed,
};
use crate::localization::Language;
use crate::view::worktree_actions::compact_name;
use crate::view::*;
use gitcomet_state::model::{FinishMode, Loadable, WorktreeFinishRun};
use std::path::Path;

mod drag;
mod menu;
use drag::{SourceDrag, SourceDragPreview, place_source};
pub(in crate::view) use menu::{close_verb_menu, verb_menu};

/// What a row does in this finish. Squash keeps the source in the plan and
/// only sets its existing squash option; Git behaviour is unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::view) enum Verb {
    Finish,
    Squash,
    Skip,
}

impl Verb {
    pub(in crate::view) fn of(row: &SetupSourceRow) -> Self {
        match (row.selected, row.squash) {
            (false, _) => Self::Skip,
            (true, false) => Self::Finish,
            (true, true) => Self::Squash,
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Finish => language.text("Finish", "收尾"),
            Self::Squash => language.text("Squash", "壓成單筆"),
            Self::Skip => language.text("Skip", "略過"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Finish => "finish",
            Self::Squash => "squash",
            Self::Skip => "skip",
        }
    }
}

/// Why a worktree cannot be a source for `target`, or `None` when it can.
pub(in crate::view) fn ineligible_reason(
    row: &SetupSourceRow,
    target: &str,
    language: Language,
) -> Option<&'static str> {
    if row.bare {
        Some(language.text("Bare worktree", "Bare 工作樹"))
    } else if row.detached {
        Some(language.text(
            "Detached HEAD: a local branch is needed",
            "分離 HEAD，需要本機分支才能收尾",
        ))
    } else if row.branch.as_deref() == Some(target) {
        Some(language.text("Same as target branch", "與目標分支相同"))
    } else if row.branch.as_deref().is_none_or(str::is_empty) {
        Some(language.text("No local branch", "無本機分支"))
    } else {
        None
    }
}

/// The scroll container's child index of the row shown at `display_pos`,
/// counting the target row and the group headers before it.
pub(in crate::view) fn scroll_index(draft: &SetupDraft, display_pos: usize) -> usize {
    let rows = draft.display_rows();
    let planned = rows.iter().filter(|(_, row)| row.selected).count();
    let others = rows
        .iter()
        .filter(|(_, row)| !row.selected && row.eligible(&draft.target_branch))
        .count();
    list_child_index(planned, others, display_pos)
}

/// The list's child index of the row at `display_pos`, given how many rows
/// are planned and how many others can be finished.
fn list_child_index(planned: usize, others: usize, display_pos: usize) -> usize {
    // The target row and the plan header always come first.
    let base = 2;
    if display_pos < planned {
        base + display_pos
    } else if display_pos < planned + others {
        // The "Other worktrees" header comes before them.
        base + display_pos + 1
    } else {
        // That header, when shown, and the "Cannot be finished" header.
        base + display_pos + usize::from(others > 0) + 1
    }
}

fn row_index(draft: &SetupDraft, path: &Path) -> Option<usize> {
    draft.rows.iter().position(|row| row.path == path)
}

/// Applies a row's verb: Skip leaves the plan, Finish and Squash join it at
/// the end (or stay where they are) with the squash option set to match.
pub(in crate::view) fn set_verb(
    this: &mut WorktreeFinishView,
    index: usize,
    verb: Verb,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(draft) = this.worktree_finish_setup.as_ref() else {
        return;
    };
    let Some(row) = draft.rows.get(index) else {
        return;
    };
    if !row.eligible(&draft.target_branch) {
        return;
    }
    let path = row.path.clone();
    if row.selected != (verb != Verb::Skip) {
        toggle_source(this, index, cx);
    }
    if verb == Verb::Skip {
        return;
    }
    let Some(draft) = this.worktree_finish_setup.as_mut() else {
        return;
    };
    if let Some(row) = row_index(draft, &path).and_then(|ix| draft.rows.get_mut(ix))
        && row.squash != (verb == Verb::Squash)
    {
        row.squash = verb == Verb::Squash;
        draft.editing_squash_row = None;
        trigger_preview_if_needed(this);
    }
    this.selected_path = Some(path);
    cx.notify();
}

/// The `S` key: toggles squash on a source already in the plan.
pub(in crate::view) fn toggle_squash(
    this: &mut WorktreeFinishView,
    index: usize,
    cx: &mut gpui::Context<WorktreeFinishView>,
) {
    let Some(row) = this
        .worktree_finish_setup
        .as_ref()
        .and_then(|draft| draft.rows.get(index))
        .filter(|row| row.selected)
    else {
        return;
    };
    let verb = if row.squash {
        Verb::Finish
    } else {
        Verb::Squash
    };
    set_verb(this, index, verb, cx);
}

fn group_header(
    theme: AppTheme,
    id: &'static str,
    label: String,
    hint: Option<&'static str>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .pt_2()
        .pb_1()
        .child(
            div()
                .flex_none()
                .text_size(theme.ui_text(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .children(hint.map(|hint| {
            div()
                .min_w_0()
                .truncate()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(hint)
        }))
}

fn icon_button(
    theme: AppTheme,
    id: String,
    icon: &'static str,
    disabled: bool,
    scale: ui_scale::UiScale,
) -> components::Button {
    components::Button::new(id, "")
        .start_slot(icons::svg_icon(
            icon,
            theme.colors.foreground.secondary,
            ui_scale::scaler(scale)(12.0),
        ))
        .style(components::ButtonStyle::Subtle)
        .disabled(disabled)
}

struct RowContext<'a> {
    draft: &'a SetupDraft,
    run: Option<&'a WorktreeFinishRun>,
    planned: usize,
    language: Language,
    scale: ui_scale::UiScale,
}

fn status_text(ctx: &RowContext<'_>, row: &SetupSourceRow) -> Option<String> {
    if let Some(reason) = ineligible_reason(row, &ctx.draft.target_branch, ctx.language) {
        return Some(reason.to_owned());
    }
    if !row.selected {
        return None;
    }
    let run = ctx.run?;
    let position = run.sources.iter().position(|s| s.path == row.path)?;
    Some(match &run.sources[position].preview {
        Loadable::Loading | Loadable::NotLoaded => {
            ctx.language.text("Previewing…", "預覽中…").to_owned()
        }
        Loadable::Error(err) => format!("⚠ {err}"),
        Loadable::Ready(preview) => super::preview::summary(
            ctx.language,
            ctx.draft.mode,
            preview,
            row.squash,
            position > 0,
        ),
    })
}

fn source_row(
    this: &WorktreeFinishView,
    ctx: &RowContext<'_>,
    index: usize,
    row: &SetupSourceRow,
    order: Option<usize>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::AnyElement {
    let theme = this.theme;
    let language = ctx.language;
    let scaled_px = ui_scale::scaler(ctx.scale);
    let eligible = row.eligible(&ctx.draft.target_branch);
    let focused = this.selected_path.as_ref() == Some(&row.path);
    let branch_label = row
        .branch
        .clone()
        .unwrap_or_else(|| language.text("(detached)", "（分離 HEAD）").to_string());
    let short_path = row
        .path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| row.path.display().to_string());
    let verb = Verb::of(row);
    let inspect_path = row.path.clone();

    let mut first = div().flex().items_center().gap_1().min_w_0();
    first = first.child(
        div()
            .id(("worktree_finish_grip", index))
            .debug_selector(move || format!("worktree_finish_grip_{index}"))
            .flex_none()
            .w(scaled_px(12.0))
            .text_size(theme.ui_text(12.0))
            .text_color(theme.colors.foreground.secondary)
            .when(eligible, |grip| {
                let label = branch_label.clone();
                grip.cursor(gpui::CursorStyle::OpenHand)
                    .child("⠿")
                    .on_drag(
                        SourceDrag {
                            path: row.path.clone(),
                        },
                        move |_, _, _, cx| {
                            cx.new(|_| SourceDragPreview {
                                theme,
                                label: label.clone(),
                            })
                        },
                    )
                    .gitcomet_tooltip(
                        theme,
                        language.text("Drag to reorder", "拖曳以調整順序").into(),
                    )
            }),
    );
    first = first.child(
        div()
            .flex_none()
            .w(scaled_px(18.0))
            .h(scaled_px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(scaled_px(9.0))
            .when(order.is_some(), |badge| {
                badge.bg(theme.colors.interaction.selected_background)
            })
            .text_size(theme.ui_text(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.colors.foreground.secondary)
            .child(order.map_or_else(|| "·".to_owned(), |n| n.to_string())),
    );
    if eligible {
        first = first.child(
            components::Button::new(
                format!("worktree_finish_src_verb_{index}"),
                verb.label(language),
            )
            .style(components::ButtonStyle::Outlined)
            .selected(verb == Verb::Squash)
            .end_slot(icons::svg_icon(
                "icons/chevron_down.svg",
                theme.colors.foreground.secondary,
                scaled_px(12.0),
            ))
            .open(ctx.draft.verb_menu.is_some_and(|(ix, _)| ix == index))
            .on_click_with_bounds(theme, cx, move |this, _, bounds, _, cx| {
                if let Some(draft) = this.worktree_finish_setup.as_mut() {
                    draft.verb_menu = Some((index, bounds.bottom_left()));
                    draft.target_picker_anchor = None;
                }
                cx.notify();
            })
            .flex_none()
            .gitcomet_tooltip(
                theme,
                language
                    .text(
                        "Finish, squash or skip this worktree",
                        "收尾、壓成單筆或略過這棵工作樹",
                    )
                    .into(),
            )
            .debug_selector(move || format!("worktree_finish_src_verb_{index}")),
        );
    }
    first = first.child(
        components::Button::new(
            format!("worktree_finish_src_inspect_{index}"),
            compact_name(&branch_label),
        )
        .truncate_label()
        .style(components::ButtonStyle::Subtle)
        .on_click(theme, cx, move |this, _, window, cx| {
            this.selected_path = Some(inspect_path.clone());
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
        .debug_selector(move || format!("worktree_finish_src_inspect_{index}")),
    );
    if let Some(order) = order {
        first = first
            .child(
                icon_button(
                    theme,
                    format!("worktree_finish_src_up_{index}"),
                    "icons/arrow_up.svg",
                    order == 1,
                    ctx.scale,
                )
                .on_click(theme, cx, move |this, _, _, cx| {
                    move_source(this, index, true, cx);
                })
                .gitcomet_tooltip(theme, language.text("Move up", "上移").into())
                .debug_selector(move || format!("worktree_finish_src_up_{index}")),
            )
            .child(
                icon_button(
                    theme,
                    format!("worktree_finish_src_down_{index}"),
                    "icons/arrow_down.svg",
                    order == ctx.planned,
                    ctx.scale,
                )
                .on_click(theme, cx, move |this, _, _, cx| {
                    move_source(this, index, false, cx);
                })
                .gitcomet_tooltip(theme, language.text("Move down", "下移").into())
                .debug_selector(move || format!("worktree_finish_src_down_{index}")),
            );
    }

    let detail = match status_text(ctx, row) {
        Some(status) if short_path != branch_label => format!("{short_path} · {status}"),
        Some(status) => status,
        None => short_path,
    };
    let mut second = div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .pl(scaled_px(36.0))
        .child(
            div()
                .id(("worktree_finish_src_status", index))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme.ui_text(11.0))
                .text_color(theme.colors.foreground.secondary)
                .child(detail.clone())
                .gitcomet_tooltip(theme, format!("{}\n{detail}", row.path.display()).into()),
        );
    if order.is_some() {
        let can_remove = !row.is_primary;
        second = second.child(
            components::Button::new(
                format!("worktree_finish_src_folder_{index}"),
                language.text("Remove folder", "移除資料夾"),
            )
            .start_slot(check_slot(theme, row.remove_after, ctx.scale))
            .style(components::ButtonStyle::Subtle)
            .disabled(!can_remove)
            .on_click(theme, cx, move |this, _, _, cx| {
                if let Some(draft) = this.worktree_finish_setup.as_mut()
                    && let Some(row) = draft.rows.get_mut(index)
                    && !row.is_primary
                {
                    row.remove_after = !row.remove_after;
                }
                trigger_preview_if_needed(this);
                cx.notify();
            })
            .flex_none()
            .gitcomet_tooltip(
                theme,
                language
                    .text(
                        "Remove this folder after the whole finish, once its checks pass",
                        "整批收尾完成且檢查通過後，移除這個資料夾",
                    )
                    .into(),
            )
            .debug_selector(move || format!("worktree_finish_src_folder_{index}")),
        );
    }

    let drop_path = row.path.clone();
    let slot = order.map(|n| n - 1);
    div()
        .id(("worktree_finish_row", index))
        .debug_selector(move || format!("worktree_finish_row_{index}"))
        .flex_none()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .px_2()
        .py_1()
        .border_l_2()
        .border_color(if focused {
            theme.colors.interaction.selected_indicator
        } else {
            theme.colors.surface.panel
        })
        .when(focused, |row| {
            row.bg(theme.colors.interaction.selected_background)
        })
        // Element opacity would defeat partial redraw; dim the text instead.
        .when(!eligible, |row| {
            row.text_color(theme.disabled_color(theme.colors.foreground.primary))
        })
        .when(eligible, |row| {
            row.on_drop(cx.listener(move |this, drag: &SourceDrag, _, cx| {
                cx.stop_propagation();
                if drag.path != drop_path {
                    // Dropping on another worktree outside the plan takes
                    // the dragged one out as well.
                    place_source(this, &drag.path, slot, cx);
                }
            }))
            .on_drag_over::<SourceDrag>(move |style, _, _, _| {
                style.bg(with_alpha(theme.colors.accent.foreground, 0.12))
            })
        })
        .child(first)
        .child(second)
        .into_any_element()
}

/// The list column of the plan. `target` is the target branch picker.
pub(in crate::view) fn list(
    this: &WorktreeFinishView,
    draft: &SetupDraft,
    run: Option<&WorktreeFinishRun>,
    target: gpui::AnyElement,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let rows = draft.display_rows();
    let planned = rows.iter().filter(|(_, row)| row.selected).count();
    let ctx = RowContext {
        draft,
        run,
        planned,
        language,
        scale: ui_scale::UiScale::current(cx),
    };
    let mut list = div()
        .id("worktree_finish_sources_list")
        .track_scroll(&this.sources_scroll)
        .debug_selector(|| "worktree_finish_sources_list".to_string())
        .py_1()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll();

    list = list.child(
        div()
            .id("worktree_finish_target_anchor")
            .debug_selector(|| "worktree_finish_target_anchor".to_owned())
            .flex_none()
            .mx_2()
            .my_1()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(theme.radii.row))
            .border_1()
            .border_color(theme.colors.stroke.default)
            .child(
                div()
                    .flex_none()
                    .text_size(theme.ui_text(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.accent.foreground)
                    .child(match draft.mode {
                        FinishMode::MergeInto => language.text("Merge into", "合併到"),
                        FinishMode::RebaseOnto => language.text("Rebase onto", "變基到"),
                    }),
            )
            .child(div().min_w_0().flex_1().child(target)),
    );

    let plan_hint = (planned == 0).then(|| {
        language.text(
            "Choose Finish on a worktree below, or press Space.",
            "在下方工作樹選「收尾」，或按空白鍵排入。",
        )
    });
    list = list.child(
        group_header(
            theme,
            "worktree_finish_plan_header",
            match language {
                Language::English => format!("Finish plan · {planned}"),
                Language::TraditionalChinese => format!("收尾計畫 · {planned}"),
            },
            plan_hint,
        )
        .on_drop(cx.listener(|this, drag: &SourceDrag, _, cx| {
            place_source(this, &drag.path, Some(0), cx);
        }))
        .on_drag_over::<SourceDrag>(move |style, _, _, _| {
            style.bg(with_alpha(theme.colors.accent.foreground, 0.12))
        }),
    );

    let mut order = 0;
    let mut group = 0;
    for (index, row) in rows.iter().copied() {
        let next_group = if row.selected {
            0
        } else if row.eligible(&draft.target_branch) {
            1
        } else {
            2
        };
        if next_group != group {
            group = next_group;
            let count = rows
                .iter()
                .filter(|(_, r)| !r.selected && (group == 1) == r.eligible(&draft.target_branch))
                .count();
            list = list.child(if group == 1 {
                group_header(
                    theme,
                    "worktree_finish_other_header",
                    match language {
                        Language::English => format!("Other worktrees · {count}"),
                        Language::TraditionalChinese => format!("其他工作樹 · {count}"),
                    },
                    Some(language.text(
                        "Drop a planned worktree here to skip it",
                        "把計畫中的工作樹拖到這裡即可略過",
                    )),
                )
                .on_drop(cx.listener(|this, drag: &SourceDrag, _, cx| {
                    place_source(this, &drag.path, None, cx);
                }))
                .on_drag_over::<SourceDrag>(move |style, _, _, _| {
                    style.bg(with_alpha(theme.colors.accent.foreground, 0.12))
                })
            } else {
                group_header(
                    theme,
                    "worktree_finish_ineligible_header",
                    match language {
                        Language::English => format!("Cannot be finished · {count}"),
                        Language::TraditionalChinese => format!("無法收尾 · {count}"),
                    },
                    None,
                )
            });
        }
        let row_order = row.selected.then(|| {
            order += 1;
            order
        });
        list = list.child(source_row(this, &ctx, index, row, row_order, cx));
    }
    if draft.rows.is_empty() {
        list = list.child(
            div()
                .px_2()
                .text_size(theme.ui_text(12.0))
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("No worktrees loaded yet.", "尚未載入工作樹清單。")),
        );
    }
    list
}

/// One line naming the plan's keys, in words: the UI font lacks ⌘ and ⌥.
pub(in crate::view) fn key_hint(language: Language) -> String {
    let up = components::alt_shortcut("↑");
    let down = components::alt_shortcut("↓");
    match language {
        Language::English => {
            format!("Space Add or skip · S Squash · {up} / {down} Move · Drag ⠿ to reorder")
        }
        Language::TraditionalChinese => {
            format!("空白鍵 排入／略過 · S 壓成單筆 · {up}／{down} 調整順序 · 拖曳 ⠿ 排序")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row(name: &str, selected: bool) -> SetupSourceRow {
        SetupSourceRow {
            path: PathBuf::from(format!("/tmp/{name}")),
            branch: Some(name.to_owned()),
            detached: false,
            bare: false,
            is_primary: false,
            selected,
            squash: false,
            remove_after: false,
            squash_message: None,
        }
    }

    #[test]
    fn verbs_name_the_existing_source_options() {
        let mut source = row("a", false);
        assert_eq!(Verb::of(&source), Verb::Skip);
        source.selected = true;
        assert_eq!(Verb::of(&source), Verb::Finish);
        source.squash = true;
        assert_eq!(Verb::of(&source), Verb::Squash);
    }

    #[test]
    fn ineligible_rows_say_why() {
        let language = Language::TraditionalChinese;
        let mut detached = row("a", false);
        detached.detached = true;
        assert!(ineligible_reason(&detached, "main", language).is_some());
        assert_eq!(
            ineligible_reason(&row("main", false), "main", language),
            Some("與目標分支相同")
        );
        assert_eq!(ineligible_reason(&row("a", false), "main", language), None);
    }

    #[test]
    fn list_child_index_counts_every_header_before_the_row() {
        // Target, plan header, 2 planned, other header, 3 others, ineligible header.
        assert_eq!(list_child_index(2, 3, 0), 2);
        assert_eq!(list_child_index(2, 3, 1), 3);
        assert_eq!(list_child_index(2, 3, 2), 5);
        assert_eq!(list_child_index(2, 3, 4), 7);
        assert_eq!(list_child_index(2, 3, 5), 9);
        // No other worktrees: the ineligible header follows the plan.
        assert_eq!(list_child_index(1, 0, 1), 4);
    }

    #[test]
    fn key_hint_names_modifiers_in_words() {
        for language in [Language::English, Language::TraditionalChinese] {
            let hint = key_hint(language);
            assert!(!hint.contains('⌘') && !hint.contains('⌥'), "{hint}");
        }
    }
}
