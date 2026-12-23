//! The details pane with nothing selected: the status sections with their
//! actions and resize handles, and the commit box.

mod commit_split;

use super::*;
use crate::localization::{Language, text};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionRead {
    Loading,
    Unavailable,
    Ready,
}

impl SectionRead {
    fn for_area(repo: &RepoState, area: DiffArea) -> Self {
        let loading = match area {
            DiffArea::Unstaged => repo.worktree_status_is_loading(),
            DiffArea::Staged => repo.staged_status_is_loading(),
        };
        if loading {
            Self::Loading
        } else if repo.status_entries_for_area(area).is_some() {
            Self::Ready
        } else if repo.open.is_loading() {
            // A parked tab has no file list until its backend is back.
            Self::Loading
        } else {
            Self::Unavailable
        }
    }
}

/// One status section's numbers, as its header and body read them.
#[derive(Clone, Copy)]
struct StatusSectionState {
    count: usize,
    selected: usize,
    read: SectionRead,
    labels: StatusActionLabels,
}

/// What every piece of the status view reads, gathered once per render.
struct StatusViewInputs {
    theme: AppTheme,
    ui_scale: ui_scale::UiScale,
    ui_scale_percent: u32,
    repo_id: Option<RepoId>,
    repo_key: u64,
    local_actions_in_flight: bool,
    split_change_tracking: bool,
    icon_muted: gpui::Rgba,
    unstaged: StatusSectionState,
    untracked: StatusSectionState,
    split_unstaged: StatusSectionState,
    staged: StatusSectionState,
}

impl StatusViewInputs {
    fn state(&self, section: StatusSection) -> StatusSectionState {
        match section {
            StatusSection::CombinedUnstaged => self.unstaged,
            StatusSection::Untracked => self.untracked,
            StatusSection::Unstaged => self.split_unstaged,
            StatusSection::Staged => self.staged,
        }
    }
}

/// A split's (top, bottom) heights; `None` until the container is measured.
type SplitHeights = Option<(Pixels, Pixels)>;

/// The fixed ids and wording of one status section's pieces.
#[derive(Clone, Copy)]
struct StatusSectionNames {
    section: StatusSection,
    header_id: &'static str,
    controls_id_prefix: &'static str,
    spinner_id: &'static str,
    empty_icon: &'static str,
    title: (&'static str, &'static str),
    empty_title: (&'static str, &'static str),
    empty_hint: (&'static str, &'static str),
}

impl StatusSectionNames {
    fn is_top_section(self) -> bool {
        matches!(
            self.section,
            StatusSection::CombinedUnstaged | StatusSection::Untracked
        )
    }
}

const STATUS_CLOSE_ICON_PX: f32 = 12.0;

const COMBINED_UNSTAGED_NAMES: StatusSectionNames = StatusSectionNames {
    section: StatusSection::CombinedUnstaged,
    header_id: "unstaged_header",
    controls_id_prefix: "status_unstaged",
    spinner_id: "unstaged_actions_spinner",
    empty_icon: "icons/check.svg",
    title: ("Unstaged", "未暫存"),
    empty_title: ("No unstaged changes", "沒有未暫存的變更"),
    empty_hint: (
        "Edits to tracked files show up here.",
        "已追蹤檔案的變更會顯示在這裡。",
    ),
};

const UNTRACKED_NAMES: StatusSectionNames = StatusSectionNames {
    section: StatusSection::Untracked,
    header_id: "untracked_header",
    controls_id_prefix: "status_untracked",
    spinner_id: "untracked_actions_spinner",
    empty_icon: "icons/plus.svg",
    title: ("Untracked", "未追蹤"),
    empty_title: ("No untracked files", "沒有未追蹤的檔案"),
    empty_hint: ("New files show up here.", "新增的檔案會顯示在這裡。"),
};

const SPLIT_UNSTAGED_NAMES: StatusSectionNames = StatusSectionNames {
    section: StatusSection::Unstaged,
    header_id: "split_unstaged_header",
    controls_id_prefix: "status_split_unstaged",
    spinner_id: "split_unstaged_actions_spinner",
    empty_icon: "icons/check.svg",
    ..COMBINED_UNSTAGED_NAMES
};

const STAGED_NAMES: StatusSectionNames = StatusSectionNames {
    section: StatusSection::Staged,
    header_id: "staged_header",
    controls_id_prefix: "status_staged",
    spinner_id: "staged_actions_spinner",
    empty_icon: "icons/check.svg",
    title: ("Staged", "已暫存"),
    empty_title: ("Nothing staged yet", "尚未暫存任何變更"),
    empty_hint: (
        "Stage files to include them in your commit.",
        "暫存檔案後，就能將變更納入提交。",
    ),
};

