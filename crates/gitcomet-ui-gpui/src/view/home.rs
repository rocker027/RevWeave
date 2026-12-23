//! The Home page: what a window shows while it has no repository open.

use super::*;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::kit::{Scrollbar, ScrollbarAxis};
use crate::localization::Language;
use crate::view::panels::popover::picker_nav::{
    PickerNavKeys, PickerNavOutcome, handle_picker_nav,
};
use gitcomet_state::session::{Workspace, WorkspaceId};
use gpui::{EventEmitter, ScrollStrategy, Stateful, UniformListScrollHandle, uniform_list};
use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const HOME_MAX_WIDTH_PX: f32 = 960.0;
/// Maximum visible rows. Shorter windows use the actual viewport for paging.
pub(super) const HOME_LIST_MAX_ROWS: usize = 8;

/// The filtered Home rows, in keyboard order: workspaces, then repositories.
#[derive(Default)]
pub(super) struct HomeRows {
    pub(super) workspaces: Vec<Rc<Workspace>>,
    pub(super) repositories: Vec<PathBuf>,
    inputs: Option<HomeRowsInputs>,
}

/// Repaints (including the search caret) reuse filtered rows. Only these
/// inputs can change their contents or ordering.
struct HomeRowsInputs {
    workspace_revision: Option<u64>,
    own: Option<WorkspaceId>,
    query: String,
    pinned: Vec<PathBuf>,
    recent: Vec<PathBuf>,
    workspaces: Vec<Rc<Workspace>>,
    repositories: Vec<PathBuf>,
    search: OnceCell<HomeSearch>,
}

struct HomeSearch {
    workspaces: Vec<Vec<String>>,
    repositories: Vec<String>,
}

impl HomeRowsInputs {
    fn search(&self) -> &HomeSearch {
        self.search.get_or_init(|| HomeSearch {
            workspaces: self
                .workspaces
                .iter()
                .map(|workspace| {
                    std::iter::once(workspace.display_name().to_lowercase())
                        .chain(
                            workspace
                                .repositories
                                .iter()
                                .map(|path| path.to_string_lossy().to_lowercase()),
                        )
                        .collect()
                })
                .collect(),
            repositories: self
                .repositories
                .iter()
                .map(|path| path.to_string_lossy().to_lowercase())
                .collect(),
        })
    }
}

impl HomeRows {
    fn len(&self) -> usize {
        self.workspaces.len() + self.repositories.len()
    }
}

struct HomeColumn {
    title: &'static str,
    frame_id: &'static str,
    list_id: &'static str,
    scrollbar_id: &'static str,
    empty_text: &'static str,
}

type HomeRowsRenderer = fn(
    &mut HomeView,
    std::ops::Range<usize>,
    &mut Window,
    &mut gpui::Context<HomeView>,
) -> Vec<AnyElement>;

fn search_placeholder(language: Language) -> &'static str {
    language.text("Search workspaces and repositories", "搜尋工作區與儲存庫")
}

fn repo_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| path.display().to_string(), ToOwned::to_owned)
}

/// Open workspaces first, then most recently used; the window's own one is left
/// out because it is already here.
pub(super) fn home_workspaces(cx: &App, own: Option<WorkspaceId>) -> Vec<Workspace> {
    let mut workspaces = crate::workspaces::workspaces(cx);
    workspaces.retain(|workspace| Some(workspace.id) != own);
    crate::workspaces::sort_workspaces(&mut workspaces);
    workspaces
}

/// Pinned repositories first, then recents, each listed once.
pub(super) fn home_repositories(pinned: &[PathBuf], recent: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::with_capacity(pinned.len() + recent.len());
    pinned
        .iter()
        .chain(recent)
        .filter(|path| seen.insert(path.as_path()))
        .cloned()
        .collect()
}

/// What Home asks its window to open.
pub(super) enum HomeEvent {
    OpenWorkspace(WorkspaceId),
    OpenRepository(PathBuf),
}

