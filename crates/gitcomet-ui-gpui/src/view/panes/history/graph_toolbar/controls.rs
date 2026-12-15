//! The toolbar adapts to the graph's viewport, independent of resizable columns.
use super::*;
use crate::kit::interaction::{
    ControlActivation, ControlInteractionExt, InteractionState, InteractionStyle,
};
use crate::localization::Language;
use gitcomet_state::model::ComparisonMark;

const TOOLBAR_MIN_WIDTH: f32 = 230.;

struct ToolbarLabels {
    button_padding: Pixels,
    head: Option<&'static str>,
    go_to: Option<&'static str>,
    find: Option<&'static str>,
    follow: Option<&'static str>,
    base: bool,
    pin: Option<&'static str>,
    compare: Option<&'static str>,
    choose: Option<&'static str>,
    details: bool,
}

struct GraphToolbar<'a> {
    view: &'a HistoryView,
    repo: &'a RepoState,
    language: Language,
    labels: ToolbarLabels,
    target: Option<CommitId>,
    steps: HistoryBranchSteps,
}

impl GraphAction {
    fn control(self) -> (&'static str, &'static str) {
        match self {
            Self::Head => ("history_jump_head", "icons/locate.svg"),
            Self::GoTo => ("history_go_to", "icons/arrow_right.svg"),
            Self::Find => ("history_open_find", "icons/zoom.svg"),
            Self::Newer => ("history_branch_newer", "icons/arrow_up.svg"),
            Self::Older => ("history_branch_older", "icons/arrow_down.svg"),
            Self::Mark => ("history_mark_base", "icons/pin.svg"),
            Self::Base => ("history_show_base", "icons/pin.svg"),
            Self::Compare => ("history_compare_base", "icons/git_compare.svg"),
            Self::Clear => ("history_clear_base", "icons/generic_close.svg"),
        }
    }
}

impl HistoryView {
    fn graph_toolbar_stacked(&self) -> bool {
        self.history_content_width < self.ui_scale().px(TOOLBAR_MIN_WIDTH)
    }

    fn graph_toolbar_height(&self) -> Pixels {
        let row = self.ui_scale().row_height(28., 34.);
        if self.graph_toolbar_stacked() {
            row * 2.
        } else {
            row
        }
    }

    /// Reserve every icon in the pinned state first. Revealing a second SHA
    /// must not push either branch arrow sideways underneath the base.
    fn graph_toolbar_labels(&self, window: &mut Window, language: Language) -> ToolbarLabels {
        let scale = self.ui_scale();
        let mut style = window.text_style();
        style.font_weight = FontWeight::SEMIBOLD;
        let measure = |text: &'static str| {
            window
                .text_system()
                .shape_line(text.into(), scale.ui_text(12.), &[style.to_run(text.len())])
                .width
        };
        let gap = scale.px(4.);
        let width = self.history_content_width;
        let stacked = self.graph_toolbar_stacked();
        // Five navigation buttons, a divider, three comparison buttons, the
        // space between groups and their padding. Stacked rows budget separately.
        let mut spare = width - scale.px(if stacked { 151. } else { TOOLBAR_MIN_WIDTH });
        let take = |spare: &mut Pixels, cost: Pixels| {
            if *spare < cost {
                return false;
            }
            *spare -= cost;
            true
        };
        let head = take(&mut spare, gap + measure("HEAD"));
        if stacked {
            spare = width - scale.px(90.);
        }
        let pin = language.text("Set base", "設為比較基準");
        let compare = language.text("Compare", "比較");
        let choose = language.text("Pick target", "選另一筆提交");
        let action = take(
            &mut spare,
            gap + measure(compare)
                .max(measure(choose))
                .max(measure(pin) - scale.px(52.)),
        );
        let sha = measure("88888888").max(measure("aaaaaaaa")) + scale.px(8.);
        let base = take(&mut spare, gap + sha + scale.px(14.));
        let follow = language.text("Follow branch", "沿分支");
        let branch = !stacked && take(&mut spare, measure(follow) + scale.px(8.));
        let go_to = language.text("Go to…", "前往…");
        let find = language.text("Find", "搜尋");
        let navigation = !stacked && take(&mut spare, gap * 2. + measure(go_to) + measure(find));
        let details = action && base && take(&mut spare, sha + gap);
        // At high zoom the five icons alone can occupy most of the top row.
        // Keep the icons at their requested scale and share the space left
        // after the outer margins, gaps and separator across ten button edges.
        let button_padding = ((width - scale.px(100.)) / 10.).clamp(px(0.), scale.px(5.));
        ToolbarLabels {
            button_padding,
            head: head.then_some("HEAD"),
            go_to: navigation.then_some(go_to),
            find: navigation.then_some(find),
            follow: branch.then_some(follow),
            base,
            pin: action.then_some(pin),
            compare: action.then_some(compare),
            choose: action.then_some(choose),
            details,
        }
    }

    pub(in super::super) fn graph_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<gpui::Div> {
        let (target, steps) = self.graph_selection().unzip();
        let language = Language::current(cx);
        let toolbar = GraphToolbar {
            repo: self.active_repo()?,
            view: self,
            language,
            labels: self.graph_toolbar_labels(window, language),
            target,
            steps: steps.unwrap_or_default(),
        };
        Some(toolbar.render(cx))
    }
}

