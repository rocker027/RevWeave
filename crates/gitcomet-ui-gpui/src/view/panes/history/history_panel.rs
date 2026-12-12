use super::super::super::*;
use crate::kit::interaction as controls;
use crate::localization::{Language, text};
use std::cell::RefCell;
use std::rc::Rc;

use super::{
    HistoryPointerClick, HistoryPrimarySelection, HistoryView, history_worktree_menu_invoker,
    history_worktree_menu_target,
};
use crate::view::caches::{HistoryListPlan, HistoryListRow};
use crate::view::components::{ControlInteractionExt, InteractionState, InteractionStyle};

/// The log's column-header bar and the chips inside it ("All branches", the
/// author filter). Bar and chips lift together, so the targets track the row.
const HISTORY_HEADER_HEIGHT_PX: f32 = 24.0;
const HISTORY_HEADER_COMFORTABLE_HEIGHT_PX: f32 = 32.0;
const HISTORY_HEADER_CHIP_HEIGHT_PX: f32 = 18.0;
const HISTORY_HEADER_CHIP_COMFORTABLE_HEIGHT_PX: f32 = 26.0;

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        self.last_window_size = window.viewport_size();
        let headers = self.sync_history_annotations(window, cx);
        let content = self.history_view_inner(window, cx);
        if headers.is_empty() {
            return content.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(headers)
            .child(content)
            .into_any_element()
    }
}

impl HistoryView {
    pub(super) fn dismiss_history_refs_hover(&self, cx: &mut gpui::Context<Self>) {
        let root_view = self.root_view.clone();
        // History reveal completion can run while GitCometView is already inside a root update.
        // Defer hover dismissal so GPUI does not attempt to lease the root view twice.
        cx.defer(move |cx| {
            let _ = root_view.update(cx, |root, cx| {
                root.dismiss_history_refs_menus(cx);
            });
        });
    }

    /// Like [`Self::dismiss_history_refs_hover`], for a state change that only
    /// moved the selection: the refs card stays when that is the selection its
    /// own click made. Any change to the rows or refs still retracts it.
    pub(super) fn dismiss_history_refs_hover_after_state_change(
        &self,
        cx: &mut gpui::Context<Self>,
    ) {
        let selected = self
            .active_repo()
            .and_then(|repo| Some((repo.id, repo.history_state.selected_commit.clone()?)));
        let root_view = self.root_view.clone();
        cx.defer(move |cx| {
            let _ = root_view.update(cx, |root, cx| {
                if root
                    .history_refs_hover_host
                    .read(cx)
                    .kept_by_card_selection(selected.as_ref())
                {
                    return;
                }
                root.dismiss_history_refs_menus(cx);
            });
        });
    }

