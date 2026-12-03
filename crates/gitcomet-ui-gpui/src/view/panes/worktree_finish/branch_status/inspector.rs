//! The right-hand branch inspector: semantic state badge, verdict card,
//! latest commit metadata, upstream/worktree tracking, unique commits, and
//! contextual actions.

use super::WorktreeFinishView;
use super::model::{self, RowLock};
use super::rows::{self, Measured};
use crate::localization::Language;
use crate::view::*;
use gitcomet_core::branch_status::{BranchBaseState, BranchBaseStatus};

pub(super) fn detail(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = this.theme;
    let language = Language::current(cx);
    let pane = div()
        .id("branch_status_detail")
        .debug_selector(|| "branch_status_detail".to_string())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&this.branch_status_detail_scroll)
        .pl_3()
        .pr(components::Scrollbar::gutter(
            components::ScrollbarAxis::Vertical,
        ))
        .py_3()
        .flex()
        .flex_col()
        .gap_3();
    let selected = this
        .branch_status
        .as_ref()
        .and_then(|draft| draft.selected.as_ref());
    let Some(status) = selected.and_then(|name| measured.statuses.iter().find(|s| &s.name == name))
    else {
        return pane.child(components::empty_state_message(
            theme,
            language.text(
                "Select a branch to see its details.",
                "選擇左側分支查看詳情。",
            ),
        ));
    };
    let repo = model::repo_by_id(&this.state, repo_id);
    pane.child(header_section(theme, language, status, cx))
        .child(latest_commit_card(
            this, repo_id, measured, status, repo, cx,
        ))
        .child(tracking_card(this, language, measured, status, repo))
        .child(unique_commits_card(this, repo_id, measured, status, cx))
        .child(actions_bar(this, repo_id, measured, status, repo, cx))
}

fn state_colors(theme: AppTheme, state: BranchBaseState) -> crate::theme::StatusColorSet {
    match state {
        BranchBaseState::SameAsBase => theme.colors.status.success,
        BranchBaseState::Contained => theme.colors.status.info,
        BranchBaseState::LikelySquashed => theme.colors.status.warning,
        BranchBaseState::Ahead => crate::theme::StatusColorSet {
            foreground: theme.colors.accent.foreground,
            background: theme.colors.accent.subtle_background,
            border: theme.colors.interaction.selected_indicator,
        },
        BranchBaseState::Diverged => theme.colors.status.danger,
    }
}

fn header_section(
    theme: AppTheme,
    language: Language,
    status: &BranchBaseStatus,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let state = status.state();
    let colors = state_colors(theme, state);
    let scaled_px = ui_scale::scaler(ui_scale::UiScale::current(cx));
    let branch_name = status.name.clone();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme.ui_text(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(status.name.clone()),
                )
                .child(
                    components::Button::new("branch_status_copy_name", "")
                        .style(components::ButtonStyle::Outlined)
                        .start_slot(icons::svg_icon(
                            "icons/copy.svg",
                            theme.colors.foreground.secondary,
                            scaled_px(12.0),
                        ))
                        .on_click(theme, cx, move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                branch_name.clone(),
                            ));
                        })
                        .gitcomet_tooltip(
                            theme,
                            language.text("Copy branch name", "複製分支名稱").into(),
                        )
                        .debug_selector(|| "branch_status_copy_name".to_string()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(state_pill(theme, language, state, colors))
                .child(metric_pill(
                    theme,
                    match language {
                        Language::English => format!("↑ {} ahead", status.ahead),
                        Language::TraditionalChinese => format!("↑ 領先 {}", status.ahead),
                    },
                ))
                .child(metric_pill(
                    theme,
                    match language {
                        Language::English => format!("↓ {} behind", status.behind),
                        Language::TraditionalChinese => format!("↓ 落後 {}", status.behind),
                    },
                )),
        )
        .child(
            div()
                .p_2p5()
                .rounded(px(theme.radii.row))
                .bg(theme.colors.surface.raised)
                .border_1()
                .border_color(theme.colors.stroke.subtle)
                .border_l_2()
                .border_color(colors.foreground)
                .text_size(theme.ui_text(12.0))
                .child(rows::verdict(language, state)),
        )
}