impl GraphToolbar<'_> {
    fn render(&self, cx: &mut gpui::Context<HistoryView>) -> gpui::Div {
        let theme = self.view.theme;
        let scale = self.view.ui_scale();
        let stacked = self.view.graph_toolbar_stacked();
        let comparison = match &self.repo.navigation.comparison_mark {
            Some(mark) => self.comparison(mark, cx),
            None => self.pin(cx),
        };
        div()
            .debug_selector(|| "history_graph_toolbar".to_string())
            .flex()
            .flex_none()
            .w_full()
            .min_w(px(0.))
            .h(self.view.graph_toolbar_height())
            .px(scale.px(5.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(theme.ui_text(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(theme.colors.surface.canvas)
            .border_b_1()
            .border_color(theme.colors.stroke.subtle)
            .when(stacked, |bar| bar.flex_col().justify_around().items_start())
            .when(!stacked, |bar| bar.items_center().justify_between())
            .child(self.navigation(cx))
            .child(comparison)
    }

    fn group(&self) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(self.view.ui_scale().px(2.))
            .min_w(px(0.))
    }

    fn single_commit_hint(&self) -> &'static str {
        self.language.text(
            "Select a single commit in the graph",
            "請在圖譜選取一筆提交",
        )
    }

    fn button(
        &self,
        action: GraphAction,
        label: Option<SharedString>,
        tip: SharedString,
        enabled: bool,
        cx: &mut gpui::Context<HistoryView>,
    ) -> gpui::Stateful<gpui::Div> {
        let scope = (self.repo.id, self.repo.lifetime());
        let active = match action {
            GraphAction::Base => true,
            GraphAction::Find => self.view.history_find_is_open(),
            GraphAction::Compare => enabled,
            _ => false,
        };
        self.button_body(action, label, enabled, active)
            .on_activate(
                !enabled,
                ControlActivation::Action,
                cx.listener(move |this, _, window, cx| {
                    if this
                        .active_repo()
                        .is_some_and(|repo| (repo.id, repo.lifetime()) == scope)
                    {
                        this.activate_graph_action(action, window, cx);
                    }
                }),
            )
            .gitcomet_tooltip(self.view.theme, tip)
    }

    fn button_body(
        &self,
        action: GraphAction,
        label: Option<SharedString>,
        enabled: bool,
        active: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let (id, icon) = action.control();
        let theme = self.view.theme;
        let scale = self.view.ui_scale();
        let style = InteractionStyle::header(theme).dim_when_disabled(true);
        let state = InteractionState::default()
            .selected(active, theme.colors.accent.subtle_background)
            .disabled(!enabled);
        let base = if active || action == GraphAction::Head {
            theme.colors.accent.foreground
        } else {
            theme.colors.foreground.secondary
        };
        let ink = style.color(base, state);
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(scale.px(4.))
            .h(scale.row_height(22., 28.))
            .min_w(scale.px(14.) + self.labels.button_padding * 2.)
            .px(self.labels.button_padding)
            .rounded(px(theme.radii.row))
            .text_color(ink)
            .control_interaction(style, state)
            .child(svg_icon(icon, ink, scale.px(14.)))
            .children(label)
    }

    fn step(&self, newer: bool, cx: &mut gpui::Context<HistoryView>) -> gpui::Stateful<gpui::Div> {
        let (action, enabled, hint, boundary) = if newer {
            (
                GraphAction::Newer,
                self.steps.newer,
                self.language.text(
                    "Newer on this branch (Shift+K / Shift+↑)",
                    "沿分支前往較新提交（Shift+K／Shift+↑）",
                ),
                self.language
                    .text("No newer commit on this path", "這條路徑上沒有更新的提交"),
            )
        } else {
            (
                GraphAction::Older,
                self.steps.older,
                self.language.text(
                    "Follow the first parent (Shift+J / Shift+↓)",
                    "沿第一個父提交回溯（Shift+J／Shift+↓）",
                ),
                self.language
                    .text("No older commit on this path", "這條路徑上沒有更早的提交"),
            )
        };
        let tip = if self.target.is_none() {
            self.single_commit_hint()
        } else if enabled {
            hint
        } else {
            boundary
        };
        self.button(action, None, tip.into(), enabled, cx)
    }

    fn head(&self, cx: &mut gpui::Context<HistoryView>) -> gpui::Stateful<gpui::Div> {
        let head = self.repo.head_commit_id();
        let hint = self.language.text(
            "Jump to the checked-out commit (.)",
            "回到目前工作樹的提交（.）",
        );
        let tip = match &head {
            Some(id) => format!("{hint}\n{}", id.as_ref()).into(),
            None => self
                .language
                .text("No HEAD commit available", "目前沒有可前往的 HEAD 提交")
                .into(),
        };
        self.button(
            GraphAction::Head,
            self.labels.head.map(Into::into),
            tip,
            head.is_some(),
            cx,
        )
    }

    fn navigation(&self, cx: &mut gpui::Context<HistoryView>) -> gpui::Div {
        let go_to = self
            .language
            .text("Go to a branch, tag or commit", "前往分支、標籤或提交");
        let find = self.language.text(
            "Find commits by message, author or SHA",
            "依訊息、作者或 SHA 搜尋提交",
        );
        // Words, not ⌘: the UI font has no glyph for it.
        let shortcut = crate::kit::components::secondary_shortcut;
        let scale = self.view.ui_scale();
        let colors = self.view.theme.colors;
        self.group()
            .child(self.head(cx))
            .child(self.button(
                GraphAction::GoTo,
                self.labels.go_to.map(Into::into),
                format!("{go_to} ({})", shortcut("G")).into(),
                true,
                cx,
            ))
            .child(self.button(
                GraphAction::Find,
                self.labels.find.map(Into::into),
                format!("{find} ({})", shortcut("F")).into(),
                true,
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .mx(scale.px(4.))
                    .w(px(1.))
                    .h(scale.px(14.))
                    .bg(colors.stroke.subtle),
            )
            .when_some(self.labels.follow, |bar, label| {
                bar.child(
                    div()
                        .flex_none()
                        .mx(scale.px(3.))
                        .text_color(colors.foreground.secondary)
                        .child(label),
                )
            })
            .child(self.step(true, cx))
            .child(self.step(false, cx))
    }

    fn pin(&self, cx: &mut gpui::Context<HistoryView>) -> gpui::Div {
        let hint = self.language.text(
            "Set the selected commit as comparison base (M)",
            "將所選提交設為比較基準（M）",
        );
        let label = self
            .labels
            .pin
            .map(|text| self.action_label(text, self.target.as_ref()));
        let tip = match &self.target {
            Some(id) => format!("{hint}\n{}", id.as_ref()).into(),
            None => self.single_commit_hint().into(),
        };
        self.group()
            .child(self.button(GraphAction::Mark, label, tip, self.target.is_some(), cx))
    }

    fn action_label(&self, text: &'static str, commit: Option<&CommitId>) -> SharedString {
        if self.labels.details
            && let Some(id) = commit
        {
            format!("{text} {}", short_commit_sha(id.as_ref())).into()
        } else {
            text.into()
        }
    }

    fn comparison(&self, mark: &ComparisonMark, cx: &mut gpui::Context<HistoryView>) -> gpui::Div {
        let base = short_commit_sha(mark.commit_id.as_ref());
        let jump = self.language.text("Show comparison base", "前往比較基準");
        let tip = format!("{jump} · {}\n{}", mark.label, mark.commit_id.as_ref());
        let label = self.labels.base.then(|| base.to_owned().into());
        let clear = self
            .language
            .text("Clear comparison base (M)", "清除比較基準（M）");
        self.group()
            .child(self.button(GraphAction::Base, label, tip.into(), true, cx))
            .when(self.labels.base, |bar| {
                bar.child(svg_icon(
                    "icons/arrow_right.svg",
                    self.view.theme.colors.foreground.secondary,
                    self.view.ui_scale().px(12.),
                ))
            })
            .child(self.compare_button(mark, cx))
            .child(self.button(GraphAction::Clear, None, clear.into(), true, cx))
    }

    fn compare_button(
        &self,
        mark: &ComparisonMark,
        cx: &mut gpui::Context<HistoryView>,
    ) -> gpui::Stateful<gpui::Div> {
        let destination = self.target.as_ref().filter(|id| **id != mark.commit_id);
        let label = match destination {
            Some(id) => self.labels.compare.map(|text| {
                if self.labels.details
                    && short_commit_sha(id.as_ref()) == short_commit_sha(mark.commit_id.as_ref())
                {
                    self.language
                        .text("Compare selected", "比較所選提交")
                        .into()
                } else {
                    self.action_label(text, Some(id))
                }
            }),
            None => self.labels.choose.map(Into::into),
        };
        let tip = match destination {
            Some(id) => {
                let compare = self
                    .language
                    .text("Compare base → selection", "比較基準 → 所選提交");
                format!(
                    "{compare} (Shift+M)\n{}\n→ {}",
                    mark.commit_id.as_ref(),
                    id.as_ref()
                )
                .into()
            }
            None if self.target.is_some() => self
                .language
                .text("Select another commit", "請選取另一筆提交")
                .into(),
            None => self.single_commit_hint().into(),
        };
        self.button(GraphAction::Compare, label, tip, destination.is_some(), cx)
    }
}
