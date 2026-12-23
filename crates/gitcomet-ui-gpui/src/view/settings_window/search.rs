use super::*;
use crate::kit::search_keys::SearchKey;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Builtin(SettingsCategory),
    Extension(usize),
}

/// Keep the same ordered set for the sidebar, keyboard, and content pane.
/// The window owns an immutable list of page descriptors. Matching a
/// descriptor must never run an extension's page builder.
pub(super) fn results(query: &str, pages: &extension_pages::ExtensionPages) -> Vec<SettingsPage> {
    let cli = gitcomet_core::identity::current()
        .executable_name()
        .to_lowercase();
    SettingsCategory::ALL
        .iter()
        .copied()
        .filter(|category| category.matches_normalized(query, &cli))
        .map(SettingsPage::Builtin)
        .chain(
            pages
                .iter()
                .enumerate()
                .filter(|(_, (_, page))| extension_pages::page_matches_query(page, query))
                .map(|(index, _)| SettingsPage::Extension(index)),
        )
        .collect()
}

impl SettingsWindowView {
    pub(super) fn selected_search_index(&self) -> Option<usize> {
        let selected = match &self.extension_page {
            Some((index, _)) => SettingsPage::Extension(*index),
            None => SettingsPage::Builtin(self.selected_category),
        };
        self.search_results
            .iter()
            .position(|page| *page == selected)
    }

    pub(super) fn update_search(&mut self, query: &str, cx: &mut gpui::Context<Self>) {
        self.search_results = results(query, &self.extension_pages);
        if self.selected_search_index().is_none() {
            self.extension_page = None;
            self.set_expanded_section(None, cx);
            self.settings_window_scroll
                .set_offset(gpui::Point::default());
            // A search preview doesn't trigger a Git executable probe.
            if let Some(SettingsPage::Builtin(first)) = self.search_results.first().copied() {
                self.selected_category = first;
                if first == SettingsCategory::Environment {
                    crate::environment::request_refresh(cx);
                }
            }
        }
        self.nav_scroll.set_offset(gpui::Point::default());
        if let Some(index) = self.selected_search_index() {
            self.nav_scroll.scroll_to_item(index);
        }
        cx.notify();
    }

    pub(super) fn clear_search(&mut self, cx: &mut gpui::Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.set_text("", cx));
    }

    pub(super) fn search_key(
        &mut self,
        key: SearchKey,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if self.extension_dialog.is_some() {
            return false;
        }
        match key {
            SearchKey::Open => {
                window.focus(&self.search_input.read(cx).focus_handle(), cx);
                self.search_input
                    .update(cx, |input, cx| input.select_all_text(window, cx));
                true
            }
            SearchKey::Step { forward }
                if self.search_input.read(cx).focus_handle().is_focused(window) =>
            {
                self.step_search(forward, window, cx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn step_search(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.search_results.is_empty() || self.extension_dialog.is_some() {
            return;
        }
        let last = self.search_results.len() - 1;
        let index = match (self.selected_search_index(), forward) {
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        match self.search_results[index] {
            SettingsPage::Builtin(category) => self.select_category(category, cx),
            SettingsPage::Extension(index) => self.select_extension_page(index, window, cx),
        }
        self.nav_scroll.scroll_to_item(index);
        cx.stop_propagation();
    }

    pub(super) fn search_empty_state(
        &self,
        theme: AppTheme,
        cx: &mut gpui::Context<Self>,
    ) -> Stateful<gpui::Div> {
        let (title, detail) = if self.search_results.is_empty() {
            (
                text(cx, "No matching settings", "找不到符合的設定"),
                text(
                    cx,
                    "Try a different keyword or clear your search.",
                    "請換個關鍵字，或清除搜尋。",
                ),
            )
        } else {
            (
                text(cx, "Extension settings", "擴充套件設定"),
                text(
                    cx,
                    "Select a result or press Enter to open it.",
                    "請選取搜尋結果，或按 Enter 開啟。",
                ),
            )
        };
        components::empty_state(theme, title, detail)
            .id("settings_search_empty")
            .w_full()
            .flex_1()
            .child(
                components::Button::new(
                    "settings_clear_search",
                    text(cx, "Clear search", "清除搜尋"),
                )
                .on_click(theme, cx, |this, _, window, cx| {
                    this.clear_search(cx);
                    window.focus(&this.search_input.read(cx).focus_handle(), cx);
                }),
            )
    }
}