fn state_pill(
    theme: AppTheme,
    language: Language,
    state: BranchBaseState,
    colors: crate::theme::StatusColorSet,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(colors.background)
        .border_1()
        .border_color(colors.border)
        .text_size(theme.ui_text(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colors.foreground)
        .child(div().size(px(6.0)).rounded_full().bg(colors.foreground))
        .child(rows::state_label(language, state))
}

fn metric_pill(theme: AppTheme, label: String) -> gpui::Div {
    div()
        .px_2()
        .py_0p5()
        .rounded(px(theme.radii.control))
        .bg(theme.colors.surface.canvas)
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .text_size(theme.ui_text(11.5))
        .text_color(theme.colors.foreground.secondary)
        .child(label)
}

fn inspector_card(theme: AppTheme, title: &'static str) -> gpui::Div {
    div()
        .p_2p5()
        .rounded(px(8.0))
        .bg(theme.colors.surface.canvas)
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_size(theme.ui_text(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.colors.foreground.secondary)
                .child(title),
        )
}

fn latest_commit_card(
    this: &WorktreeFinishView,
    _repo_id: RepoId,
    measured: &Measured,
    status: &BranchBaseStatus,
    repo: Option<&RepoState>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let short_sha: String = status.tip.as_ref().chars().take(10).collect();
    let full_sha = status.tip.as_ref().to_owned();
    let ref_meta = repo
        .and_then(|repo| repo.ref_metadata.ready())
        .and_then(|map| map.get(&status.name));
    let fallback_commit = repo
        .and_then(|repo| repo.branch_commits.as_ref())
        .filter(|slot| slot.base_tip == measured.base.tip && slot.tip == status.tip)
        .and_then(|slot| slot.result.ready())
        .and_then(|listed| listed.commits.first());
    let summary = ref_meta
        .map(|meta| meta.summary.as_str())
        .or_else(|| fallback_commit.map(|commit| commit.summary.as_ref()));
    let author = ref_meta
        .map(|meta| meta.author.as_str())
        .or_else(|| fallback_commit.map(|commit| commit.author.as_ref()));
    let relative_time = ref_meta
        .map(|meta| {
            crate::view::date_time::format_relative_time(
                meta.committed_at,
                std::time::SystemTime::now(),
            )
        })
        .filter(|text| !text.is_empty());

    let mut card = inspector_card(theme, language.text("Latest commit", "最新提交"));
    if let Some(summary) = summary {
        card = card.child(
            div()
                .text_size(theme.ui_text(12.5))
                .font_weight(FontWeight::MEDIUM)
                .child(summary.to_owned()),
        );
    }
    let sha_button = components::Button::new("branch_status_copy_sha", short_sha)
        .style(components::ButtonStyle::Outlined)
        .on_click(theme, cx, move |_, _, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(full_sha.clone()));
        })
        .gitcomet_tooltip(
            theme,
            language.text("Copy commit SHA", "複製提交 SHA").into(),
        )
        .debug_selector(|| "branch_status_copy_sha".to_string());
    let mut meta_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_size(theme.ui_text(11.0))
        .text_color(theme.colors.foreground.secondary)
        .child(sha_button);
    if let Some(author) = author {
        meta_row = meta_row.child(author.to_owned());
    }
    if let Some(relative_time) = relative_time {
        meta_row = meta_row.child(format!("· {relative_time}"));
    }
    card.child(meta_row)
}

fn tracking_card(
    this: &WorktreeFinishView,
    language: Language,
    measured: &Measured,
    status: &BranchBaseStatus,
    repo: Option<&RepoState>,
) -> gpui::Div {
    let theme = this.theme;
    let mut card = inspector_card(theme, language.text("Tracking & location", "追蹤與位置"));
    let remote_only = repo.is_some_and(|repo| model::remote_only(repo, &status.name).is_some());
    let upstream_text = match repo.and_then(|repo| model::upstream_info(repo, &status.name)) {
        _ if remote_only => language
            .text(
                "Remote branch only; no local branch",
                "僅存在遠端，本機沒有對應分支",
            )
            .to_owned(),
        Some((upstream, Some(div))) if div.ahead > 0 => match language {
            Language::English => format!("{upstream} ({} unpushed)", div.ahead),
            Language::TraditionalChinese => format!("{upstream}（未推送 {}）", div.ahead),
        },
        Some((upstream, _)) => upstream,
        None => language
            .text("No upstream configured", "未設定 upstream")
            .to_owned(),
    };
    let worktree_text = repo
        .and_then(|repo| model::holding_worktree(repo, &status.name))
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| language.text("None", "無關聯工作樹").to_owned());
    card = card
        .child(fact_row(
            theme,
            language.text("Upstream", "上游追蹤"),
            upstream_text,
        ))
        .child(fact_row(
            theme,
            language.text("Worktree", "工作樹"),
            worktree_text,
        ));
    if let Some(lock) =
        repo.and_then(|repo| model::row_lock(&this.state, repo, &measured.base.refname, status))
    {
        card = card.child(lock_fact_row(theme, language, lock));
    }
    card
}

fn lock_fact_row(theme: AppTheme, language: Language, lock: RowLock) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(theme.ui_text(12.0))
        .child(
            div()
                .w(px(76.0))
                .flex_shrink_0()
                .text_color(theme.colors.foreground.secondary)
                .child(language.text("Protection", "保護狀態")),
        )
        .child(rows::tag(theme, rows::lock_label(language, lock)))
}

fn fact_row(theme: AppTheme, label: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap_2()
        .text_size(theme.ui_text(12.0))
        .child(
            div()
                .w(px(76.0))
                .flex_shrink_0()
                .text_color(theme.colors.foreground.secondary)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

fn unique_commits_card(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    status: &BranchBaseStatus,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    div()
        .p_2p5()
        .rounded(px(8.0))
        .bg(theme.colors.surface.canvas)
        .border_1()
        .border_color(theme.colors.stroke.subtle)
        .child(super::commits::section(this, repo_id, measured, status, cx))
}

fn actions_bar(
    this: &WorktreeFinishView,
    repo_id: RepoId,
    measured: &Measured,
    status: &BranchBaseStatus,
    repo: Option<&RepoState>,
    cx: &mut gpui::Context<WorktreeFinishView>,
) -> gpui::Div {
    let theme = this.theme;
    let language = Language::current(cx);
    let finish_path = repo.and_then(|repo| {
        model::finishable_worktree(&this.state, repo, &measured.base.refname, status)
    });
    div()
        .pt_2()
        .border_t_1()
        .border_color(theme.colors.stroke.subtle)
        .flex()
        .flex_wrap()
        .gap_2()
        .child(super::row_menu::reveal_button(this, repo_id, status, cx))
        .when_some(finish_path, |bar, path| {
            bar.child(
                components::Button::new(
                    "branch_status_finish",
                    language.text("Finish worktree…", "前往工作樹收尾…"),
                )
                .style(components::ButtonStyle::Outlined)
                .on_click(theme, cx, move |this, _, window, cx| {
                    this.open(
                        repo_id,
                        super::super::WorktreePopoverKind::FinishSetup {
                            preselected: vec![path.clone()],
                            target: None,
                            mode: None,
                        },
                        None,
                        window,
                        cx,
                    );
                })
                .debug_selector(|| "branch_status_finish".to_string()),
            )
        })
}