impl DetailsPaneView {
    pub(super) fn status_sections_view(&mut self, cx: &mut gpui::Context<Self>) -> AnyElement {
        if self
            .active_repo()
            .is_some_and(|repo| matches!(repo.open, Loadable::Error(_)))
        {
            return components::empty_state(
                self.theme,
                text(cx, "Changes unavailable", "無法取得變更"),
                text(
                    cx,
                    "Reopen the repository to see its changes.",
                    "重新開啟儲存庫後，即可檢視變更。",
                ),
            )
            .debug_selector(|| "status_repository_unavailable".to_owned())
            .into_any_element();
        }
        if self.active_repo().is_some_and(RepoState::is_bare) {
            return components::empty_state(
                self.theme,
                text(cx, "No working tree in bare mode", "裸儲存庫沒有工作樹"),
                text(cx, "Select a commit to browse its files and changes. Fetch and push remain available.", "選取提交即可瀏覽檔案與變更。仍可執行擷取和推送。"),
            )
            .debug_selector(|| "bare_mode_status".to_owned())
            .into_any_element();
        }
        let v = self.status_view_inputs(cx);
        let status_sections = self.status_sections_column(&v, cx);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .h_full()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.finish_status_section_resize(cx);
                }),
            )
            .child(if v.repo_id.is_some() {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .children(self.commit_split_view(cx))
                    .child(status_sections)
                    .child(
                        // A rule above the commit box, in the same hairline as
                        // the pane dividers.
                        div()
                            .px_2()
                            .py_2()
                            .border_t_1()
                            .border_color(v.theme.colors.stroke.subtle)
                            .child(self.commit_box(cx)),
                    )
                    .into_any_element()
            } else {
                components::empty_state(
                    v.theme,
                    text(cx, "Changes", "變更"),
                    text(cx, "No repository selected.", "未選取儲存庫。"),
                )
                .into_any_element()
            })
            .into_any_element()
    }

    /// The paths a section lists, in its display order.
    fn status_section_paths(&self, section: StatusSection) -> Vec<std::path::PathBuf> {
        self.active_repo()
            .and_then(|repo| self.status_section_entries(repo, section))
            .map_or_else(Vec::new, |entries| entries.path_vec())
    }

    fn status_view_inputs(&self, cx: &mut gpui::Context<Self>) -> StatusViewInputs {
        let theme = self.theme;
        let ui_scale = self.ui_scale();
        let repo = self.active_repo();
        let repo_id = repo.map(|repo| repo.id);
        let repo_key = repo_id.map(|id| id.0).unwrap_or(0);
        let local_actions_in_flight = repo.is_some_and(|repo| repo.local_actions_in_flight > 0);
        let split_change_tracking = self.change_tracking_view == ChangeTrackingView::SplitUntracked;
        let readiness = |area| {
            repo.map_or(SectionRead::Unavailable, |repo| {
                SectionRead::for_area(repo, area)
            })
        };
        let worktree_read = readiness(DiffArea::Unstaged);
        let staged_read = readiness(DiffArea::Staged);
        // A hidden section needs neither its own sort nor an active-row lookup.
        let summary = |section, visible: bool, read| {
            let Some(repo) = repo.filter(|_| visible && read == SectionRead::Ready) else {
                return (0, 0);
            };
            let count = self
                .status_section_entries(repo, section)
                .map_or(0, |entries| entries.len());
            let selected = if count == 0 {
                0
            } else {
                self.status_section_action_count(repo.id, section)
            };
            (count, selected)
        };
        let (staged_count, selected_staged) = summary(StatusSection::Staged, true, staged_read);
        let (unstaged_count, selected_combined_unstaged) = summary(
            StatusSection::CombinedUnstaged,
            !split_change_tracking,
            worktree_read,
        );
        let (untracked_count, selected_untracked) = summary(
            StatusSection::Untracked,
            split_change_tracking,
            worktree_read,
        );
        let (split_unstaged_count, selected_split_unstaged) = summary(
            StatusSection::Unstaged,
            split_change_tracking,
            worktree_read,
        );
        let icon_muted = with_alpha(
            theme.colors.accent.foreground,
            if theme.is_dark { 0.72 } else { 0.82 },
        );
        let ui_scale_percent = crate::ui_scale::current(cx).percent;

        // Measured last frame by the probe on the sections container; the
        // prepaint callback refreshes the window when it changes. Unmeasured on
        // the very first frame, which reads as "plenty of room" and settles on
        // the next one.
        let header_width = self
            .current_status_sections_bounds()
            .map(|bounds| bounds.size.width)
            .unwrap_or(Pixels::MAX);
        let char_width = |label: &str| {
            label
                .chars()
                .map(|character| if character.is_ascii() { 1 } else { 2 })
                .sum::<usize>()
        };
        let count_chars = |word: &str, count: usize| char_width(word) + 3 + count.to_string().len();
        let close_width =
            (ui_scale.px(STATUS_CLOSE_ICON_PX) + components::icon_pad_x(ui_scale) * 2.0 + px(2.0))
                .max(components::control_height(ui_scale));
        let close_gap = ui_scale::design_px_from_percent(STATUS_HEADER_GAP_PX, ui_scale_percent);
        let labels_for = |names: StatusSectionNames, action_label_chars: &[usize]| {
            let available_width = if names.is_top_section() {
                header_width - close_width - close_gap
            } else {
                header_width
            };
            status_action_labels_for_width(
                available_width,
                char_width(text(cx, names.title.0, names.title.1)),
                names.section != StatusSection::Staged,
                action_label_chars,
                local_actions_in_flight,
                ui_scale_percent,
                theme.metrics,
            )
        };
        let stage = text(cx, "Stage", "暫存");
        let discard = text(cx, "Discard", "捨棄");
        let unstage = text(cx, "Unstage", "取消暫存");
        let stage_all_changes = char_width(text(cx, "Stage all changes", "全部暫存"));
        let stage_all = char_width(text(cx, "Stage all", "全部暫存"));
        let unstage_all = char_width(text(cx, "Unstage all changes", "全部取消暫存"));
        let unstaged_labels = if selected_combined_unstaged > 0 {
            labels_for(
                COMBINED_UNSTAGED_NAMES,
                &[
                    count_chars(stage, selected_combined_unstaged),
                    count_chars(discard, selected_combined_unstaged),
                    stage_all_changes,
                ],
            )
        } else {
            labels_for(COMBINED_UNSTAGED_NAMES, &[stage_all_changes])
        };
        let untracked_labels = if selected_untracked > 0 {
            labels_for(
                UNTRACKED_NAMES,
                &[
                    count_chars(stage, selected_untracked),
                    count_chars(discard, selected_untracked),
                    stage_all,
                ],
            )
        } else {
            labels_for(UNTRACKED_NAMES, &[stage_all])
        };
        let split_unstaged_labels = if selected_split_unstaged > 0 {
            labels_for(
                SPLIT_UNSTAGED_NAMES,
                &[
                    count_chars(stage, selected_split_unstaged),
                    count_chars(discard, selected_split_unstaged),
                    stage_all,
                ],
            )
        } else {
            labels_for(SPLIT_UNSTAGED_NAMES, &[stage_all])
        };
        let staged_labels = if selected_staged > 0 {
            labels_for(
                STAGED_NAMES,
                &[count_chars(unstage, selected_staged), unstage_all],
            )
        } else {
            labels_for(STAGED_NAMES, &[unstage_all])
        };

        StatusViewInputs {
            theme,
            ui_scale,
            ui_scale_percent,
            repo_id,
            repo_key,
            local_actions_in_flight,
            split_change_tracking,
            icon_muted,
            unstaged: StatusSectionState {
                count: unstaged_count,
                selected: selected_combined_unstaged,
                read: worktree_read,
                labels: unstaged_labels,
            },
            untracked: StatusSectionState {
                count: untracked_count,
                selected: selected_untracked,
                read: worktree_read,
                labels: untracked_labels,
            },
            split_unstaged: StatusSectionState {
                count: split_unstaged_count,
                selected: selected_split_unstaged,
                read: worktree_read,
                labels: split_unstaged_labels,
            },
            staged: StatusSectionState {
                count: staged_count,
                selected: selected_staged,
                read: staged_read,
                labels: staged_labels,
            },
        }
    }

    /// Build only actions the header can display.
    fn status_section_actions(
        &mut self,
        v: &StatusViewInputs,
        names: StatusSectionNames,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let state = v.state(names.section);
        if state.read != SectionRead::Ready || state.count == 0 {
            return None;
        }
        let controls = v.repo_id.map(|repo_id| {
            self.file_list_controls(
                crate::view::rows::FileListId::Status(names.section),
                repo_id,
                names.controls_id_prefix,
                false,
                cx,
            )
        });
        let compact = state.labels == StatusActionLabels::Compact;
        let fit = |button: Stateful<Div>| button.when(compact, |b| b.px(v.ui_scale.px(4.0)));
        let mut actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when(compact, |d| d.gap_1().flex_wrap());
        if let Some(controls) = controls {
            actions = actions.child(controls);
        }
        if v.local_actions_in_flight {
            actions = actions.child(
                svg_spinner(
                    (names.spinner_id, v.repo_key),
                    with_alpha(
                        v.theme.colors.accent.foreground,
                        if v.theme.is_dark { 0.72 } else { 0.82 },
                    ),
                    v.ui_scale.px(14.0),
                )
                .into_any_element(),
            );
        }
        if state.selected > 0 {
            let stage_ids = match names.section {
                StatusSection::CombinedUnstaged => Some((
                    "stage_selected",
                    Some("stage_selected_button"),
                    "discard_selected",
                )),
                StatusSection::Untracked => Some((
                    "stage_selected_untracked",
                    None,
                    "discard_selected_untracked",
                )),
                StatusSection::Unstaged => Some((
                    "stage_selected_split_unstaged",
                    None,
                    "discard_selected_split_unstaged",
                )),
                StatusSection::Staged => None,
            };
            if let Some((stage, selector, discard)) = stage_ids {
                actions = actions
                    .child(fit(Self::stage_selected_button(
                        v,
                        stage,
                        selector,
                        names.section,
                        cx,
                    )))
                    .child(fit(Self::discard_selected_button(
                        v,
                        discard,
                        names.section,
                        cx,
                    )));
            } else {
                actions = actions.child(fit(Self::unstage_selected_button(v, cx)));
            }
        }
        let all = match names.section {
            StatusSection::CombinedUnstaged => Self::stage_all_button(v, cx),
            StatusSection::Untracked => Self::stage_all_untracked_button(v, cx),
            StatusSection::Unstaged => Self::stage_all_split_unstaged_button(v, cx),
            StatusSection::Staged => Self::unstage_all_button(v, cx),
        };
        Some(actions.child(fit(all)).into_any_element())
    }

    /// The dashed card an empty section shows, in the style of the sidebar's
    /// empty sections.
    fn status_empty_card(
        theme: AppTheme,
        ui_scale: crate::ui_scale::UiScale,
        names: StatusSectionNames,
        cx: &App,
    ) -> Div {
        div().w_full().px_2().py_2().child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .border_1()
                .border_dashed()
                .border_color(theme.colors.stroke.default)
                .rounded(px(6.0))
                .text_size(theme.ui_text(13.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.colors.foreground.primary)
                        .child(svg_icon(
                            names.empty_icon,
                            theme.colors.foreground.secondary,
                            ui_scale.px(14.0),
                        ))
                        .child(text(cx, names.empty_title.0, names.empty_title.1)),
                )
                .child(
                    div()
                        .text_color(theme.colors.foreground.secondary)
                        .child(text(cx, names.empty_hint.0, names.empty_hint.1)),
                ),
        )
    }

    /// A section's file list, or its loading or empty message.
    fn status_section_body(
        &mut self,
        v: &StatusViewInputs,
        names: StatusSectionNames,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let state = v.state(names.section);
        let prefix = names.controls_id_prefix;
        match state.read {
            SectionRead::Loading => {
                components::empty_state_message(v.theme, text(cx, "Loading…", "載入中…"))
                    .debug_selector(move || format!("{prefix}_loading"))
                    .into_any_element()
            }
            SectionRead::Unavailable => components::empty_state_message(
                v.theme,
                text(
                    cx,
                    "Changes unavailable. Press F5 to reload.",
                    "無法取得變更。按 F5 重新載入。",
                ),
            )
            .debug_selector(move || format!("{prefix}_error"))
            .into_any_element(),
            SectionRead::Ready
                if state.count == 0
                    && v.repo_id.is_some_and(|repo_id| {
                        let list = crate::view::rows::FileListId::Status(names.section);
                        !self
                            .file_controller(repo_id, list)
                            .borrow()
                            .query
                            .is_empty()
                    }) =>
            {
                components::empty_state_message(
                    v.theme,
                    text(
                        cx,
                        "No files shown. Press Esc to clear the filter.",
                        "沒有符合的檔案。按 Esc 清除篩選。",
                    ),
                )
                .debug_selector(move || format!("{prefix}_filtered"))
                .into_any_element()
            }
            SectionRead::Ready if state.count == 0 => {
                Self::status_empty_card(v.theme, v.ui_scale, names, cx)
                    .debug_selector(move || format!("{prefix}_empty"))
                    .into_any_element()
            }
            SectionRead::Ready => self.status_list(cx, names.section, state.count),
        }
    }

    /// The section's focusable container: header on top, list filling the rest.
    fn status_section_frame(
        &mut self,
        v: &StatusViewInputs,
        names: StatusSectionNames,
        cx: &mut gpui::Context<Self>,
    ) -> Div {
        let actions = self.status_section_actions(v, names, cx);
        let body = self.status_section_body(v, names, cx);
        let label = text(cx, names.title.0, names.title.1);
        let title = match names.section {
            StatusSection::Staged => status_section_title(v.theme, label),
            StatusSection::Untracked => {
                self.change_tracking_header_title(v, "change_tracking_untracked_header", label, cx)
            }
            StatusSection::CombinedUnstaged | StatusSection::Unstaged => {
                self.change_tracking_header_title(v, "change_tracking_unstaged_header", label, cx)
            }
        };
        let close_button = names
            .is_top_section()
            .then(|| Self::status_close_button(v, cx));
        self.status_section_container(names.section, cx)
            .flex()
            .flex_col()
            .min_h(px(STATUS_SECTION_MIN_HEIGHT_PX))
            .overflow_hidden()
            .child(status_section_header(
                v,
                names.header_id,
                title,
                actions,
                close_button,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(body),
            )
    }

    fn status_close_button(v: &StatusViewInputs, cx: &mut gpui::Context<Self>) -> Stateful<Div> {
        components::Button::new("status_details_close", "")
            .start_slot(svg_icon(
                "icons/generic_close.svg",
                v.theme.colors.foreground.secondary,
                v.ui_scale.px(STATUS_CLOSE_ICON_PX),
            ))
            .style(components::ButtonStyle::Transparent)
            .on_click(v.theme, cx, |this, _event, _window, cx| {
                let _ = this.root_view.update(cx, |root, cx| {
                    root.set_details_collapsed(true, cx);
                });
            })
            .gitcomet_tooltip(
                v.theme,
                text(cx, "Hide details panel", "隱藏右側面板").into(),
            )
            .flex_none()
    }

    /// The "Unstaged" / "Untracked" title chip that opens the change-tracking
    /// settings.
    fn change_tracking_header_title(
        &self,
        v: &StatusViewInputs,
        id: &'static str,
        label: &'static str,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let theme = v.theme;
        let ui_scale = v.ui_scale;
        let change_tracking_invoker: SharedString = id.into();
        let change_tracking_active =
            self.active_context_menu_invoker.as_ref() == Some(&change_tracking_invoker);
        let change_tracking_invoker = change_tracking_invoker.clone();
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .h(ui_scale.row_height(
                CHANGE_TRACKING_HEADER_CHIP_HEIGHT_PX,
                CHANGE_TRACKING_HEADER_CHIP_COMFORTABLE_HEIGHT_PX,
            ))
            .rounded(px(theme.radii.row))
            .tab_index(0)
            .control_interaction(
                InteractionStyle::header(theme),
                InteractionState::default().open(change_tracking_active),
            )
            .child(
                div()
                    .text_size(theme.ui_text(14.0))
                    .font_weight(FontWeight::BOLD)
                    .line_clamp(1)
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                svg_icon("icons/chevron_down.svg", v.icon_muted, ui_scale.px(12.0))
                    .debug_selector(move || format!("{id}_chevron")),
            )
            .on_activate(
                false,
                controls::ControlActivation::Action,
                cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.open_popover_at(
                        PopoverKind::ChangeTrackingSettings
                            .invoked_by(change_tracking_invoker.clone()),
                        e.position(),
                        window,
                        cx,
                    );
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    // Status section actions.

    fn stage_all_button(v: &StatusViewInputs, cx: &mut gpui::Context<Self>) -> Stateful<Div> {
        let theme = v.theme;
        components::Button::new(
            "stage_all",
            status_action_all_label(
                v.unstaged.labels,
                text(cx, "Stage all changes", "全部暫存"),
                text(cx, "All", "全部"),
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight)
        .on_click(theme, cx, |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            // Empty paths: this button stages every change there is.
            this.stage_all_with_conflict_confirmation(repo_id, Vec::new(), _w, cx);
        })
        .debug_selector(|| "stage_all_button".to_string())
        .gitcomet_tooltip(theme, text(cx, "Stage all changes", "暫存所有變更").into())
    }

    /// Stages the section's selection; shared by the three unstaged sections.
    fn stage_selected_button(
        v: &StatusViewInputs,
        id: &'static str,
        debug_selector: Option<&'static str>,
        section: StatusSection,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        let state = v.state(section);
        let selected = state.selected;
        let button = components::Button::new(
            id,
            status_action_count_label(state.labels, text(cx, "Stage", "暫存"), selected),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight)
        .on_click(theme, cx, move |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            // Read without consuming: the confirmation below can still be
            // cancelled, and that must leave the selection as the user built it.
            let selection = this.status_section_action_selection(repo_id, section);
            let paths = selection.paths;
            if paths.is_empty() {
                return;
            }
            if let Some(confirm) = crate::view::conflict_markers::stage_confirm_popover(
                &this.state,
                repo_id,
                &paths,
                selection.from_explicit_selection,
            ) {
                let anchor = crate::view::conflict_markers::centered_dialog_anchor(_w);
                this.open_popover_at(confirm, anchor, _w, cx);
                cx.notify();
                return;
            }
            if selection.from_explicit_selection {
                this.clear_status_multi_selection(repo_id);
            }
            crate::view::status_actions::stage_or_unstage_paths(
                &this.store,
                repo_id,
                DiffArea::Unstaged,
                paths,
            );
            cx.notify();
        });
        let button = match debug_selector {
            Some(selector) => button.debug_selector(move || selector.to_string()),
            None => button,
        };
        button.gitcomet_tooltip(
            theme,
            match Language::current(cx) {
                Language::English => format!(
                    "Stage {selected} selected {}",
                    status_action_file_count(selected)
                ),
                Language::TraditionalChinese => format!("暫存選取的 {selected} 個檔案"),
            }
            .into(),
        )
    }

    /// Asks to discard the section's selection; shared by the three unstaged
    /// sections.
    fn discard_selected_button(
        v: &StatusViewInputs,
        id: &'static str,
        section: StatusSection,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        let state = v.state(section);
        let selected = state.selected;
        components::Button::new(
            id,
            status_action_count_label(state.labels, text(cx, "Discard", "捨棄"), selected),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight)
        .on_click(theme, cx, move |this, e, window, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            let selection = this.status_section_action_selection(repo_id, section);
            if selection.paths.is_empty() {
                return;
            }
            this.open_popover_at(
                PopoverKind::DiscardChangesConfirm {
                    repo_id,
                    area: DiffArea::Unstaged,
                    path: selection.popover_path(),
                },
                e.position(),
                window,
                cx,
            );
            cx.notify();
        })
        .gitcomet_tooltip(
            theme,
            match Language::current(cx) {
                Language::English => format!(
                    "Discard changes in {selected} selected {}",
                    status_action_file_count(selected)
                ),
                Language::TraditionalChinese => format!("捨棄選取的 {selected} 個檔案中的變更"),
            }
            .into(),
        )
    }

    fn stage_all_untracked_button(
        v: &StatusViewInputs,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        components::Button::new(
            "stage_all_untracked",
            status_action_all_label(
                v.untracked.labels,
                text(cx, "Stage all", "全部暫存"),
                text(cx, "All", "全部"),
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight || v.untracked.count == 0)
        .on_click(theme, cx, move |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            // Collected on click: copying the section's paths on every render
            // cost one allocation per file.
            let paths = this.status_section_paths(StatusSection::Untracked);
            if paths.is_empty() {
                return;
            }
            this.status_multi_selection.remove(&repo_id);
            crate::view::status_actions::stage_or_unstage_paths(
                &this.store,
                repo_id,
                DiffArea::Unstaged,
                gitcomet_state::msg::RepoPathList::from(paths),
            );
            cx.notify();
        })
        .debug_selector(|| "stage_all_untracked_button".to_string())
        .gitcomet_tooltip(
            theme,
            text(cx, "Stage all untracked files", "暫存所有未追蹤的檔案").into(),
        )
    }

    fn stage_all_split_unstaged_button(
        v: &StatusViewInputs,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        components::Button::new(
            "stage_all_split_unstaged",
            status_action_all_label(
                v.split_unstaged.labels,
                text(cx, "Stage all", "全部暫存"),
                text(cx, "All", "全部"),
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight || v.split_unstaged.count == 0)
        .on_click(theme, cx, move |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            let split_unstaged_paths_for_stage_all =
                this.status_section_paths(StatusSection::Unstaged);
            if split_unstaged_paths_for_stage_all.is_empty() {
                return;
            }
            // Named paths: this button stages the tracked-changes section only —
            // conflicted files among them, so it needs the same confirmation the
            // combined view's button gets.
            this.stage_all_with_conflict_confirmation(
                repo_id,
                split_unstaged_paths_for_stage_all,
                _w,
                cx,
            );
        })
        .debug_selector(|| "stage_all_split_unstaged_button".to_string())
        .gitcomet_tooltip(
            theme,
            text(cx, "Stage all unstaged changes", "暫存所有未暫存的變更").into(),
        )
    }

    fn unstage_all_button(v: &StatusViewInputs, cx: &mut gpui::Context<Self>) -> Stateful<Div> {
        let theme = v.theme;
        components::Button::new(
            "unstage_all",
            status_action_all_label(
                v.staged.labels,
                text(cx, "Unstage all changes", "全部取消暫存"),
                text(cx, "All", "全部"),
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight)
        .on_click(theme, cx, |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            this.status_multi_selection.remove(&repo_id);
            crate::view::status_actions::stage_or_unstage_paths(
                &this.store,
                repo_id,
                DiffArea::Staged,
                gitcomet_state::msg::RepoPathList::default(),
            );
            cx.notify();
        })
        .debug_selector(|| "unstage_all_button".to_string())
        .gitcomet_tooltip(
            theme,
            text(cx, "Unstage all changes", "取消暫存所有變更").into(),
        )
    }

    fn unstage_selected_button(
        v: &StatusViewInputs,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        let selected_staged = v.staged.selected;
        components::Button::new(
            "unstage_selected",
            status_action_count_label(
                v.staged.labels,
                text(cx, "Unstage", "取消暫存"),
                selected_staged,
            ),
        )
        .style(components::ButtonStyle::Subtle)
        .disabled(v.local_actions_in_flight)
        .on_click(theme, cx, |this, _e, _w, cx| {
            let Some(repo_id) = this.active_repo_id() else {
                return;
            };
            let paths = this
                .take_status_section_action_selection(repo_id, StatusSection::Staged)
                .paths;
            if paths.is_empty() {
                return;
            }
            crate::view::status_actions::stage_or_unstage_paths(
                &this.store,
                repo_id,
                DiffArea::Staged,
                paths,
            );
            cx.notify();
        })
        .debug_selector(|| "unstage_selected_button".to_string())
        .gitcomet_tooltip(
            theme,
            match Language::current(cx) {
                Language::English => format!(
                    "Unstage {selected_staged} selected {}",
                    status_action_file_count(selected_staged)
                ),
                Language::TraditionalChinese => format!("取消暫存選取的 {selected_staged} 個檔案"),
            }
            .into(),
        )
    }

    // Layout: split heights, resize handles, and the sections column.

    /// The (change tracking, staged) and (untracked, split unstaged) splits,
    /// from last frame's measurements.
    fn status_section_split_heights(
        &self,
        split_change_tracking: bool,
    ) -> (SplitHeights, SplitHeights) {
        let section_min_h = px(STATUS_SECTION_MIN_HEIGHT_PX);
        let resize_handle_h = px(PANE_RESIZE_HANDLE_PX);
        let change_tracking_total_height =
            self.measured_status_sections_total_height(resize_handle_h);
        let change_tracking_heights = change_tracking_total_height.map(|total_height| {
            let top_height = resolved_vertical_split_height(
                self.change_tracking_height,
                total_height,
                min_change_tracking_stack_height(split_change_tracking, resize_handle_h),
                section_min_h,
            );
            (top_height, (total_height - top_height).max(section_min_h))
        });

        let untracked_total_height =
            self.resolved_measured_change_tracking_stack_total_height(resize_handle_h);
        let untracked_heights = untracked_total_height.map(|total_height| {
            let top_height = resolved_vertical_split_height(
                self.untracked_height,
                total_height,
                section_min_h,
                section_min_h,
            );
            (top_height, (total_height - top_height).max(section_min_h))
        });
        (change_tracking_heights, untracked_heights)
    }

    fn status_resize_handle(
        &self,
        v: &StatusViewInputs,
        id: &'static str,
        handle: StatusSectionResizeHandle,
        cx: &gpui::Context<Self>,
    ) -> Stateful<Div> {
        let theme = v.theme;
        let dragging = self
            .status_section_resize
            .is_some_and(|state| state.handle == handle);
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .group(id)
            .w_full()
            .h(px(PANE_RESIZE_HANDLE_PX))
            .flex_none()
            .cursor(CursorStyle::ResizeUpDown)
            .child(components::resize_grip(
                theme,
                v.ui_scale,
                id,
                components::ResizeGripAxis::Horizontal,
                dragging,
                Some(theme.colors.stroke.subtle),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    crate::press_gesture::claim_press(cx);
                    crate::text_selection_owner::preserve(cx);
                    this.start_status_section_resize(handle, e.position.y, cx);
                    window.refresh();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _e, window, cx| {
                    if this
                        .status_section_resize
                        .is_some_and(|state| state.handle == handle)
                    {
                        this.finish_status_section_resize(cx);
                        window.refresh();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _e, window, cx| {
                    if this
                        .status_section_resize
                        .is_some_and(|state| state.handle == handle)
                    {
                        this.finish_status_section_resize(cx);
                        window.refresh();
                    }
                }),
            )
    }

    /// The split view's change-tracking stack: untracked over tracked, with
    /// its own resize handle and bounds probe.
    fn split_change_tracking_stack(
        &self,
        v: &StatusViewInputs,
        untracked_section: Div,
        split_unstaged_section: Div,
        untracked_heights: SplitHeights,
        cx: &gpui::Context<Self>,
    ) -> Div {
        let section_min_h = px(STATUS_SECTION_MIN_HEIGHT_PX);
        let resize_handle_h = px(PANE_RESIZE_HANDLE_PX);
        let change_tracking_stack_bounds_for_prepaint =
            std::rc::Rc::clone(&self.change_tracking_stack_bounds_ref);
        let stack_container = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .min_w_full()
            .max_w_full()
            .h_full()
            .min_h(min_change_tracking_stack_height(
                v.split_change_tracking,
                resize_handle_h,
            ))
            .overflow_hidden()
            .on_children_prepainted(move |children_bounds, window, _app| {
                let next_bounds = children_bounds.first().copied();
                let mut measured = change_tracking_stack_bounds_for_prepaint.borrow_mut();
                if *measured != next_bounds {
                    *measured = next_bounds;
                    window.refresh();
                }
            });
        let untracked_top_height = untracked_heights.map(|(top_height, _)| top_height);
        let split_unstaged_height = untracked_heights.map(|(_, bottom_height)| bottom_height);
        let (untracked_grow, split_unstaged_grow) = untracked_heights
            .map(|(top_height, bottom_height)| (px_to_grow(top_height), px_to_grow(bottom_height)))
            .unwrap_or((1.0, 1.0));
        stack_container
            .child(visible_bounds_probe())
            .child(
                with_split_sizing(
                    untracked_section,
                    untracked_top_height,
                    untracked_grow,
                    section_min_h,
                )
                .debug_selector(|| "status_untracked_wrapper".to_string()),
            )
            .child(self.status_resize_handle(
                v,
                "status_resize_untracked_unstaged",
                StatusSectionResizeHandle::UntrackedAndUnstaged,
                cx,
            ))
            .child(
                with_split_sizing(
                    split_unstaged_section,
                    split_unstaged_height,
                    split_unstaged_grow,
                    section_min_h,
                )
                .debug_selector(|| "status_split_unstaged_wrapper".to_string()),
            )
    }

    /// Change tracking over staged, split by a resize handle. The container's
    /// probe measures it for next frame's split heights and header wording.
    fn status_sections_column(
        &mut self,
        v: &StatusViewInputs,
        cx: &mut gpui::Context<Self>,
    ) -> Div {
        let staged_section = self.status_section_frame(v, STAGED_NAMES, cx);
        let section_min_h = px(STATUS_SECTION_MIN_HEIGHT_PX);
        let resize_handle_h = px(PANE_RESIZE_HANDLE_PX);
        let (change_tracking_heights, untracked_heights) =
            self.status_section_split_heights(v.split_change_tracking);
        let change_tracking_section = if v.split_change_tracking {
            let untracked_section = self.status_section_frame(v, UNTRACKED_NAMES, cx);
            let split_unstaged_section = self.status_section_frame(v, SPLIT_UNSTAGED_NAMES, cx);
            self.split_change_tracking_stack(
                v,
                untracked_section,
                split_unstaged_section,
                untracked_heights,
                cx,
            )
        } else {
            self.status_section_frame(v, COMBINED_UNSTAGED_NAMES, cx)
        };
        let (change_tracking_grow, staged_grow) = change_tracking_heights
            .map(|(top_height, bottom_height)| (px_to_grow(top_height), px_to_grow(bottom_height)))
            .unwrap_or((1.0, 1.0));
        let change_tracking_section = with_split_sizing(
            change_tracking_section,
            change_tracking_heights.map(|(top_height, _)| top_height),
            change_tracking_grow,
            min_change_tracking_stack_height(v.split_change_tracking, resize_handle_h),
        );
        let staged_section = with_split_sizing(
            staged_section,
            change_tracking_heights.map(|(_, bottom_height)| bottom_height),
            staged_grow,
            section_min_h,
        );
        let change_tracking_section =
            change_tracking_section.debug_selector(|| "status_change_tracking_wrapper".to_string());
        let staged_section = staged_section.debug_selector(|| "status_staged_wrapper".to_string());
        let status_sections_bounds_for_prepaint =
            std::rc::Rc::clone(&self.status_sections_bounds_ref);
        let status_sections_container = div()
            .relative()
            .w_full()
            .min_w_full()
            .max_w_full()
            .flex_1()
            .h_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .on_children_prepainted(move |children_bounds, window, _app| {
                let next_bounds = children_bounds.first().copied();
                let mut measured = status_sections_bounds_for_prepaint.borrow_mut();
                if *measured != next_bounds {
                    *measured = next_bounds;
                    window.refresh();
                }
            });
        status_sections_container
            .child(visible_bounds_probe())
            .flex()
            .flex_col()
            .child(change_tracking_section)
            .child(self.status_resize_handle(
                v,
                "status_resize_change_tracking_staged",
                StatusSectionResizeHandle::ChangeTrackingAndStaged,
                cx,
            ))
            .child(staged_section)
    }
}

/// A section header: the title takes the slack, and the close button keeps its width.
fn status_section_header(
    v: &StatusViewInputs,
    id: &'static str,
    title: AnyElement,
    actions: Option<AnyElement>,
    close_button: Option<Stateful<Div>>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .min_h(components::content_header_height(
            ui_scale::UiScale::from_percent(v.ui_scale_percent).with_appearance(v.theme.metrics),
        ))
        .px_2()
        .overflow_hidden()
        // Move the actions below the title when even compact labels do not fit.
        // Keep the close button outside that flow so it stays reachable.
        .child(
            div()
                .flex()
                .flex_1()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1()
                .min_w_0()
                .overflow_hidden()
                .child(div().flex_none().child(title))
                .children(actions.map(|actions| div().flex_none().max_w_full().child(actions))),
        )
        .children(close_button)
        .into_any_element()
}

/// A plain bold section title (the staged section's).
fn status_section_title(theme: AppTheme, label: &'static str) -> AnyElement {
    div()
        .text_size(theme.ui_text(14.0))
        .font_weight(FontWeight::BOLD)
        .line_clamp(1)
        .whitespace_nowrap()
        .child(label)
        .into_any_element()
}

/// Pins a section to `exact_height` once measured; until then it grows by
/// `fallback_grow` against its sibling.
fn with_split_sizing(
    mut section: Div,
    exact_height: Option<Pixels>,
    fallback_grow: f32,
    min_h: Pixels,
) -> Div {
    section = section.min_h(min_h);
    if let Some(exact_height) = exact_height {
        let exact_height = exact_height.max(min_h);
        section = section.h(exact_height).max_h(exact_height);
        section.style().flex_grow = Some(0.0);
        section.style().flex_shrink = Some(0.0);
        section.style().flex_basis = Some(exact_height.into());
    } else {
        section.style().flex_grow = Some(fallback_grow.max(1.0));
        section.style().flex_shrink = Some(1.0);
        section.style().flex_basis = Some(relative(0.0).into());
    }
    section
}

fn px_to_grow(value: Pixels) -> f32 {
    let px_value: f32 = value.into();
    px_value.max(1.0)
}
