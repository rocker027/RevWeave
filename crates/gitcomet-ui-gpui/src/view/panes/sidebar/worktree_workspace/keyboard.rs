//! Row navigation follows the visible list. Activation stays on the same GPUI
//! control as pointer input and therefore uses the same checkout validation.
use super::*;

pub(in super::super) struct RowFocus {
    pub(super) path: PathBuf,
    pub(super) child_index: usize,
    pub(super) handle: FocusHandle,
}

impl RowFocus {
    pub(super) fn register(
        rows: &mut Vec<Self>,
        previous: &mut BTreeMap<PathBuf, FocusHandle>,
        path: &Path,
        child_index: usize,
        cx: &mut gpui::Context<SidebarPaneView>,
    ) -> FocusHandle {
        let handle = previous
            .remove(path)
            .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
        rows.push(Self {
            path: path.to_owned(),
            child_index,
            handle: handle.clone(),
        });
        handle
    }
}

impl SidebarPaneView {
    pub(super) fn workspace_search_field(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement + use<> {
        // TextInput has bound arrow actions. Capture those before they consume
        // the key as cursor motion in this single-line field.
        div()
            .id("worktree_workspace_search")
            .capture_action(cx.listener(|this, _: &crate::kit::Down, window, cx| {
                if this.navigate_workspace_rows("down", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::kit::Up, window, cx| {
                if this.navigate_workspace_rows("up", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .debug_selector(|| "worktree_workspace_search".to_owned())
            .px_2()
            .child(self.workspace_search.clone())
    }

    #[cfg(test)]
    pub(in crate::view) fn focused_workspace_path(&self, window: &Window) -> Option<&Path> {
        self.workspace_rows
            .iter()
            .find(|row| row.handle.is_focused(window))
            .map(|row| row.path.as_path())
    }

    pub(in super::super) fn workspace_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if key.modifiers.modified() || !self.workspace_visible(cx) {
            return false;
        }
        if self.worktree_sync.is_some() {
            return self.step_sync_strategy(key.key.as_str(), window, cx);
        }
        self.navigate_workspace_rows(key.key.as_str(), window, cx)
    }

    fn navigate_workspace_rows(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let search = self.workspace_search.read(cx).focus_handle();
        let searching = search.is_focused(window);
        if key == "/" && !searching {
            return self.open_search(window, cx);
        }
        let rows = &self.workspace_rows;
        let focused = rows.iter().position(|row| row.handle.is_focused(window));
        if rows.is_empty()
            || (!searching && focused.is_none() && !self.sidebar_focus.is_focused(window))
        {
            return false;
        }
        let last = rows.len() - 1;
        let next = match key {
            "down" => focused.map_or(0, |i| (i + 1).min(last)),
            "up" if focused == Some(0) => {
                window.focus(&search, cx);
                return true;
            }
            "up" => focused.map_or(last, |i| i - 1),
            "home" if !searching => 0,
            "end" if !searching => last,
            _ => return false,
        };
        self.workspace_scroll.scroll_to_item(rows[next].child_index);
        window.focus(&rows[next].handle, cx);
        cx.notify();
        true
    }
}