/// Home's search box and lists: the window's other workspaces, then pinned
/// and recent repositories, with one keyboard selection across both.
pub(super) struct HomeView {
    window_handle: gpui::AnyWindowHandle,
    tooltip_host: WeakEntity<TooltipHost>,
    /// The window's own workspace, which the list leaves out.
    workspace_id: Option<WorkspaceId>,
    /// Whether the window shows Home; keys reaching a hidden search box do nothing.
    active: bool,
    pub(super) search_input: Entity<components::TextInput>,
    _search_input_subscription: gpui::Subscription,
    pub(super) search_query: String,
    pub(super) rows: HomeRows,
    /// Index into `rows` in keyboard order (workspaces, then repositories).
    pub(super) selected: Option<usize>,
    workspaces_scroll: UniformListScrollHandle,
    repositories_scroll: UniformListScrollHandle,
    page_scroll: gpui::ScrollHandle,
    last_layout: Option<(gpui::Size<Pixels>, u32, crate::appearance::Appearance)>,
    pub(super) pinned_repos: Vec<PathBuf>,
    pub(super) recent_repos: Vec<PathBuf>,
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub(super) fn new(
        window_handle: gpui::AnyWindowHandle,
        tooltip_host: WeakEntity<TooltipHost>,
        pinned_repos: Vec<PathBuf>,
        recent_repos: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            components::TextInput::new(
                components::TextInputOptions {
                    placeholder: search_placeholder(Language::current(cx)).into(),
                    ..Default::default()
                },
                window,
                cx,
            )
        });
        let search_input_subscription = cx.observe(&search_input, |this, input, cx| {
            this.handle_search_input(&input, cx);
        });
        Self {
            window_handle,
            tooltip_host,
            workspace_id: None,
            active: false,
            search_input,
            _search_input_subscription: search_input_subscription,
            search_query: String::new(),
            rows: HomeRows::default(),
            selected: None,
            workspaces_scroll: UniformListScrollHandle::new(),
            repositories_scroll: UniformListScrollHandle::new(),
            page_scroll: gpui::ScrollHandle::new(),
            last_layout: None,
            pinned_repos,
            recent_repos,
        }
    }

    pub(super) fn set_workspace_id(&mut self, id: Option<WorkspaceId>) {
        self.workspace_id = id;
    }

    pub(super) fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// Reload pinned and recent repositories from the session file. Called on
    /// entering Home and on window activation, never from render.
    pub(super) fn refresh_repositories(&mut self) {
        let session = session::load();
        self.pinned_repos = session.pinned_repos;
        self.recent_repos = session.recent_repos;
    }

    /// Entering Home after closing `closed`: the store records them as recent
    /// in the background, so promote them here rather than race that write.
    pub(super) fn enter(&mut self, closed: &[PathBuf]) {
        self.refresh_repositories();
        for path in closed.iter().rev() {
            session::promote_recent_repo(&mut self.recent_repos, path);
        }
        self.selected = None;
    }

    fn section(title: &'static str, theme: AppTheme) -> gpui::Div {
        div()
            .pt(px(8.0))
            .pb(px(4.0))
            .px(px(4.0))
            .flex_none()
            .text_size(theme.ui_text(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.colors.foreground.secondary)
            .child(title)
    }

    fn list_frame(id: &'static str, theme: AppTheme) -> Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .relative()
            .w_full()
            .min_w(px(0.0))
            .p(px(4.0))
            .rounded(px(theme.radii.panel))
            .border_1()
            .border_color(theme.colors.stroke.subtle)
            .bg(theme.colors.surface.panel)
    }

    fn empty(text: &'static str, theme: AppTheme) -> gpui::Div {
        div()
            .px(px(8.0))
            .py(px(8.0))
            .text_size(theme.ui_text(13.0))
            .text_color(theme.colors.foreground.secondary)
            .child(text)
    }

    /// Every row has this height: `uniform_list` measures only the first one.
    /// Two text lines plus padding, in rems so it follows the font size.
    fn row_height(theme: AppTheme) -> gpui::Rems {
        theme.ui_text(18.0 + 16.0 + 12.0)
    }

    /// Refresh the filtered rows and keep a row selected while any exist.
    pub(super) fn sync_rows(&mut self, cx: &App) {
        let revision = crate::workspaces::revision(cx);
        let current = self.rows.inputs.as_ref().is_some_and(|inputs| {
            inputs.workspace_revision == revision
                && inputs.own == self.workspace_id
                && inputs.pinned == self.pinned_repos
                && inputs.recent == self.recent_repos
        });
        if !current {
            self.rows.inputs = None;
        }
        let inputs = self.rows.inputs.get_or_insert_with(|| HomeRowsInputs {
            workspace_revision: revision,
            own: self.workspace_id,
            query: String::new(),
            pinned: self.pinned_repos.clone(),
            recent: self.recent_repos.clone(),
            workspaces: home_workspaces(cx, self.workspace_id)
                .into_iter()
                .map(Rc::new)
                .collect(),
            repositories: home_repositories(&self.pinned_repos, &self.recent_repos),
            search: OnceCell::new(),
        });
        if !current || inputs.query != self.search_query {
            inputs.query.clone_from(&self.search_query);
            let query = self.search_query.trim().to_lowercase();
            if query.is_empty() {
                self.rows.workspaces.clone_from(&inputs.workspaces);
                self.rows.repositories.clone_from(&inputs.repositories);
            } else {
                let search = inputs.search();
                self.rows.workspaces.clear();
                self.rows.workspaces.extend(
                    inputs
                        .workspaces
                        .iter()
                        .zip(&search.workspaces)
                        .filter(|(_, terms)| terms.iter().any(|term| term.contains(&query)))
                        .map(|(workspace, _)| Rc::clone(workspace)),
                );
                self.rows.repositories.clear();
                self.rows.repositories.extend(
                    inputs
                        .repositories
                        .iter()
                        .zip(&search.repositories)
                        .filter(|(_, path)| path.contains(&query))
                        .map(|(path, _)| path.clone()),
                );
            }
        }
        let count = self.rows.len();
        self.selected = (count > 0).then(|| self.selected.unwrap_or(0).min(count - 1));
    }

    fn scroll_selection_into_view(&self) {
        let Some(ix) = self.selected else {
            return;
        };
        let workspaces = self.rows.workspaces.len();
        if ix < workspaces {
            self.page_scroll.scroll_to_item(1);
            self.workspaces_scroll
                .scroll_to_item(ix, ScrollStrategy::Nearest);
        } else {
            self.page_scroll.scroll_to_bottom();
            self.repositories_scroll
                .scroll_to_item(ix - workspaces, ScrollStrategy::Nearest);
        }
    }

    fn activate_row(&mut self, ix: usize, cx: &mut gpui::Context<Self>) {
        let workspaces = self.rows.workspaces.len();
        if let Some(workspace) = self.rows.workspaces.get(ix) {
            cx.emit(HomeEvent::OpenWorkspace(workspace.id));
        } else if let Some(path) = self.rows.repositories.get(ix - workspaces).cloned() {
            cx.emit(HomeEvent::OpenRepository(path));
        }
    }

    /// The search box's keys: typing filters and selects the first match,
    /// Up/Down walk both lists as one run, Left/Right (with the caret at that
    /// edge) jump to the same position in the other list, Enter opens.
    fn handle_search_input(
        &mut self,
        input: &Entity<components::TextInput>,
        cx: &mut gpui::Context<Self>,
    ) {
        let (keys, left, right, text) = input.update(cx, |input, _| {
            (
                PickerNavKeys::take(input),
                input.take_arrow_left_at_start_pressed(),
                input.take_arrow_right_at_end_pressed(),
                (input.text() != self.search_query).then(|| input.text().to_owned()),
            )
        });
        if let Some(text) = text {
            self.search_query = text;
            self.selected = None;
            self.sync_rows(cx);
            self.page_scroll.scroll_to_item(1);
            self.workspaces_scroll
                .scroll_to_item_strict(0, ScrollStrategy::Top);
            self.repositories_scroll
                .scroll_to_item_strict(0, ScrollStrategy::Top);
            cx.notify();
            return;
        }
        if !self.active || (!left && !right && keys == PickerNavKeys::default()) {
            return;
        }
        self.sync_rows(cx);
        let workspaces = self.rows.workspaces.len();
        let repositories = self.rows.repositories.len();

        if left || right {
            if let Some(ix) = self.selected
                && workspaces > 0
                && repositories > 0
            {
                self.selected = Some(if right && ix < workspaces {
                    workspaces + ix.min(repositories - 1)
                } else if left && ix >= workspaces {
                    (ix - workspaces).min(workspaces - 1)
                } else {
                    ix
                });
                self.scroll_selection_into_view();
                cx.notify();
            }
            return;
        }

        let page_rows = if self.selected.is_some_and(|ix| ix < workspaces) {
            &self.workspaces_scroll
        } else {
            &self.repositories_scroll
        };
        let page_rows = {
            let scroll = page_rows.0.borrow();
            scroll
                .last_item_size
                .filter(|size| size.item.height > px(0.0))
                .map_or(HOME_LIST_MAX_ROWS, |size| {
                    ((scroll.base_handle.bounds().size.height / size.item.height).floor() as usize)
                        .clamp(1, HOME_LIST_MAX_ROWS)
                })
        };
        match handle_picker_nav(
            &keys,
            &mut self.selected,
            workspaces + repositories,
            page_rows,
        ) {
            PickerNavOutcome::Navigated => {
                self.scroll_selection_into_view();
                cx.notify();
            }
            PickerNavOutcome::Enter => {
                if let Some(ix) = self.selected {
                    self.activate_row(ix, cx);
                }
            }
            PickerNavOutcome::Escape => {
                if !self.search_query.is_empty() {
                    input.update(cx, |input, cx| input.set_text("", cx));
                }
            }
            PickerNavOutcome::Idle => {}
        }
    }

    /// Focus the search box (entering Home) or release it (leaving Home) once
    /// the snapshot has been applied; this path has no `Window`.
    pub(super) fn defer_search_focus(&self, focus: bool, cx: &mut gpui::Context<Self>) {
        let handle = self.search_input.read(cx).focus_handle();
        let window_handle = self.window_handle;
        cx.defer(move |cx| {
            let _ = window_handle.update(cx, |_root, window, cx| {
                if focus {
                    window.focus(&handle, cx);
                } else if handle.is_focused(window) {
                    window.blur(cx);
                }
            });
        });
    }

    pub(super) fn search_focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.search_input.read(cx).focus_handle()
    }

    fn remove_workspace(&mut self, id: WorkspaceId, cx: &mut gpui::Context<Self>) {
        let view = cx.entity().downgrade();
        cx.defer(move |cx| {
            crate::app::delete_workspace(cx, id);
            let _ = view.update(cx, |this, cx| {
                this.sync_rows(cx);
                cx.notify();
            });
        });
    }

    /// Drop a repository from Home: forget it and, if pinned, unpin it too,
    /// since a pin would otherwise keep it listed.
    fn remove_repository(&mut self, path: &Path, cx: &mut gpui::Context<Self>) {
        if self.pinned_repos.iter().any(|pinned| pinned == path) {
            let _ = session::remove_pinned_repo(path);
            self.pinned_repos.retain(|pinned| pinned != path);
        }
        let _ = session::remove_recent_repo(path);
        self.recent_repos.retain(|recent| recent != path);
        self.sync_rows(cx);
        cx.notify();
    }

    /// The Enter pill (selected row only) and the remove cross, which shows on
    /// hover and stays visible on the selected row for keyboard users.
    fn row_trailing(
        &self,
        row_group: SharedString,
        index: usize,
        selected: bool,
        theme: AppTheme,
        ui_scale: crate::ui_scale::UiScale,
        remove: Option<(
            &'static str,
            SharedString,
            Arc<components::OnRemoveFn<Self>>,
        )>,
        cx: &gpui::Context<Self>,
    ) -> Vec<AnyElement> {
        let mut trailing = Vec::new();
        if selected {
            trailing.push(
                components::selected_hint_pill(theme, ui_scale, "Enter".into())
                    .debug_selector(|| "home_enter_hint".to_string())
                    .into_any_element(),
            );
        }
        if let Some((id_prefix, tooltip, on_remove)) = remove {
            trailing.push(
                components::remove_row_button(
                    id_prefix,
                    theme,
                    ui_scale,
                    index,
                    row_group,
                    selected,
                    Some(tooltip),
                    Some(self.tooltip_host.clone()),
                    on_remove,
                    cx,
                )
                .into_any_element(),
            );
        }
        trailing
    }

    fn row(
        id: SharedString,
        leading: AnyElement,
        text: (String, String),
        selected: bool,
        trailing: Vec<AnyElement>,
        theme: AppTheme,
    ) -> Stateful<gpui::Div> {
        let (title, detail) = text;
        let debug_id = id.clone();
        let group = id.clone();
        div()
            .group(group)
            .id(id)
            .debug_selector(move || debug_id.to_string())
            .relative()
            .w_full()
            .min_w(px(0.0))
            .h(Self::row_height(theme))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(theme.radii.row))
            .control_interaction(
                components::InteractionStyle::list_row(theme).selection_outline(false),
                components::InteractionState::default()
                    .selected(selected, theme.colors.interaction.selected_background),
            )
            .when(selected, |row| {
                row.child(
                    div()
                        .debug_selector(|| "home_selection_marker".into())
                        .absolute()
                        .left_0()
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(px(3.0))
                        .rounded_full()
                        .bg(theme.colors.accent.foreground),
                )
            })
            .child(leading)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(theme.ui_text(13.0))
                            .line_height(theme.ui_text(18.0))
                            .text_color(if selected {
                                theme.colors.interaction.selected_foreground
                            } else {
                                theme.colors.foreground.primary
                            })
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(theme.ui_text(12.0))
                            .line_height(theme.ui_text(16.0))
                            .text_color(theme.colors.foreground.secondary)
                            .truncate()
                            .child(detail),
                    ),
            )
            .children(trailing)
    }

    fn render_workspace_rows(
        this: &mut Self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = AppTheme::current(cx);
        let language = Language::current(cx);
        let ui_scale = crate::ui_scale::UiScale::from_percent(crate::ui_scale::current(cx).percent);
        range
            .filter_map(|ix| this.rows.workspaces.get(ix).cloned().map(|w| (ix, w)))
            .map(|(ix, workspace)| {
                let id = workspace.id;
                let row_id: SharedString = format!("home_workspace_{id}").into();
                let selected = this.selected == Some(ix);
                // A workspace open in another window would reappear at once.
                let remove = (!crate::workspaces::is_open_in_a_window(cx, id)).then(|| {
                    let on_remove: Arc<components::OnRemoveFn<Self>> =
                        Arc::new(move |this: &mut Self, _ix, _window, cx| {
                            this.remove_workspace(id, cx);
                        });
                    (
                        "home_workspace_remove",
                        language.text("Delete workspace", "刪除工作區").into(),
                        on_remove,
                    )
                });
                let trailing =
                    this.row_trailing(row_id.clone(), ix, selected, theme, ui_scale, remove, cx);
                components::picker_row(
                    theme,
                    ui_scale,
                    &crate::view::workspace_picker::workspace_picker_item(&workspace, language),
                    components::PickerRowSpec {
                        id: row_id.clone().into(),
                        selector_prefix: "home",
                        key: components::PickerRowKey::Text(id.to_string().into()),
                        row_selector: Some(row_id.clone()),
                        selected,
                        marked: false,
                        match_range: None,
                        leading_icon: None,
                    },
                    Some(this.tooltip_host.clone()),
                    cx,
                )
                .group(row_id)
                .children(trailing)
                .on_activate(
                    false,
                    controls::ControlActivation::PreserveFocus,
                    cx.listener(move |this, _e: &ClickEvent, _window, cx| {
                        this.selected = Some(ix);
                        cx.emit(HomeEvent::OpenWorkspace(id));
                    }),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_repository_rows(
        this: &mut Self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = AppTheme::current(cx);
        let language = Language::current(cx);
        let scale = crate::ui_scale::UiScale::from_percent(crate::ui_scale::current(cx).percent);
        let offset = this.rows.workspaces.len();
        range
            .filter_map(|ix| this.rows.repositories.get(ix).cloned().map(|p| (ix, p)))
            .map(|(ix, path)| {
                let selected = this.selected == Some(offset + ix);
                let name = repo_name(&path);
                let parent = path
                    .parent()
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_default();
                let pinned = this.pinned_repos.contains(&path);
                let detail = if pinned {
                    let pinned = language.text("Pinned", "已釘選");
                    format!("{pinned} · {parent}")
                } else {
                    parent
                };
                let badge = components::repository_initials_box(
                    theme,
                    scale,
                    components::repository_initials(&name).into(),
                    selected,
                )
                .into_any_element();
                let row_id: SharedString =
                    format!("home_recent_{}", session::path_storage_key(&path)).into();
                let remove_path = path.clone();
                let on_remove: Arc<components::OnRemoveFn<Self>> =
                    Arc::new(move |this: &mut Self, _ix, _window, cx| {
                        this.remove_repository(&remove_path, cx);
                    });
                let tooltip = if pinned {
                    language.text(
                        "Unpin and remove from recent repositories",
                        "取消釘選並從最近儲存庫移除",
                    )
                } else {
                    language.text("Remove from recent repositories", "從最近儲存庫移除")
                };
                let trailing = this.row_trailing(
                    row_id.clone(),
                    ix,
                    selected,
                    theme,
                    scale,
                    Some(("home_recent_remove", tooltip.into(), on_remove)),
                    cx,
                );
                Self::row(row_id, badge, (name, detail), selected, trailing, theme)
                    .on_activate(
                        false,
                        controls::ControlActivation::PreserveFocus,
                        cx.listener(move |this, _e: &ClickEvent, _window, cx| {
                            this.selected = Some(offset + ix);
                            cx.emit(HomeEvent::OpenRepository(path.clone()));
                        }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// A column: header plus a list capped at `HOME_LIST_MAX_ROWS` rows that
    /// renders only what is in view.
    fn column(
        &self,
        labels: HomeColumn,
        count: usize,
        row_height: gpui::AbsoluteLength,
        scroll: UniformListScrollHandle,
        rows: HomeRowsRenderer,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let theme = AppTheme::current(cx);
        let frame = Self::list_frame(labels.frame_id, theme);
        let body = if count == 0 {
            frame.child(Self::empty(labels.empty_text, theme))
        } else {
            let visible = count.min(HOME_LIST_MAX_ROWS) as f32;
            let height: gpui::AbsoluteLength = match row_height {
                gpui::AbsoluteLength::Pixels(row) => (row * visible).into(),
                gpui::AbsoluteLength::Rems(row) => (row * visible).into(),
            };
            let gutter = Scrollbar::visible_gutter(scroll.clone(), ScrollbarAxis::Vertical);
            let list = uniform_list(labels.list_id, count, cx.processor(rows))
                .h_full()
                .pr(gutter)
                .track_scroll(&scroll);
            frame.flex().flex_col().min_h(px(0.)).child(
                div()
                    .relative()
                    .w_full()
                    .h(height)
                    .min_h(px(0.))
                    .min_w(px(0.0))
                    .child(restrict_scroll_to_vertical_axis(list))
                    .child(Scrollbar::new(labels.scrollbar_id, scroll).render(theme)),
            )
        };
        div()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .max_h_full()
            .flex()
            .flex_col()
            .child(Self::section(labels.title, theme))
            .child(body)
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = AppTheme::current(cx);
        let language = Language::current(cx);
        let percent = crate::ui_scale::current(cx).percent;
        let scaled_px = crate::ui_scale::scaler(percent);
        let placeholder = search_placeholder(language);
        if self.search_input.read(cx).placeholder() != placeholder {
            self.search_input
                .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
        self.sync_rows(cx);
        let viewport = window.viewport_size();
        // Changing the text size or density changes both row and header heights,
        // even when the window stays where it is.
        let layout = (viewport, percent, theme.metrics);
        let previous = self.last_layout.replace(layout);
        if previous.is_some() && previous != Some(layout) {
            self.scroll_selection_into_view();
        }
        let stacked = viewport.width < scaled_px(680.);
        let filtering = !self.search_query.trim().is_empty();
        let workspaces_column = self.column(
            HomeColumn {
                title: language.text("Workspaces", "工作區"),
                frame_id: "home_workspaces_list",
                list_id: "home_workspaces_rows",
                scrollbar_id: "home_workspaces_scrollbar",
                empty_text: if filtering {
                    language.text("No matching workspaces.", "沒有相符的工作區。")
                } else {
                    language.text(
                        "No saved workspaces yet. Every window with repositories open is one.",
                        "尚未儲存任何工作區。每個開啟儲存庫的視窗都是一個工作區。",
                    )
                },
            },
            self.rows.workspaces.len(),
            // Workspace rows are the shared picker rows, repositories Home's own.
            components::picker_row_height(crate::ui_scale::UiScale::from_percent(percent), true)
                .into(),
            self.workspaces_scroll.clone(),
            Self::render_workspace_rows,
            cx,
        );
        let repositories_column = self.column(
            HomeColumn {
                title: language.text("Recent repositories", "最近的儲存庫"),
                frame_id: "home_recent_list",
                list_id: "home_recent_rows",
                scrollbar_id: "home_recent_scrollbar",
                empty_text: if filtering {
                    language.text("No matching repositories.", "沒有相符的儲存庫。")
                } else {
                    language.text(
                        "Repositories you open appear here.",
                        "開啟過的儲存庫會顯示在這裡。",
                    )
                },
            },
            self.rows.repositories.len(),
            Self::row_height(theme).into(),
            self.repositories_scroll.clone(),
            Self::render_repository_rows,
            cx,
        );
        div()
            .w_full()
            .flex_1()
            .min_h(scaled_px(if stacked { 278. } else { 168. }))
            .flex()
            .flex_col()
            .gap(scaled_px(12.0))
            .child(
                div()
                    .id("home_search")
                    .debug_selector(|| "home_search".to_string())
                    .w_full()
                    .flex_none()
                    .child(self.search_input.clone()),
            )
            .child(
                div()
                    .id("home_columns")
                    .debug_selector(|| "home_columns".to_string())
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(stacked, |columns| columns.flex_col())
                    .when(!stacked, |columns| columns.items_start())
                    .gap(scaled_px(16.0))
                    .child(workspaces_column)
                    .child(repositories_column),
            )
    }
}

impl GitCometView {
    pub(super) fn open_workspace_from_home(
        &mut self,
        id: WorkspaceId,
        cx: &mut gpui::Context<Self>,
    ) {
        let window_id = self.window_handle.window_id();
        // Adoption updates this view, so leave the listener first.
        cx.defer(move |cx| crate::app::open_workspace_in_window(cx, window_id, id));
    }

    /// Records the window's workspace, which Home leaves out of its list.
    pub(super) fn set_workspace_id(
        &mut self,
        id: Option<WorkspaceId>,
        cx: &mut gpui::Context<Self>,
    ) {
        self.workspace_id = id;
        self.home.update(cx, |home, _| home.set_workspace_id(id));
    }

    pub(super) fn home_screen(&mut self, cx: &mut gpui::Context<Self>) -> AnyElement {
        if matches!(
            self.state.git_runtime.availability,
            gitcomet_core::process::GitExecutableAvailability::Checking
        ) {
            return self.startup_repository_loading_screen(cx);
        }
        if self.git_runtime_unavailable() {
            return self.git_unavailable_splash(cx);
        }

        let theme = self.theme;
        let language = Language::current(cx);
        let scaled_px = crate::ui_scale::scaler(self.ui_scale_percent);
        let colors = theme.colors.interstitial;
        let cta_scale = crate::ui_scale::UiScale::from_percent(self.ui_scale_percent);

        let open_button = components::interstitial_cta_button(
            "home_open_repo",
            language.text("Open Repository", "開啟儲存庫"),
            "icons/folder.svg",
            true,
            theme,
            cta_scale,
        )
        .gitcomet_tooltip(
            theme,
            language
                .text("Open an existing repository", "開啟現有的儲存庫")
                .into(),
        )
        .on_activate(
            false,
            controls::ControlActivation::Action,
            cx.listener(|this, _e, window, cx| this.prompt_open_repo(window, cx)),
        );

        let clone_button = {
            let last_bounds: Rc<RefCell<Option<Bounds<Pixels>>>> = Rc::new(RefCell::new(None));
            let last_bounds_for_prepaint = Rc::clone(&last_bounds);
            let last_bounds_for_click = Rc::clone(&last_bounds);
            let button = components::interstitial_cta_button(
                "home_clone_repo",
                language.text("Clone Repository", "複製儲存庫"),
                "icons/cloud.svg",
                false,
                theme,
                cta_scale,
            )
            .gitcomet_tooltip(
                theme,
                language
                    .text("Clone a repository from a URL", "從網址複製儲存庫")
                    .into(),
            )
            .on_activate(
                false,
                controls::ControlActivation::Action,
                cx.listener(move |this, e: &ClickEvent, window, cx| {
                    let bounds = (*last_bounds_for_click.borrow())
                        .unwrap_or_else(|| Bounds::new(e.position(), size(px(0.0), px(0.0))));
                    this.open_popover_for_bounds(PopoverKind::CloneRepo, bounds, window, cx);
                }),
            );
            div()
                .on_children_prepainted(move |children_bounds, _window, _cx| {
                    if let Some(bounds) = children_bounds.first() {
                        *last_bounds_for_prepaint.borrow_mut() = Some(*bounds);
                    }
                })
                .child(button)
        };

        let init_button = (!self.blocks_repository_management_actions()).then(|| {
            components::interstitial_cta_button(
                "home_init_repo",
                language.text("Initialize Repository", "初始化儲存庫"),
                "icons/git_branch.svg",
                false,
                theme,
                cta_scale,
            )
            .gitcomet_tooltip(
                theme,
                language
                    .text(
                        "Create a new repository in a folder",
                        "在資料夾中建立儲存庫",
                    )
                    .into(),
            )
            .on_activate(
                false,
                controls::ControlActivation::Action,
                cx.listener(|this, _e, window, cx| this.prompt_init_repo(window, cx)),
            )
        });

        let open_repo_fallback = self.open_repo_panel.then(|| {
            div()
                .w_full()
                .child(
                    div()
                        .pb(scaled_px(8.0))
                        .text_size(theme.ui_text(11.0))
                        .text_color(colors.muted)
                        .text_center()
                        .child(language.text(
                            "Native folder picker unavailable. Enter a repository path manually.",
                            "無法使用系統的資料夾選擇器。請手動輸入儲存庫路徑。",
                        )),
                )
                .child(self.open_repo_panel(cx))
        });

        // Keep the header one scroll item even when the actions wrap, the
        // tagline is absent, or the manual path input opens.
        let header = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(scaled_px(12.0))
            .child(
                div()
                    .id("home_title")
                    .debug_selector(|| "home_title".to_string())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(scaled_px(10.0))
                    .child(Self::interstitial_logo(theme, scaled_px(28.0)))
                    .child(
                        div()
                            .text_size(theme.ui_text(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child(crate::view::product_name()),
                    ),
            )
            .when_some(
                gitcomet_core::identity::current().branding().tagline,
                |home, tagline| {
                    home.child(
                        div()
                            .id("home_tagline")
                            .debug_selector(|| "home_tagline".to_string())
                            .mt(scaled_px(-8.0))
                            .flex_none()
                            .text_size(theme.ui_text(14.0))
                            .text_color(colors.muted)
                            .child(tagline),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap(scaled_px(10.0))
                    .child(
                        div()
                            .id("home_open_repo_action")
                            .debug_selector(|| "home_open_repo_action".to_string())
                            .child(open_button),
                    )
                    .child(
                        div()
                            .id("home_clone_repo_action")
                            .debug_selector(|| "home_clone_repo_action".to_string())
                            .child(clone_button),
                    )
                    .children(init_button.map(|button| {
                        div()
                            .id("home_init_repo_action")
                            .debug_selector(|| "home_init_repo_action".to_string())
                            .child(button)
                    })),
            )
            .children(open_repo_fallback);

        div()
            .id("repository_entry_screen")
            .debug_selector(|| "repository_entry_screen".to_string())
            .relative()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(self.splash_backdrop_base())
            .on_drop(
                cx.listener(|this, paths: &gpui::ExternalPaths, _window, cx| {
                    this.submit_external_drag_payload_from_home(paths.clone(), cx);
                }),
            )
            .child(self.interstitial_backdrop())
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .justify_center()
                    .px_4()
                    .child(
                        div()
                            .id("home_scroll")
                            .w_full()
                            .h_full()
                            .max_w(scaled_px(HOME_MAX_WIDTH_PX))
                            .overflow_y_scroll()
                            .track_scroll(&self.home.read(cx).page_scroll)
                            .pt(scaled_px(40.0))
                            .pb(scaled_px(24.0))
                            .flex()
                            .flex_col()
                            .gap(scaled_px(12.0))
                            .child(header)
                            .child(self.home.clone()),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_repositories_lead_and_recents_are_not_repeated() {
        let pinned = vec![PathBuf::from("/r/b"), PathBuf::from("/r/b")];
        let recent = vec![PathBuf::from("/r/a"), PathBuf::from("/r/b")];
        assert_eq!(
            home_repositories(&pinned, &recent),
            vec![PathBuf::from("/r/b"), PathBuf::from("/r/a")]
        );
    }
}