    fn history_view_inner(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let theme = self.theme;
        let scrollbar_gutter = super::history_scrollbar_gutter();
        let manual = std::mem::take(&mut self.scroll_interaction.borrow_mut().manual_pending);
        if manual {
            self.cancel_history_scroll_reveal();
        }
        // Lets a new indexed viewport start from the pitch its rows will get.
        let row_height = crate::view::rows::history_row_height(self.ui_scale());
        self.scroll_interaction.borrow_mut().snapped_row_height = Some((
            row_height,
            f64::from(f32::from(window.pixel_snap(row_height))),
        ));
        self.ensure_indexed_history(cx);
        self.apply_indexed_history(cx);
        if self.indexed.presentation.is_none() && !self.indexed_is_building() {
            self.apply_pending_history_cache();
            self.ensure_history_cache(cx);
        }
        self.sync_indexed_plan(cx);
        self.prepare_indexed_window(cx);
        self.sync_history_loading(cx);
        self.ensure_relative_time_tick(cx);
        self.drive_pending_history_reveal(cx);
        if self.sync_history_find(cx) {
            // The jump happens after preparing this frame's text window.
            // Notify during drawing cannot invalidate the next frame.
            window.request_animation_frame();
        }
        let plan = self.ensure_history_list_plan();
        if self.indexed.presentation.is_none() {
            self.sync_history_viewport(&plan, cx);
        }
        self.sync_signature_viewport(&plan, cx);
        let repo = self.active_repo();
        let commits_count = self
            .history_cache
            .as_ref()
            .map(|cache| cache.base.visible_indices.len())
            .unwrap_or(0);
        let count = self.indexed.presentation.as_ref().map_or_else(
            || plan.list_len(commits_count),
            |shown| self.indexed.plan.list_len(shown.graph.projection.len()),
        );

        let bg = theme.colors.surface.canvas;

        let body: AnyElement = if count == 0 && self.history_initial_loading() {
            // Decorative only: these boxes never contribute a fabricated scroll range.
            let height = crate::view::rows::history_row_height(self.ui_scale());
            let rows =
                (f32::from(self.last_window_size.height) / f32::from(height)).ceil() as usize;
            div()
                .h_full()
                .min_h(px(0.0))
                .overflow_hidden()
                .pr(scrollbar_gutter)
                .when(
                    self.loading
                        .initial_skeleton_visible(cx.background_executor().now()),
                    |body| body.children((0..rows).map(|row| self.history_skeleton_row(row, None))),
                )
                .into_any_element()
        } else if count == 0 {
            let history = text(cx, "History", "提交歷史");
            match repo.map(|r| &r.log) {
                None => components::empty_state(
                    theme,
                    history,
                    text(cx, "No repository.", "沒有開啟的儲存庫。"),
                )
                .into_any_element(),
                Some(Loadable::Loading) => div().into_any_element(),
                Some(Loadable::Error(e)) => {
                    components::empty_state(theme, history, e.clone()).into_any_element()
                }
                Some(Loadable::NotLoaded) | Some(Loadable::Ready(_)) => {
                    components::empty_state(theme, history, text(cx, "No commits.", "尚無提交。"))
                        .into_any_element()
                }
            }
        } else if self.indexed.presentation.is_some() {
            self.indexed_history_body(cx).into_any_element()
        } else {
            let list = uniform_list(
                "history_main",
                count,
                cx.processor(Self::render_history_table_rows),
            )
            .h_full()
            .track_scroll(&self.history_scroll)
            .on_scroll_wheel(cx.listener(Self::history_wheel));
            let list = restrict_scroll_to_vertical_axis(list);
            let should_load_more = {
                let state = self.history_scroll.0.borrow();
                let scroll_handle = state.base_handle.clone();
                // The scroll handle still describes the previous layout here.
                // Use the rows this frame will lay out, and do not paginate a
                // newer source while its graph is still being built.
                let viewport = state
                    .last_item_size
                    .map(|size| size.item.height)
                    .unwrap_or(px(0.0));
                let content = crate::view::rows::history_row_height(self.ui_scale()) * count as f32;
                let max_offset = (content - viewport).max(px(0.0));
                let should_load_by_scroll = -scroll_handle.offset().y + px(240.0) >= max_offset;

                state.last_item_size.is_some()
                    && repo.is_some_and(|repo| {
                        !repo.log_loading_more
                            && !repo.history_state.indexed.loading
                            && repo.history_state.indexed.index.is_none()
                            && matches!(
                                &repo.log,
                                Loadable::Ready(page) if page.next_cursor.is_some()
                                    && self.history_cache.as_ref().is_some_and(|cache| Arc::ptr_eq(&cache.page, page))
                            )
                    })
                    && should_load_by_scroll
            };
            if should_load_more && let Some(repo_id) = self.active_repo_id() {
                self.store.dispatch(Msg::LoadMoreHistory { repo_id });
            }
            div()
                .id("history_main_scroll_container")
                .relative()
                .h_full()
                .child(
                    div()
                        .h_full()
                        .min_h(px(0.0))
                        .pr(scrollbar_gutter)
                        .child(list),
                )
                .child({
                    let mut scrollbar = components::Scrollbar::new(
                        "history_main_scrollbar",
                        super::scroll::HistoryScrollDriver {
                            view: cx.entity().downgrade(),
                            handle: self.history_scroll.clone(),
                            interaction: self.scroll_interaction.clone(),
                        },
                    )
                    .always_visible()
                    .focus_on_press(self.history_panel_focus_handle.clone());
                    if self
                        .history_cache
                        .as_ref()
                        .is_some_and(|cache| cache.page.next_cursor.is_some())
                    {
                        scrollbar = scrollbar.max_thumb_length(px(48.0));
                    }
                    scrollbar.render(theme)
                })
                .into_any_element()
        };

        let toolbar = self.graph_toolbar(window, cx);
        let find_bar = self.render_history_find(scrollbar_gutter, cx);

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .h_full()
            .min_h(px(0.0))
            .bg(bg)
            .track_focus(&self.history_panel_focus_handle)
            .on_mouse_down_all({
                let view = cx.entity().downgrade();
                move |event, phase, _, _, cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && (event.button != MouseButton::Left
                            || event.click_count != 2
                            || event.modifiers.number_of_modifiers() != 0)
                        && let Some(view) = view.upgrade()
                        && view.read(cx).history_first_pointer_click.is_some()
                    {
                        view.update(cx, |this, _| this.history_first_pointer_click = None);
                    }
                }
            })
            .on_mouse_up_all({
                let view = cx.entity().downgrade();
                move |event, phase, _, _, cx| {
                    if phase == gpui::DispatchPhase::Capture
                        && event.button == MouseButton::Left
                        && event.click_count == 2
                        && let Some(view) = view.upgrade()
                        && view.read(cx).history_first_pointer_click.is_some()
                    {
                        // Row handlers consume valid pairs in bubble. A release
                        // outside the pressed control consumes the pair too.
                        cx.defer(move |cx| {
                            view.update(cx, |this, _| this.history_first_pointer_click = None)
                        });
                    }
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e: &MouseDownEvent, window, cx| {
                    window.focus(&this.history_panel_focus_handle, cx);
                }),
            )
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if !this.history_panel_focus_handle.is_focused(window) {
                    return;
                }
                let key = e.keystroke.key.as_str();
                let mods = e.keystroke.modifiers;

                if key == "escape"
                    && cx.active_drag().is_some_and(|drag| {
                        drag.value
                            .is::<crate::view::rows::branch_drag::BranchDrag>()
                    })
                {
                    window.cancel_drag(cx);
                    cx.stop_propagation();
                    return;
                }

                if key == "f10" && mods.shift && mods.number_of_modifiers() == 1 {
                    if this.open_review_history_menu(window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }

                let command_edge = mods.number_of_modifiers() == 1
                    && match key {
                        "up" if cfg!(target_os = "macos") && mods.platform => {
                            this.history_select_edge(-1, cx)
                        }
                        "down" if cfg!(target_os = "macos") && mods.platform => {
                            this.history_select_edge(1, cx)
                        }
                        "home" if mods.control => this.history_select_edge(-1, cx),
                        "end" if mods.control => this.history_select_edge(1, cx),
                        _ => false,
                    };
                let handled = command_edge
                    || !mods.control
                        && !mods.alt
                        && !mods.platform
                        && !mods.function
                        && match (key, mods.shift) {
                            ("up" | "k", true) => this.history_select_on_branch(-1, cx),
                            ("down" | "j", true) => this.history_select_on_branch(1, cx),
                            ("up" | "k", false) => this.history_select_adjacent_commit(-1, cx),
                            ("down" | "j", false) => this.history_select_adjacent_commit(1, cx),
                            ("m", compare) => {
                                e.is_held || this.graph_comparison_key(compare, window, cx)
                            }
                            ("pageup", false) => this.history_select_page(-1, cx),
                            ("pagedown", false) => this.history_select_page(1, cx),
                            ("." | "period", false) => this.jump_to_head(window, cx),
                            ("home", false) => this.history_select_edge(-1, cx),
                            ("end", false) => this.history_select_edge(1, cx),
                            ("enter", false) => {
                                if !this.history_open_selected_worktree(window, cx) {
                                    crate::view::review_navigation::defer(
                                        this.root_view.clone(),
                                        crate::view::review_navigation::ReviewNavigation::Files {
                                            from_graph: true,
                                        },
                                        window,
                                        cx,
                                    );
                                }
                                true
                            }
                            ("escape", false) if this.history_find_is_open() => {
                                this.close_history_find(window, cx);
                                true
                            }
                            ("escape", false) => {
                                crate::view::review_navigation::defer(
                                    this.root_view.clone(),
                                    crate::view::review_navigation::ReviewNavigation::WorkingCopy,
                                    window,
                                    cx,
                                );
                                true
                            }
                            _ => false,
                        };

                if handled {
                    cx.stop_propagation();
                    cx.notify();
                    window.refresh();
                }
            }))
            .children(toolbar)
            .child(
                div()
                    .w_full()
                    .bg(bg)
                    .border_b_1()
                    .border_color(theme.colors.stroke.subtle)
                    .child(
                        div()
                            .pr(scrollbar_gutter)
                            .child(self.history_column_headers(cx)),
                    ),
            )
            .child(
                div()
                    // Anchor find to the list. Both the actions and the
                    // author filter can add a row above it at narrow widths.
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(div().flex_1().min_h(px(0.0)).child(body))
                    .children(find_bar),
            )
    }

    pub(in crate::view) fn complete_history_double_click(
        &mut self,
        click: &gpui::MouseClickEvent,
        clicked: HistoryPointerClick,
    ) -> bool {
        let first = self.history_first_pointer_click.take();
        if click.down.click_count != click.up.click_count
            || click.down.modifiers.number_of_modifiers() != 0
            || click.up.modifiers.number_of_modifiers() != 0
        {
            return false;
        }
        if click.up.click_count == 1 {
            self.history_first_pointer_click = Some(clicked);
            return false;
        }
        click.up.click_count == 2 && first == Some(clicked)
    }

    /// Run a branch label's double-click: check it out, open the worktree that
    /// already has it, or track a remote branch. The graph's chips and the refs
    /// hover card share this. Returns false when the branch has no activation.
    pub(in crate::view) fn activate_history_branch(
        &mut self,
        repo_id: RepoId,
        target: &BranchMenuTarget,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let activation = self
            .active_repo()
            .filter(|repo| repo.id == repo_id)
            .and_then(|repo| crate::view::rows::history_double_click_branch(repo, target));
        self.apply_history_branch_activation(repo_id, activation, window, cx)
    }

    /// All graph surfaces share this task. A second double-click supersedes a
    /// pending worktree lookup even when the selected branch is already active.
    pub(in crate::view) fn apply_history_branch_activation(
        &mut self,
        repo_id: RepoId,
        activation: Option<crate::view::rows::HistoryBranchActivation>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.pending_graph_branch_lookup = None;
        let Some(activation) = activation else {
            return false;
        };
        let Some(repo) = self.active_repo().filter(|repo| repo.id == repo_id) else {
            return false;
        };
        match activation {
            crate::view::rows::HistoryBranchActivation::Checkout(name) => {
                self.store.dispatch(Msg::CheckoutBranch { repo_id, name });
            }
            crate::view::rows::HistoryBranchActivation::Open(path) => {
                crate::app::open_repository_from_view(cx, window.window_handle().window_id(), path);
            }
            crate::view::rows::HistoryBranchActivation::Remote { remote, branch } => {
                self.pending_graph_branch_lookup = Some(
                    self.store
                        .activate_graph_remote_branch(repo, remote, branch, window, cx),
                );
            }
        }
        cx.notify();
        true
    }

    pub(in crate::view) fn open_history_worktree_row(
        &self,
        repo_id: RepoId,
        lifetime: u64,
        path: &std::path::Path,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(state) = self.store.snapshot() else {
            return false;
        };
        if !history_worktree_menu_target(&state, repo_id, path)
            .is_some_and(|(current_lifetime, _)| current_lifetime == lifetime)
            || !state.repos.iter().any(|repo| {
                repo.id == repo_id
                    && repo
                        .worktree_dirty
                        .ready()
                        .is_some_and(|dirty| dirty.iter().any(|summary| summary.path == path))
            })
        {
            return false;
        }
        crate::app::open_repository_from_view(
            cx,
            window.window_handle().window_id(),
            path.to_path_buf(),
        );
        true
    }

    /// Enter on a worktree row opens that worktree, matching what clicking its
    /// badge does. Returns `false` for every other selection so the key keeps
    /// falling through to whatever else handles it.
    pub(in crate::view) fn history_open_selected_worktree(
        &mut self,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(path) = self
            .active_repo()
            .and_then(|repo| repo.history_state.worktree_selection.clone())
        else {
            return false;
        };
        crate::app::open_repository_from_view(cx, window.window_handle().window_id(), path);
        true
    }

    pub(in crate::view) fn open_history_worktree_menu(
        &mut self,
        repo_id: RepoId,
        lifetime: u64,
        path: &std::path::Path,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(state) = self.store.snapshot() else {
            return false;
        };
        let Some((current_lifetime, branch)) = history_worktree_menu_target(&state, repo_id, path)
        else {
            return false;
        };
        if lifetime != current_lifetime {
            return false;
        }
        self.open_popover_at(
            PopoverKind::worktree(
                repo_id,
                WorktreePopoverKind::Menu {
                    path: path.to_path_buf(),
                    branch: branch.map(str::to_owned),
                },
            )
            .invoked_by(history_worktree_menu_invoker(repo_id, lifetime, path))
            .returning_focus_to(self.history_panel_focus_handle.clone()),
            anchor,
            window,
            cx,
        );
        true
    }

    fn open_review_history_menu(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let plan = if self.indexed.presentation.is_some() {
            self.indexed.plan.clone()
        } else {
            self.ensure_history_list_plan()
        };
        let Some(repo) = self.active_repo() else {
            return false;
        };
        let Some(bounds) = self.history_viewport_bounds() else {
            return false;
        };
        let repo_id = repo.id;
        let row_anchor = |list_ix: Option<usize>| {
            let y = list_ix
                .map(|list_ix| {
                    bounds.top()
                        + crate::view::rows::history_row_height(self.ui_scale())
                            * (list_ix + 1) as f32
                        - px(self.history_scroll_position() as f32)
                })
                .unwrap_or(bounds.center().y)
                .max(bounds.top())
                .min(bounds.bottom());
            point(bounds.left() + self.ui_scale().px(24.0), y)
        };
        let selection =
            self.history_navigation_selection(repo, plan.show_working_tree_summary_row());
        if let Some(HistoryPrimarySelection::Worktree(path)) = selection.as_ref() {
            let anchor = row_anchor(super::worktree_row_list_ix(&plan, Some(repo), path));
            return self.open_history_worktree_menu(
                repo_id,
                repo.lifetime(),
                path,
                anchor,
                window,
                cx,
            );
        }
        let Some(HistoryPrimarySelection::Commit(commit_id)) = selection else {
            return false;
        };
        let anchor = row_anchor(
            self.history_selected_list_index_cache
                .as_ref()
                .filter(|cache| {
                    cache.repo_id == repo_id && cache.selected_commit.as_ref() == Some(&commit_id)
                })
                .map(|cache| cache.list_ix),
        );
        let invoker: SharedString =
            format!("history_commit_menu_{}_{}", repo_id.0, commit_id.as_ref()).into();
        self.open_popover_at(
            PopoverKind::CommitMenu {
                repo_id,
                commit_id,
                refs: CommitMenuRefs::All,
            }
            .invoked_by(invoker)
            .returning_focus_to(self.history_panel_focus_handle.clone()),
            anchor,
            window,
            cx,
        );
        true
    }

    pub(in crate::view) fn history_select_adjacent_commit(
        &mut self,
        direction: i8,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.history_select_by_rows(direction, 1, false, cx)
    }

    /// Move along the first-parent path of the selected commit. Worktree rows
    /// have no branch position for this shortcut.
    pub(super) fn history_select_on_branch(
        &mut self,
        direction: i8,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        use super::branch_navigation::{indexed_branch_neighbor, paged_branch_neighbor};

        let Some(repo_id) = self.active_repo_id() else {
            return false;
        };
        self.cancel_history_find_navigation();
        let indexed = self
            .indexed
            .presentation
            .as_ref()
            .is_some_and(|shown| shown.key.repo_id == repo_id);
        let plan = if indexed {
            self.indexed.plan.clone()
        } else {
            self.ensure_history_list_plan()
        };
        let Some(super::HistoryPrimarySelection::Commit(current)) =
            self.active_repo().and_then(|repo| {
                self.history_navigation_selection(repo, plan.show_working_tree_summary_row())
            })
        else {
            return true;
        };

        let trail_matches =
            |trail: &super::BranchNavigation| trail.repo_id == repo_id && trail.current == current;
        let preferred = self
            .branch_navigation
            .as_ref()
            .filter(|trail| trail_matches(trail))
            .and_then(|trail| trail.newer.last());
        let target = if let Some(shown) = self
            .indexed
            .presentation
            .as_ref()
            .filter(|shown| shown.key.repo_id == repo_id)
        {
            let projection = &shown.graph.projection;
            indexed_branch_neighbor(
                projection,
                &shown.graph.branch_children,
                &current,
                direction,
                preferred,
            )
            .and_then(|row| Some((row, projection.commit_id(row)?)))
        } else {
            self.history_cache
                .as_ref()
                .filter(|cache| cache.base.request.repo_id == repo_id)
                .and_then(|cache| {
                    let visible = &cache.base.visible_indices;
                    let commits = &cache.page.commits;
                    let row = paged_branch_neighbor(
                        commits,
                        visible,
                        &cache.base.visible_ix_by_commit,
                        &current,
                        direction,
                        preferred,
                    )?;
                    Some((row, commits.get(visible.get(row)?)?.id.clone()))
                })
        };
        let Some((row, next)) = target else {
            return true;
        };

        let mut newer = self
            .branch_navigation
            .take()
            .filter(trail_matches)
            .map_or_else(Vec::new, |trail| trail.newer);
        self.cancel_history_scroll_reveal();
        let selected = if indexed {
            self.select_indexed_commit_row(repo_id, row, false, cx)
        } else {
            self.select_paged_commit_row(repo_id, &plan, row, cx)
        };
        if selected {
            if direction.is_positive() {
                newer.push(current);
            } else if newer.last() == Some(&next) {
                newer.pop();
            } else {
                newer.clear();
            }
            self.branch_navigation = (!newer.is_empty()).then_some(super::BranchNavigation {
                repo_id,
                current: next,
                newer,
            });
        }
        true
    }

    pub(in crate::view) fn history_select_page(
        &mut self,
        direction: i8,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let rows = self.history_page_rows();
        self.history_select_by_rows(direction, rows, true, cx)
    }

    pub(in crate::view) fn history_select_edge(
        &mut self,
        direction: i8,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.history_select_by_rows(direction, usize::MAX, true, cx)
    }

    pub(super) fn history_page_rows(&self) -> usize {
        let interaction = self.scroll_interaction.borrow();
        let metrics = if self.indexed.presentation.is_some() {
            interaction
                .logical
                .as_ref()
                .map(|logical| (logical.viewport, logical.height))
        } else {
            self.history_scroll.0.borrow().last_item_size.map(|size| {
                (
                    f64::from(f32::from(size.item.height)),
                    interaction.row_height(crate::view::rows::history_row_height(self.ui_scale())),
                )
            })
        };
        metrics
            .filter(|(viewport, height)| {
                viewport.is_finite() && height.is_finite() && *height > 0.0
            })
            .map_or(1, |(viewport, height)| {
                (viewport / height).floor().max(1.0) as usize
            })
    }

    fn history_select_by_rows(
        &mut self,
        direction: i8,
        rows: usize,
        paging: bool,
        _cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.cancel_history_find_navigation();
        if self.indexed.presentation.is_some() {
            return self.select_indexed_by_rows(direction, rows, paging, _cx);
        }
        let Some(repo_id) = self.active_repo_id() else {
            return false;
        };

        let plan = self.ensure_history_list_plan();
        let show_working_tree_summary_row = plan.show_working_tree_summary_row();
        let offset = usize::from(show_working_tree_summary_row);

        let (primary_selection, page, log_rev, stashes_rev, history_scope) =
            match self.active_repo() {
                Some(repo) => {
                    let Some(cache) = self
                        .history_cache
                        .as_ref()
                        .filter(|cache| cache.base.request.repo_id == repo.id)
                    else {
                        return false;
                    };
                    let page = Arc::clone(&cache.page);
                    (
                        self.history_navigation_selection(repo, show_working_tree_summary_row),
                        page,
                        cache.base.request.log_source as u64,
                        cache.base.request.stashes_rev,
                        cache.base.request.history_scope,
                    )
                }
                None => return false,
            };

        let cache = self
            .history_cache
            .as_ref()
            .filter(|cache| cache.base.request.repo_id == repo_id);
        let Some(cache) = cache else {
            return false;
        };

        let total_commits = cache.base.visible_indices.len();
        if total_commits == 0 {
            return false;
        }

        let list_len = plan.list_len(total_commits);

        let selected_commit = match &primary_selection {
            Some(super::HistoryPrimarySelection::Commit(commit_id)) => Some(commit_id),
            Some(
                super::HistoryPrimarySelection::WorkingTree
                | super::HistoryPrimarySelection::Worktree(_),
            )
            | None => None,
        };
        let selected_worktree = match &primary_selection {
            Some(super::HistoryPrimarySelection::Worktree(path)) => Some(path.clone()),
            Some(
                super::HistoryPrimarySelection::WorkingTree
                | super::HistoryPrimarySelection::Commit(_),
            )
            | None => None,
        };

        let current_list_ix = super::resolve_history_selected_list_index(
            &mut self.history_selected_list_index_cache,
            repo_id,
            log_rev,
            stashes_rev,
            history_scope,
            &plan,
            super::HistorySelectionRef {
                commit: selected_commit,
                worktree_selected: selected_worktree.is_some(),
            },
            &cache.base.visible_indices,
            &page.commits,
        );

        let current_list_ix = selected_worktree
            .as_deref()
            .and_then(|path| super::worktree_row_list_ix(&plan, self.active_repo(), path))
            .or(current_list_ix);

        // A selected worktree with nothing to anchor to -- it went clean, its
        // HEAD left the loaded page, or the scan has not answered yet -- leaves
        // no row to step from. The `None` arms below mean "nothing is selected"
        // and wrap to the far end of the list, which from a live selection reads
        // as the log teleporting rather than moving by one.
        if current_list_ix.is_none() && selected_worktree.is_some() {
            return false;
        }

        let next_list_ix = match (current_list_ix, direction.is_negative()) {
            (Some(current_list_ix), true) => current_list_ix.saturating_sub(rows),
            (Some(current_list_ix), false) => {
                current_list_ix.saturating_add(rows).min(list_len - 1)
            }
            // Home/End (`rows == usize::MAX`) go to the list edge, even with no selection.
            (None, true) if rows == usize::MAX => 0,
            (None, false) if rows == usize::MAX => list_len - 1,
            // A page key enters the list at its first row, as in indexed history.
            (None, _) if paging => offset,
            (None, true) => list_len.saturating_sub(1),
            (None, false) => offset,
        };

        if current_list_ix.is_some_and(|ix| ix == next_list_ix) {
            return true;
        }

        if let Some(HistoryListRow::WorktreeUncommitted { worktree_ix, .. }) =
            plan.row_at(next_list_ix)
        {
            let path = self
                .active_repo()
                .and_then(|repo| match &repo.worktree_dirty {
                    Loadable::Ready(dirty) => dirty.get(worktree_ix).map(|s| s.path.clone()),
                    _ => None,
                });
            let Some(path) = path else {
                return false;
            };
            let request_id = Some(self.note_history_selection(
                repo_id,
                super::HistoryPrimarySelection::Worktree(path.clone()),
            ));
            self.store.dispatch(Msg::SelectWorktreeUncommitted {
                request_id,
                repo_id,
                path,
            });
            self.dismiss_history_refs_hover(_cx);
            self.history_scroll
                .scroll_to_item_strict(next_list_ix, gpui::ScrollStrategy::Center);
            return true;
        }
        if show_working_tree_summary_row && next_list_ix == 0 {
            self.select_working_tree_summary_row(repo_id, _cx);
            super::set_history_selected_list_index_cache(
                &mut self.history_selected_list_index_cache,
                repo_id,
                log_rev,
                stashes_rev,
                history_scope,
                &plan,
                None,
                0,
            );
            return true;
        }

        let Some(HistoryListRow::Commit { visible_ix }) = plan.row_at(next_list_ix) else {
            return false;
        };
        self.select_paged_commit_row(repo_id, &plan, visible_ix, _cx)
    }

    /// Select the commit on a visible row of the paged list the way clicking
    /// it would, and scroll it to the middle of the list.
    pub(in crate::view) fn select_paged_commit_row(
        &mut self,
        repo_id: RepoId,
        plan: &HistoryListPlan,
        visible_ix: usize,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(cache) = self
            .history_cache
            .as_ref()
            .filter(|cache| cache.base.request.repo_id == repo_id)
        else {
            return false;
        };
        let Some(commit) = cache
            .base
            .visible_indices
            .get(visible_ix)
            .and_then(|commit_ix| cache.page.commits.get(commit_ix))
        else {
            return false;
        };
        let commit_id = commit.id.clone();
        let request = &cache.base.request;
        let (log_rev, stashes_rev, history_scope) = (
            request.log_source as u64,
            request.stashes_rev,
            request.history_scope,
        );
        let list_ix = plan.list_ix_for_visible(visible_ix);
        self.select_history_commit(
            repo_id,
            commit_id.clone(),
            gitcomet_state::msg::CommitSelectMode::Single,
            None,
        );
        super::set_history_selected_list_index_cache(
            &mut self.history_selected_list_index_cache,
            repo_id,
            log_rev,
            stashes_rev,
            history_scope,
            plan,
            Some(commit_id),
            list_ix,
        );
        self.dismiss_history_refs_hover(cx);
        self.history_scroll
            .scroll_to_item_strict(list_ix, gpui::ScrollStrategy::Center);
        true
    }

    pub(in crate::view) fn note_history_selection(
        &mut self,
        repo_id: RepoId,
        selection: super::HistoryPrimarySelection,
    ) -> u64 {
        let multi_selection = match &selection {
            super::HistoryPrimarySelection::Commit(id) => {
                gitcomet_state::model::CommitMultiSelection::default()
                    .select(
                        id.clone(),
                        gitcomet_state::msg::CommitSelectMode::Single,
                        None,
                        None,
                        0,
                    )
                    .0
            }
            _ => Default::default(),
        };
        self.note_history_selection_with_members(
            repo_id,
            selection,
            super::PendingHistoryMembers::Commits(multi_selection),
        )
    }

    fn note_history_selection_with_members(
        &mut self,
        repo_id: RepoId,
        selection: super::HistoryPrimarySelection,
        multi_selection: super::PendingHistoryMembers,
    ) -> u64 {
        static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request_id = NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.active_repo_id() == Some(repo_id) {
            self.branch_navigation = None;
            self.pending_history_selections
                .push_back(super::PendingHistorySelection {
                    request_id,
                    selection,
                    multi_selection,
                });
        }
        request_id
    }

    /// Dispatches the same modifier-aware selection for both row renderers.
    /// Prediction uses the reducer's rules, including the focus after a toggle.
    pub(in crate::view) fn select_history_commit(
        &mut self,
        repo_id: RepoId,
        commit_id: CommitId,
        mode: gitcomet_state::msg::CommitSelectMode,
        clicked_index: Option<usize>,
    ) {
        use gitcomet_state::msg::CommitSelectMode;
        let projection = self
            .indexed
            .presentation
            .as_ref()
            .filter(|shown| shown.key.repo_id == repo_id)
            .map(|shown| shown.graph.projection.clone());
        let Some(repo) = self.active_repo().filter(|repo| repo.id == repo_id) else {
            return;
        };
        let pending = self.pending_history_selections.back();
        let previous_anchor = pending.map_or(
            repo.history_state.multi_selection.anchor.as_ref(),
            |pending| pending.multi_selection.anchor(),
        );
        let clicked_index = if projection.is_some() {
            None
        } else {
            clicked_index
        };
        let visible_order = (mode == CommitSelectMode::Range && projection.is_none())
            .then(|| self.visible_commit_ids_for_repo(repo_id))
            .flatten();
        let (multi, focus) = if mode == CommitSelectMode::Range
            && let Some(projection) = projection.as_ref()
            && let Some(clicked) = projection.position(commit_id.as_ref())
        {
            let anchor = previous_anchor
                .and_then(|id| projection.position(id.as_ref()))
                .unwrap_or(clicked);
            let first = anchor.min(clicked);
            (
                super::PendingHistoryMembers::IndexedRange {
                    projection: projection.clone(),
                    rows: first..=anchor.max(clicked),
                    anchor: previous_anchor.cloned().or_else(|| Some(commit_id.clone())),
                    anchor_index: anchor - first,
                    log_rev: repo.history_state.log_rev,
                },
                Some(commit_id.clone()),
            )
        } else {
            let previous = if mode == CommitSelectMode::Single {
                Default::default()
            } else {
                pending.map_or_else(
                    || repo.history_state.multi_selection.clone(),
                    |pending| pending.multi_selection.materialize(),
                )
            };
            let (multi, focus) = previous.select(
                commit_id.clone(),
                mode,
                clicked_index,
                visible_order.clone(),
                repo.history_state.log_rev,
            );
            (super::PendingHistoryMembers::Commits(multi), focus)
        };
        let selection = focus
            .map(super::HistoryPrimarySelection::Commit)
            .unwrap_or(super::HistoryPrimarySelection::WorkingTree);
        let request_id = Some(self.note_history_selection_with_members(repo_id, selection, multi));
        if let Some(projection) = projection {
            self.store.dispatch(Msg::IndexedHistory(
                gitcomet_state::indexed_history::IndexedHistoryMsg::Select {
                    request_id,
                    repo_id,
                    commit_id,
                    mode,
                    projection,
                },
            ));
        } else if mode == CommitSelectMode::Single {
            self.store.dispatch(Msg::SelectCommit {
                request_id,
                repo_id,
                commit_id,
            });
        } else {
            self.store.dispatch(Msg::SelectCommitMulti {
                request_id,
                repo_id,
                commit_id,
                mode,
                clicked_index,
                visible_order,
            });
        }
    }

    pub(super) fn history_navigation_selection(
        &self,
        repo: &RepoState,
        show_working_tree: bool,
    ) -> Option<super::HistoryPrimarySelection> {
        match self.pending_history_selections.back() {
            Some(pending) => match &pending.selection {
                super::HistoryPrimarySelection::WorkingTree if !show_working_tree => repo
                    .head_commit_id()
                    .map(super::HistoryPrimarySelection::Commit),
                selection => Some(selection.clone()),
            },
            None => super::history_primary_selection(repo, show_working_tree),
        }
    }

    /// HEAD can be well below the newest row when other branches have moved.
    pub(super) fn jump_to_head(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some((repo_id, head)) = self
            .active_repo()
            .and_then(|repo| Some((repo.id, repo.head_commit_id()?)))
        else {
            return false;
        };
        self.reveal_graph_commit(repo_id, head, window, cx);
        true
    }

    pub(super) fn reveal_graph_commit(
        &mut self,
        repo_id: RepoId,
        commit_id: CommitId,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.cancel_history_find_navigation();
        self.cancel_history_scroll_reveal();
        self.branch_navigation = None;
        window.focus(&self.history_panel_focus_handle, cx);
        self.store.dispatch(Msg::RevealCommit {
            repo_id,
            reference: commit_id.clone(),
        });
        self.request_reveal_commit(
            repo_id,
            commit_id,
            Some(gitcomet_core::domain::LogScope::AllBranches),
            cx,
        );
    }

    fn history_column_headers(&mut self, cx: &mut gpui::Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let scaled_px = ui_scale::scaler(self.ui_scale_percent);
        let ui_scale =
            ui_scale::UiScale::from_percent(self.ui_scale_percent).with_appearance(theme.metrics);
        let icon_muted = with_alpha(
            theme.colors.accent.foreground,
            if theme.is_dark { 0.72 } else { 0.82 },
        );
        let (show_graph, show_author, show_date, show_sha) = self.history_visible_columns();
        let inline_refs = self.history_branch_names == HistoryBranchNamesMode::Inline;
        let col_branch = self.history_ref_column_width();
        let compact_scope = inline_refs && show_graph;
        let scope_label_visible = !compact_scope || self.history_col_graph >= scaled_px(60.0);
        let col_author = self.history_col_author;
        let col_date = self.history_col_date;
        let col_sha = self.history_col_sha;
        let handle_w = scaled_px(HISTORY_COL_HANDLE_PX);
        let handle_half = scaled_px(HISTORY_COL_HANDLE_PX / 2.0);
        let cell_pad = handle_half;
        let history_mode = self
            .active_repo()
            .map(|r| r.history_state.history_scope)
            .unwrap_or_default();
        let history_mode_label =
            crate::view::history_mode::localized_history_mode_label(history_mode, cx);
        let language = Language::current(cx);
        // A focused walk shows one ref's commits and nothing else, which is
        // drastic enough that the header has to say so rather than leave the
        // mode name explaining a graph it no longer describes.
        let history_focus_label: Option<String> = self
            .active_repo()
            .and_then(|repo| crate::view::history_focus::history_focus_label(repo, language));
        let scope_label: SharedString = match (language, history_focus_label.as_deref()) {
            (Language::English, Some(focused_on)) => format!("Focus: {focused_on}").into(),
            (Language::TraditionalChinese, Some(focused_on)) => {
                format!("聚焦：{focused_on}").into()
            }
            (_, None) => history_mode_label.into(),
        };
        let scope_tooltip: SharedString = match (language, history_focus_label.as_deref()) {
            (Language::English, Some(focused_on)) => {
                format!("Focused on {focused_on} · History mode: {history_mode_label}")
            }
            (Language::TraditionalChinese, Some(focused_on)) => {
                format!("聚焦於 {focused_on} · 歷史顯示模式：{history_mode_label}")
            }
            (Language::English, None) => format!("History mode: {history_mode_label}"),
            (Language::TraditionalChinese, None) => format!("歷史顯示模式：{history_mode_label}"),
        }
        .into();
        let scope_repo_id = self.active_repo_id();
        let index_error = self
            .active_repo()
            .is_some_and(|repo| repo.history_state.indexed.error.is_some());
        let author_filter_active = self
            .active_repo()
            .is_some_and(|r| r.history_state.history_author_filter.is_some());
        let message_content_width =
            self.history_message_content_width((show_graph, show_author, show_date, show_sha));
        let filter_toolbar = !show_author
            && author_filter_active
            && message_content_width < super::history_message_min_width(self.ui_scale_percent);
        let index_loading = self.loading.status_visible(cx.background_executor().now());
        let compact_author_status =
            !show_author && author_filter_active && (index_error || index_loading);
        let message_label: Option<SharedString> = if index_error {
            Some(
                text(
                    cx,
                    "Full history unavailable · retry",
                    "無法載入完整歷史 · 重試",
                )
                .into(),
            )
        } else if index_loading {
            Some(
                self.active_repo()
                    .filter(|repo| repo.history_state.indexed.loading)
                    .and_then(|repo| repo.history_state.indexed.progress.as_ref())
                    .map(|progress| match language {
                        Language::English => {
                            format!("Loading history · {} commits found", progress.matched)
                        }
                        Language::TraditionalChinese => {
                            format!("正在載入歷史 · 已找到 {} 筆提交", progress.matched)
                        }
                    })
                    .unwrap_or_else(|| text(cx, "Loading history…", "正在載入歷史…").to_owned())
                    .into(),
            )
        } else {
            self.indexed.presentation.as_ref().map(|shown| {
                let count = shown.graph.projection.len();
                match language {
                    Language::English if count == 1 => "1 commit".to_owned(),
                    Language::English => format!("{count} commits"),
                    Language::TraditionalChinese => format!("{count} 筆提交"),
                }
                .into()
            })
        };

        let scope_invoker: SharedString = "history_mode_header".into();
        let scope_anchor_bounds: Rc<RefCell<Option<Bounds<Pixels>>>> = Rc::new(RefCell::new(None));
        let scope_anchor_bounds_for_prepaint = Rc::clone(&scope_anchor_bounds);
        let scope_anchor_bounds_for_click = Rc::clone(&scope_anchor_bounds);
        let scope_active = self
            .active_context_menu_invoker
            .as_ref()
            .is_some_and(|id| id.as_ref() == scope_invoker.as_ref());
        let author_label: SharedString = self
            .active_repo()
            .and_then(|r| r.history_state.history_author_filter.clone())
            .map(|name| {
                if show_author {
                    name
                } else {
                    match language {
                        Language::English => format!("Author: {name}"),
                        Language::TraditionalChinese => format!("作者：{name}"),
                    }
                }
            })
            .unwrap_or_else(|| text(cx, "Author", "作者").to_owned())
            .into();
        let author_invoker: SharedString = "history_author_filter_header".into();
        let author_anchor_bounds: Rc<RefCell<Option<Bounds<Pixels>>>> = Rc::new(RefCell::new(None));
        let author_anchor_bounds_for_prepaint = Rc::clone(&author_anchor_bounds);
        let author_anchor_bounds_for_click = Rc::clone(&author_anchor_bounds);
        let author_active = self
            .active_context_menu_invoker
            .as_ref()
            .is_some_and(|id| id.as_ref() == author_invoker.as_ref());
        let header_chip = InteractionStyle::header(theme).dim_when_disabled(true);
        let scope_chip_state = InteractionState::default()
            .open(scope_active)
            .disabled(scope_repo_id.is_none());
        let author_chip_state = InteractionState::default()
            .open(author_active)
            .disabled(scope_repo_id.is_none());
        let author_tooltip: SharedString = self
            .active_repo()
            .and_then(|r| r.history_state.history_author_filter.clone())
            .map(|name| match language {
                Language::English => format!("Author filter: {name}"),
                Language::TraditionalChinese => format!("作者篩選：{name}"),
            })
            .unwrap_or_else(|| text(cx, "Filter history by author", "依作者篩選歷史").to_owned())
            .into();

        // One control moves between columns, retaining its anchor, focus and menu.
        let mut author_control = Some(
            div()
                .when(!show_author, |chip| {
                    chip.debug_selector(move || {
                        if filter_toolbar {
                            "history_author_filter_toolbar_control"
                        } else {
                            "history_author_filter_message_header"
                        }
                        .to_string()
                    })
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .max_w(scaled_px(160.0))
                    .overflow_hidden()
                })
                .on_children_prepainted(move |children_bounds, _w, _cx| {
                    if let Some(bounds) = children_bounds.first() {
                        *author_anchor_bounds_for_prepaint.borrow_mut() = Some(*bounds);
                    }
                })
                .child(
                    div()
                        .id("history_author_filter_header")
                        .when(!show_author, |chip| chip.w_full().min_w(px(0.0)))
                        .debug_selector(|| "history_author_filter_header".to_string())
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .h(ui_scale.row_height(
                            HISTORY_HEADER_CHIP_HEIGHT_PX,
                            HISTORY_HEADER_CHIP_COMFORTABLE_HEIGHT_PX,
                        ))
                        .line_height(scaled_px(HISTORY_HEADER_CHIP_HEIGHT_PX))
                        .rounded(px(theme.radii.row))
                        .tab_index(0)
                        .control_interaction(header_chip.clone(), author_chip_state)
                        .child(
                            div()
                                .min_w(px(0.0))
                                .line_clamp(1)
                                .whitespace_nowrap()
                                .when(!show_author, |label| label.flex_1().text_ellipsis())
                                .when(author_filter_active, |d| {
                                    d.text_color(
                                        header_chip.color(
                                            theme.colors.accent.foreground,
                                            author_chip_state,
                                        ),
                                    )
                                })
                                .when(!author_filter_active, |d| {
                                    d.text_color(header_chip.color(
                                        theme.colors.foreground.secondary,
                                        author_chip_state,
                                    ))
                                })
                                .child(author_label.clone()),
                        )
                        .child(svg_icon(
                            "icons/chevron_down.svg",
                            header_chip.color(icon_muted, author_chip_state),
                            scaled_px(12.0),
                        ))
                        .when_some(scope_repo_id, |this, repo_id| {
                            let author_invoker = author_invoker.clone();
                            let author_anchor_bounds_for_click =
                                Rc::clone(&author_anchor_bounds_for_click);
                            this.on_activate(
                                false,
                                controls::ControlActivation::Action,
                                cx.listener(move |this, e: &ClickEvent, window, cx| {
                                    let request = (PopoverKind::HistoryAuthorFilter { repo_id })
                                        .invoked_by(author_invoker.clone());
                                    if let Some(bounds) = *author_anchor_bounds_for_click.borrow() {
                                        this.open_popover_for_bounds(request, bounds, window, cx);
                                    } else {
                                        this.open_popover_at(request, e.position(), window, cx);
                                    }
                                }),
                            )
                        })
                        .gitcomet_tooltip(theme, author_tooltip),
                ),
        );

        let mut status_control = message_label.map(|label| {
            let displayed_label = if compact_author_status {
                if index_error {
                    text(cx, "Retry history", "重試歷史").into()
                } else {
                    text(cx, "Loading…", "載入中…").into()
                }
            } else {
                label.clone()
            };
            div()
                .id("history_index_status")
                .when(compact_author_status, |status| {
                    status.flex_none().gitcomet_tooltip(theme, label)
                })
                .when(!compact_author_status, |status| status.flex_1())
                .min_w(px(0.0))
                .line_clamp(1)
                .whitespace_nowrap()
                .font_weight(FontWeight::NORMAL)
                .debug_selector(|| "history_index_status".to_string())
                .child(format!(" · {displayed_label}"))
                .when(index_error, |status| {
                    status
                        .control_interaction(
                            components::InteractionStyle::link(theme),
                            components::InteractionState::default(),
                        )
                        .on_activate(
                            false,
                            components::ControlActivation::Action,
                            cx.listener(move |this, _, _, _| {
                                if let Some(repo_id) = scope_repo_id {
                                    this.store.dispatch(Msg::IndexedHistory(
                                        gitcomet_state::indexed_history::IndexedHistoryMsg::Retry {
                                            repo_id,
                                        },
                                    ));
                                }
                            }),
                        )
                })
        });

        let ui_scale_percent = self.ui_scale_percent;
        let active_col_resize = self.history_col_resize;
        let resize_handle = |id: &'static str, handle: HistoryColResizeHandle| {
            let dragging = active_col_resize.is_some_and(|state| state.handle == handle);
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .group(id)
                .absolute()
                .w(handle_w)
                .top_0()
                .bottom_0()
                .cursor(CursorStyle::ResizeLeftRight)
                .child(components::resize_grip(
                    theme,
                    ui_scale_percent,
                    id,
                    components::ResizeGripAxis::Vertical,
                    dragging,
                    Some(theme.colors.stroke.subtle),
                ))
                .on_resize_drag(handle)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _w, cx| {
                        cx.stop_propagation();
                        crate::press_gesture::claim_press(cx);
                        crate::text_selection_owner::preserve(cx);
                        // A double-click on the branch handle hands the width
                        // back to the names it shows.
                        if handle == HistoryColResizeHandle::Branch && e.click_count == 2 {
                            this.reset_history_ref_column_to_auto();
                            this.history_col_resize = None;
                            cx.notify();
                            return;
                        }
                        let available_width = this.history_content_width;
                        let drag_layout = super::HistoryColumnDragLayout {
                            show_graph: this.history_show_graph,
                            show_author: this.history_show_author,
                            show_date: this.history_show_date,
                            show_sha: this.history_show_sha,
                            branch_w: this.history_ref_column_width(),
                            graph_w: this.history_col_graph,
                            author_w: this.history_col_author,
                            date_w: this.history_col_date,
                            sha_w: this.history_col_sha,
                        };
                        this.history_col_resize = Some(super::history_column_resize_state(
                            handle,
                            e.position.x,
                            available_width,
                            drag_layout,
                            this.ui_scale(),
                        ));
                        cx.notify();
                    }),
                )
                .on_drag_move(cx.listener(
                    move |this, e: &gpui::DragMoveEvent<HistoryColResizeHandle>, _w, cx| {
                        let Some(mut state) = this.history_col_resize else {
                            return;
                        };
                        if state.handle != *e.drag(cx) {
                            return;
                        }

                        let available_width = this.history_content_width;
                        let next = super::history_column_drag_clamped_width_for_state(
                            &mut state,
                            e.event.position.x,
                            available_width,
                            this.ui_scale_percent,
                        );
                        // A drag of the branch handle takes the width over from
                        // the fit; the drag started from the fitted width.
                        if state.handle == HistoryColResizeHandle::Branch
                            && !this.history_col_branch_manual
                        {
                            this.history_col_branch_manual = true;
                            this.history_col_branch = state.start_width;
                        }
                        let width = this.history_column_width_mut(state.handle);
                        let changed = *width != next;
                        if changed {
                            *width = next;
                            this.sync_history_column_design_widths_from_pixels();
                        }
                        this.history_col_resize = Some(state);
                        if changed {
                            cx.notify();
                        }
                    },
                ))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| {
                        this.history_col_resize = None;
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| {
                        this.history_col_resize = None;
                        cx.notify();
                    }),
                )
        };

        let scope_control = div()
            .min_w(px(0.0))
            .max_w_full()
            .when(compact_scope, |d| d.w_full())
            .on_children_prepainted(move |children_bounds, _w, _cx| {
                if let Some(bounds) = children_bounds.first() {
                    *scope_anchor_bounds_for_prepaint.borrow_mut() = Some(*bounds);
                }
            })
            .child(
                div()
                    .id("history_mode_header")
                    .debug_selector(|| "history_mode_header".to_string())
                    .flex()
                    .min_w(px(0.0))
                    .max_w_full()
                    .when(compact_scope, |d| d.w_full())
                    .items_center()
                    .when(scope_label_visible, |d| d.gap_1())
                    .px_1()
                    .h(ui_scale.row_height(
                        HISTORY_HEADER_CHIP_HEIGHT_PX,
                        HISTORY_HEADER_CHIP_COMFORTABLE_HEIGHT_PX,
                    ))
                    .line_height(scaled_px(HISTORY_HEADER_CHIP_HEIGHT_PX))
                    .rounded(px(theme.radii.row))
                    .text_color(
                        header_chip.color(theme.colors.foreground.secondary, scope_chip_state),
                    )
                    .tab_index(0)
                    .control_interaction(header_chip.clone(), scope_chip_state)
                    .when(scope_label_visible, |d| {
                        d.child(
                            div()
                                .min_w(px(0.0))
                                .line_clamp(1)
                                .whitespace_nowrap()
                                .child(scope_label.clone()),
                        )
                    })
                    .child(svg_icon(
                        "icons/chevron_down.svg",
                        header_chip.color(icon_muted, scope_chip_state),
                        scaled_px(12.0),
                    ))
                    .when_some(scope_repo_id, |this, repo_id| {
                        let scope_invoker = scope_invoker.clone();
                        let scope_anchor_bounds_for_click =
                            Rc::clone(&scope_anchor_bounds_for_click);
                        this.on_activate(
                            false,
                            controls::ControlActivation::Action,
                            cx.listener(move |this, e: &ClickEvent, window, cx| {
                                let request = (PopoverKind::HistoryBranchFilter { repo_id })
                                    .invoked_by(scope_invoker.clone());
                                if let Some(bounds) = *scope_anchor_bounds_for_click.borrow() {
                                    this.open_popover_for_bounds(request, bounds, window, cx);
                                } else {
                                    this.open_popover_at(request, e.position(), window, cx);
                                }
                            }),
                        )
                    })
                    .gitcomet_tooltip(theme, scope_tooltip),
            );
        let (ref_control, graph_control, message_control) = if !inline_refs {
            (Some(scope_control), None, None)
        } else if show_graph {
            (None, Some(scope_control), None)
        } else {
            (None, None, Some(scope_control))
        };

        let mut header = div()
            .relative()
            .flex()
            .h(ui_scale.row_height(
                HISTORY_HEADER_HEIGHT_PX,
                HISTORY_HEADER_COMFORTABLE_HEIGHT_PX,
            ))
            .w_full()
            .items_center()
            .px_2()
            .text_size(theme.ui_text(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.colors.foreground.secondary)
            .when_some(ref_control, |header, control| {
                header.child(
                    div()
                        .debug_selector(|| "history_ref_header_cell".to_string())
                        .w(col_branch)
                        .flex_none()
                        .flex()
                        .items_center()
                        .min_w(px(0.0))
                        .px(cell_pad)
                        .overflow_hidden()
                        .child(control),
                )
            })
            .when(show_graph, |header| {
                // The graph column explains itself; a header label only adds noise.
                header.child(
                    div()
                        .debug_selector(|| "history_graph_header_cell".to_string())
                        .w(self.history_col_graph)
                        .flex_none()
                        .px(cell_pad)
                        .overflow_hidden()
                        .children(graph_control),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .px(cell_pad)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .debug_selector(|| "history_message_header_cell".to_string())
                    .when_some(message_control, |cell, control| {
                        cell.items_center().gap_2().child(control)
                    })
                    .items_center()
                    .child(div().flex_none().child(text(cx, "MESSAGE", "提交訊息")))
                    .when(!filter_toolbar, |cell| cell.children(status_control.take()))
                    .when(
                        !show_author && author_filter_active && !filter_toolbar,
                        |cell| cell.items_center().gap_2().children(author_control.take()),
                    ),
            )
            .when(show_author, |header| {
                header.child(
                    div()
                        .debug_selector(|| "history_author_header_cell".to_string())
                        .w(col_author)
                        .flex_none()
                        .flex()
                        .items_center()
                        // Clear the column resize handle straddling the left
                        // boundary so the label never sits under it.
                        .pl(handle_half + cell_pad)
                        .pr(cell_pad)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .children(author_control.take()),
                )
            });

        if show_date {
            header = header.child(
                div()
                    .w(col_date)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(cell_pad)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(text(cx, "DATE", "日期")),
            );
        }

        if show_sha {
            header = header.child(
                div()
                    .w(col_sha)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(cell_pad)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child("SHA"),
            );
        }

        // Absolute insets resolve against the header's padding box, while the
        // cells start one `.px_2()` (0.5 rem = 8 design px) further in — the
        // same inset the row canvas applies. Without this correction every
        // handle renders 8px off its column boundary (the author handle's
        // hairline used to touch the AUTHOR label).
        let cell_edge_pad = scaled_px(8.0);

        let mut header_with_handles = header.when(!inline_refs, |header| {
            header.child(
                resize_handle("history_col_resize_branch", HistoryColResizeHandle::Branch)
                    .left((cell_edge_pad + col_branch - handle_half).max(px(0.0))),
            )
        });

        if show_graph {
            header_with_handles = header_with_handles.child(
                resize_handle("history_col_resize_graph", HistoryColResizeHandle::Graph).left(
                    (cell_edge_pad + col_branch + self.history_col_graph - handle_half)
                        .max(px(0.0)),
                ),
            );
        }

        if show_author {
            let right_fixed = col_author
                + if show_date { col_date } else { px(0.0) }
                + if show_sha { col_sha } else { px(0.0) };
            header_with_handles = header_with_handles.child(
                resize_handle("history_col_resize_author", HistoryColResizeHandle::Author)
                    .right((cell_edge_pad + right_fixed - handle_half).max(px(0.0))),
            );
        }

        if show_date {
            let right_fixed = col_date + if show_sha { col_sha } else { px(0.0) };
            header_with_handles = header_with_handles.child(
                resize_handle("history_col_resize_date", HistoryColResizeHandle::Date)
                    .right((cell_edge_pad + right_fixed - handle_half).max(px(0.0))),
            );
        }

        if show_sha {
            header_with_handles = header_with_handles.child(
                resize_handle("history_col_resize_sha", HistoryColResizeHandle::Sha)
                    .right((cell_edge_pad + col_sha - handle_half).max(px(0.0))),
            );
        }

        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .child(header_with_handles)
            .when(filter_toolbar, |header| {
                header.child(
                    div()
                        .debug_selector(|| "history_filter_toolbar".to_string())
                        .flex()
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(ui_scale.row_height(
                            HISTORY_HEADER_HEIGHT_PX,
                            HISTORY_HEADER_COMFORTABLE_HEIGHT_PX,
                        ))
                        .overflow_hidden()
                        .text_size(theme.ui_text(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.colors.foreground.secondary)
                        .children(status_control.take())
                        .children(author_control.take()),
                )
            })
    }
}
