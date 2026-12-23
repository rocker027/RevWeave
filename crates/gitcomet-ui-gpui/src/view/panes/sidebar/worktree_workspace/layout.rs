//! Keep list controls with the results and sync with its target checkout.
use super::*;

pub(super) fn fits_columns(width: Pixels, scale: ui_scale::UiScale) -> bool {
    // Leave room for both the row actions and a meaningful branch label
    // next to the current-checkout marker, including at larger text sizes.
    let min_column = scale.px(420.0).max(scale.ui_text(14.0) * 30.0);
    width >= min_column * 2.0
}

/// Reserve the same two text lines for a checkout before and after the scan.
/// The narrow sidebar keeps its status below the path.
pub(super) fn path_and_status(
    path: SharedString,
    status_text: Option<gpui::Div>,
    main_page: bool,
    theme: AppTheme,
    cx: &gpui::Context<SidebarPaneView>,
) -> gpui::Div {
    if main_page {
        div()
            .min_w_0()
            .min_h(theme.ui_text(20.0))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().min_w_0().flex_1().child(
                    components::TruncatedText::path(path, theme.ui_text(12.0))
                        .text_color(theme.colors.foreground.secondary)
                        .render(cx),
                ),
            )
            .children(status_text.map(|text| text.max_w(relative(0.55))))
    } else {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme.ui_text(12.0))
                    .text_color(theme.colors.foreground.secondary)
                    .child(path),
            )
            .children(status_text)
    }
}

fn column() -> gpui::Div {
    div().flex().flex_col().min_w_0().min_h_0()
}

pub(super) struct WorkspaceBody {
    pub controls: gpui::Div,
    pub list: AnyElement,
    pub finish: gpui::Div,
    pub sync: Option<AnyElement>,
}

impl WorkspaceBody {
    pub(super) fn render(
        self,
        detail: Option<AnyElement>,
        split: bool,
        theme: AppTheme,
    ) -> gpui::Div {
        let content = match detail {
            Some(detail) if split => {
                return div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(
                        column()
                            .flex_none()
                            .w(relative(0.5))
                            .child(self.controls)
                            .child(self.finish)
                            .child(self.list),
                    )
                    .child(
                        column()
                            .flex_1()
                            .border_l_1()
                            .border_color(theme.colors.stroke.default)
                            .child(detail)
                            .children(self.sync),
                    );
            }
            Some(detail) => column()
                .flex_1()
                .child(column().h(relative(0.56)).w_full().child(self.list))
                .child(
                    column()
                        .flex_1()
                        .border_t_1()
                        .border_color(theme.colors.stroke.default)
                        .child(detail),
                )
                .into_any_element(),
            None => self.list,
        };
        column()
            .flex_1()
            .child(self.controls)
            .child(self.finish)
            .child(content)
            .children(self.sync)
    }
}

impl SidebarPaneView {
    pub(super) fn workspace_controls(
        &self,
        main_page: bool,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let controls = column().flex_none().child(self.workspace_search_field(cx));
        if !main_page {
            return controls;
        }
        let language = Language::current(cx);
        let mut filters = div().flex().flex_wrap().gap_1().p_2();
        for (filter, suffix, en, zh) in [
            (0, "all", "All", "全部"),
            (1, "changes", "Changes", "有改動"),
            (2, "sync", "Behind", "待同步"),
            (3, "conflicts", "Conflicts", "有衝突"),
        ] {
            let id = format!("worktree_workspace_filter_{suffix}");
            let selector = id.clone();
            filters = filters.child(
                components::Button::new(id, language.text(en, zh))
                    .style(components::ButtonStyle::Subtle)
                    .selected(self.workspace_filter == filter)
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if this.workspace_filter != filter {
                            this.workspace_scroll.set_offset(gpui::Point::default());
                            this.workspace_filter = filter;
                        }
                        cx.notify();
                    })
                    .debug_selector(move || selector.clone()),
            );
        }

        controls.child(filters)
    }
}
