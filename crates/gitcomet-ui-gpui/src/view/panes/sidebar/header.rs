use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarTabTarget {
    Host(SidebarMode),
    History,
    Extension(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SidebarTool {
    ExplorerSettings,
    LocateBranch,
    LocateFile,
}

impl SidebarTabTarget {
    /// The tools after the tabs while this tab is selected, in order.
    fn tools(self) -> &'static [SidebarTool] {
        match self {
            Self::Host(SidebarMode::Branches) => &[SidebarTool::LocateBranch],
            Self::Host(SidebarMode::Files) => {
                &[SidebarTool::ExplorerSettings, SidebarTool::LocateFile]
            }
            Self::Host(SidebarMode::Worktrees) | Self::History | Self::Extension(_) => &[],
        }
    }
}

impl SidebarPaneView {
    fn header(
        &self,
        cx: &mut App,
    ) -> (
        components::PanelHeader,
        Vec<SidebarTabTarget>,
        SidebarTabTarget,
    ) {
        let contributed = self
            .extension_tabs
            .as_ref()
            .and_then(SidebarExtensionTabs::showing);
        let active = if self.file_history_shown(cx) {
            SidebarTabTarget::History
        } else if let Some(index) = contributed {
            SidebarTabTarget::Extension(index)
        } else {
            SidebarTabTarget::Host(self.state.sidebar_mode)
        };
        let mut tabs: Vec<(
            SidebarTabTarget,
            SharedString,
            SharedString,
            Option<SharedString>,
            SharedString,
        )> = Vec::new();
        if self
            .extension_tabs
            .as_ref()
            .is_none_or(|tabs| tabs.host_tabs)
        {
            let branches = text(cx, "Branches", "分支");
            let files = text(cx, "Files", "檔案");
            tabs.push((
                SidebarTabTarget::Host(SidebarMode::Branches),
                "sidebar_tab_branches".into(),
                branches.into(),
                Some("icons/git_branch.svg".into()),
                branches.into(),
            ));
            tabs.push((
                SidebarTabTarget::Host(SidebarMode::Files),
                "sidebar_tab_files".into(),
                files.into(),
                Some("icons/folder.svg".into()),
                files.into(),
            ));
            let worktrees = text(cx, "Worktrees", "工作樹");
            tabs.push((
                SidebarTabTarget::Host(SidebarMode::Worktrees),
                "sidebar_tab_worktrees".into(),
                worktrees.into(),
                Some(crate::view::rows::sidebar::WORKTREE_ICON_PATH.into()),
                worktrees.into(),
            ));
        }
        if self.file_history_visible(cx) {
            let title = self
                .file_history_pane
                .read(cx)
                .target
                .as_ref()
                .map(|(_, path)| path.display().to_string())
                .unwrap_or_default();
            tabs.push((
                SidebarTabTarget::History,
                "sidebar_tab_file_history".into(),
                text(cx, "History", "歷史").into(),
                Some("icons/history.svg".into()),
                title.into(),
            ));
        }
        for (index, title, icon) in self.extension_tabs.iter().flat_map(|tabs| &tabs.tabs) {
            tabs.push((
                SidebarTabTarget::Extension(*index),
                format!("sidebar_tab_extension_{index}").into(),
                title.clone(),
                icon.clone(),
                title.clone(),
            ));
        }
        let mut targets = Vec::with_capacity(tabs.len());
        let mut header = components::PanelHeader::new("sidebar_view_toggle", cx);
        for (target, id, title, icon, tooltip) in tabs {
            header = header.tab(id, title, icon, active == target, tooltip);
            targets.push(target);
        }
        (header.tools(active.tools().len()), targets, active)
    }

    pub(in crate::view) fn header_measure(
        &self,
        theme: AppTheme,
        scale: ui_scale::UiScale,
        window: &Window,
        cx: &mut App,
    ) -> components::PanelHeaderMeasure {
        let (header, _, _) = self.header(cx);
        header.measure(theme, scale, window)
    }

    pub(super) fn render_tab_bar(
        &mut self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let ui_scale_percent = ui_scale::current(cx).percent;
        let ui_scale = ui_scale::UiScale::current(cx);
        let scaled_px = ui_scale::scaler(ui_scale_percent);
        let (header, targets, active) = self.header(cx);
        let bg = crate::theme::content_header_bg(theme);
        let bg = if active == SidebarTabTarget::Host(SidebarMode::Files)
            && self
                .active_repo()
                .is_some_and(|repo| repo.browsing_commit().is_some())
        {
            crate::theme::historical_header_bg(theme, bg)
        } else {
            bg
        };
        let active_local_branch_name = self
            .section_locator_target(CollapsedSidebarSection::Local)
            .and_then(|target| match target {
                sticky::NavigationTarget::Branch(BranchMenuTarget::Local { name }) => Some(name),
                _ => None,
            });
        let can_locate_active_branch = active_local_branch_name.is_some();
        let can_locate_open_file = self
            .active_repo()
            .and_then(|repo| repo.open_file_path())
            .is_some();
        let explorer_settings = self
            .active_repo_id()
            .and_then(|repo_id| CollapsedSidebarSection::Files.section_menu(repo_id));
        let explorer_settings_open = explorer_settings
            .as_ref()
            .is_some_and(|(invoker, _)| self.active_context_menu_invoker.as_ref() == Some(invoker));

        let mut tools_row: Vec<AnyElement> = Vec::new();
        for tool in active.tools() {
            tools_row.push(match tool {
                SidebarTool::ExplorerSettings => {
                    let explorer_settings = explorer_settings.clone();
                    components::Button::new("sidebar_explorer_settings", "")
                        .borderless()
                        .style(components::ButtonStyle::Subtle)
                        .open(explorer_settings_open)
                        .disabled(explorer_settings.is_none())
                        .selected_bg(with_alpha(
                            theme.colors.accent.foreground,
                            if theme.is_dark { 0.34 } else { 0.24 },
                        ))
                        .start_slot(crate::view::icons::svg_icon(
                            "icons/cog.svg",
                            if explorer_settings_open {
                                theme.colors.accent.foreground
                            } else if explorer_settings.is_some() {
                                theme.colors.foreground.secondary
                            } else {
                                with_alpha(theme.colors.foreground.secondary, 0.45)
                            },
                            scaled_px(13.0),
                        ))
                        .on_click(theme, cx, move |this, e, window, cx| {
                            if let Some((invoker, kind)) = explorer_settings.clone() {
                                this.open_popover_at(
                                    kind.invoked_by(invoker),
                                    e.position(),
                                    window,
                                    cx,
                                );
                            }
                        })
                        .w(components::control_height(ui_scale))
                        .h(components::control_height(ui_scale))
                        .gitcomet_tooltip(theme, text(cx, "Files settings", "檔案設定").into())
                        .debug_selector(|| "sidebar_explorer_settings".to_string())
                        .into_any_element()
                }
                SidebarTool::LocateBranch => {
                    let tooltip = active_local_branch_name.clone().map_or_else(
                        || {
                            text(
                                cx,
                                "No active local branch to show",
                                "目前沒有可定位的本機分支",
                            )
                            .into()
                        },
                        |name| match Language::current(cx) {
                            Language::English => {
                                format!("Show and select the active local branch: {name}").into()
                            }
                            Language::TraditionalChinese => {
                                format!("顯示並選取目前的本機分支：{name}").into()
                            }
                        },
                    );
                    components::Button::new("sidebar_locate_active_branch", "")
                        .borderless()
                        .style(components::ButtonStyle::Subtle)
                        .disabled(!can_locate_active_branch)
                        .start_slot(crate::view::icons::svg_icon(
                            "icons/locate.svg",
                            if can_locate_active_branch {
                                theme.colors.foreground.secondary
                            } else {
                                with_alpha(theme.colors.foreground.secondary, 0.45)
                            },
                            scaled_px(13.0),
                        ))
                        .on_click(theme, cx, |this, _e, _window, cx| {
                            this.locate_active_local_branch(cx);
                        })
                        .w(components::control_height(ui_scale))
                        .h(components::control_height(ui_scale))
                        .gitcomet_tooltip(theme, tooltip)
                        .debug_selector(|| "sidebar_locate_active_branch".to_string())
                        .into_any_element()
                }
                SidebarTool::LocateFile => components::Button::new("sidebar_locate_open_file", "")
                    .borderless()
                    .style(components::ButtonStyle::Subtle)
                    .disabled(!can_locate_open_file)
                    .start_slot(crate::view::icons::svg_icon(
                        "icons/locate.svg",
                        if can_locate_open_file {
                            theme.colors.foreground.secondary
                        } else {
                            with_alpha(theme.colors.foreground.secondary, 0.45)
                        },
                        scaled_px(13.0),
                    ))
                    .on_click(theme, cx, |this, _e, _window, cx| {
                        this.locate_open_file(cx);
                    })
                    .w(components::control_height(ui_scale))
                    .h(components::control_height(ui_scale))
                    .gitcomet_tooltip(
                        theme,
                        if can_locate_open_file {
                            let shortcut = crate::kit::components::secondary_shortcut("Shift+L");
                            match Language::current(cx) {
                                Language::English => {
                                    format!("Show the open file in the explorer ({shortcut})")
                                }
                                Language::TraditionalChinese => {
                                    format!("在檔案側欄定位已開啟的檔案（{shortcut}）")
                                }
                            }
                            .into()
                        } else {
                            text(cx, "No file is open", "尚未開啟檔案").into()
                        },
                    )
                    .debug_selector(|| "sidebar_locate_open_file".to_string())
                    .into_any_element(),
            });
        }
        header
            .render(
                theme,
                ui_scale,
                bg,
                tools_row,
                cx,
                move |this, index, window, cx| {
                    match targets[index] {
                        SidebarTabTarget::Host(mode) => {
                            this.file_history_selected = false;
                            this.store.dispatch(Msg::SetSidebarMode { mode });
                            this.select_routed_tab(None, window, cx);
                        }
                        SidebarTabTarget::History => this.show_file_history(window, cx),
                        SidebarTabTarget::Extension(index) => {
                            this.file_history_selected = false;
                            this.select_routed_tab(Some(index), window, cx);
                        }
                    }
                    this.sync_worktree_workspace(cx);
                    cx.emit(SidebarHeaderChanged);
                    cx.notify();
                },
            )
            .id("sidebar_header")
            .debug_selector(|| "sidebar_header".to_string())
    }
}
