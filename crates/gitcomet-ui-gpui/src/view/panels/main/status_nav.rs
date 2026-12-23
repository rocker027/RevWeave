use super::*;
use crate::view::status_position_cache::{OrderSnapshot, PositionQuery, StatusLocation};
use gitcomet_state::store::ReviewFile;

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::view) struct StatusFooterWork {
    pub(in crate::view) section_resolutions: u64,
    pub(in crate::view) position_lookups: u64,
    pub(in crate::view) projection_builds: u64,
    pub(in crate::view) plan_builds: u64,
    pub(in crate::view) order_materializations: u64,
}

#[cfg(test)]
thread_local! {
    static STATUS_FOOTER_WORK: std::cell::Cell<StatusFooterWork> = Default::default();
}

impl DetailsPaneView {
    #[cfg(test)]
    pub(in crate::view) fn record_status_footer_work(update: impl FnOnce(&mut StatusFooterWork)) {
        STATUS_FOOTER_WORK.with(|work| {
            let mut next = work.get();
            update(&mut next);
            work.set(next);
        });
    }

    #[cfg(test)]
    pub(in crate::view) fn take_status_footer_work() -> StatusFooterWork {
        STATUS_FOOTER_WORK.with(|work| work.replace(StatusFooterWork::default()))
    }

    pub(in crate::view) fn status_order_snapshot(
        &self,
        repo: &RepoState,
        section: StatusSection,
    ) -> Option<OrderSnapshot> {
        Some(OrderSnapshot {
            projection: self.status_section_order(repo, section)?,
            plan: self.status_file_plan(repo, section),
        })
    }

    /// The panes observe snapshots independently. Neither a cached position
    /// nor the fallback order can be applied to a different source.
    pub(in crate::view) fn matching_status_repo(
        &self,
        renderer_repo: &RepoState,
        area: DiffArea,
    ) -> Option<&RepoState> {
        let repo = self.active_repo().filter(|repo| {
            repo.id == renderer_repo.id && repo.lifetime() == renderer_repo.lifetime()
        })?;
        let same_source = match (
            repo.status_source_for_area(area),
            renderer_repo.status_source_for_area(area),
        ) {
            (Some(displayed), Some(rendered)) => Arc::ptr_eq(displayed, rendered),
            (None, None) => true,
            _ => false,
        };
        same_source.then_some(repo)
    }

    /// Resolve the footer from the same source and plan as the status rows.
    /// Unchanged renders compare retained identities before locating the file's
    /// section or materializing its drawn order.
    pub(in crate::view) fn status_footer_position(
        &self,
        renderer_repo: &RepoState,
        path: &std::path::Path,
        area: DiffArea,
        view: ChangeTrackingView,
    ) -> Option<Option<StatusLocation>> {
        let repo = self.matching_status_repo(renderer_repo, area)?;
        let source = repo.status_source_for_area(area);
        Some(self.status_footer_position.borrow_mut().lookup(
            PositionQuery {
                repo: repo.id.0,
                source,
                path,
                area,
                view,
            },
            |section| self.status_order_snapshot(repo, section),
            || status_navigation_section(repo, path, area, view),
            |order| {
                #[cfg(test)]
                Self::record_status_footer_work(|work| work.position_lookups += 1);
                order.position(source?, path)
            },
        ))
    }
}

#[derive(Debug)]
pub(super) struct StatusNavigationContext<'a> {
    section: StatusSection,
    entries: StatusSectionEntries<'a>,
    current_ix: usize,
    /// False once the open file left the list; `current_ix` is then 0.
    open_file_listed: bool,
}

/// The index `delta` rows from `current`, clamped to the list. `None` when the
/// step does not move.
fn step_ix(current: usize, len: usize, delta: isize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let target = current.saturating_add_signed(delta).min(last);
    (delta != 0 && target != current).then_some(target)
}

impl<'a> StatusNavigationContext<'a> {
    pub(super) fn prev_ix(&self) -> Option<usize> {
        self.current_ix.checked_sub(1)
    }

    pub(super) fn next_ix(&self) -> Option<usize> {
        let next = self.current_ix + 1;
        self.entries.get(next).map(|_| next)
    }

    fn adjacent_ix(&self, delta: isize) -> Option<usize> {
        match delta {
            1 => self.next_ix(),
            // The current entry and everything before it were visited by
            // position(). For longer forward jumps, respect the first invalid
            // index just like the iterator that feeds the footer.
            2.. => step_ix(self.current_ix, self.entries.iter().count(), delta),
            _ => step_ix(self.current_ix, self.entries.len(), delta),
        }
    }

    pub(super) fn section(&self) -> StatusSection {
        self.section
    }

    pub(super) fn next_or_prev_path(&self) -> Option<std::path::PathBuf> {
        self.next_ix()
            .or_else(|| self.prev_ix())
            .and_then(|ix| self.entries.get(ix).map(|entry| entry.path.clone()))
    }
}

/// Which section a working-tree diff target belongs to. Shared so the order
/// looked up for navigation is the order navigation then walks.
pub(in crate::view) fn status_navigation_section(
    repo: &RepoState,
    path: &std::path::Path,
    area: DiffArea,
    change_tracking_view: ChangeTrackingView,
) -> Option<StatusSection> {
    #[cfg(test)]
    DetailsPaneView::record_status_footer_work(|work| work.section_resolutions += 1);
    Some(match area {
        DiffArea::Staged => StatusSection::Staged,
        DiffArea::Unstaged => match change_tracking_view {
            ChangeTrackingView::Combined => StatusSection::CombinedUnstaged,
            ChangeTrackingView::SplitUntracked => {
                let entry = crate::view::status_position_cache::status_entry_for_path(
                    repo,
                    DiffArea::Unstaged,
                    path,
                )?;
                if entry.kind == gitcomet_core::domain::FileStatusKind::Untracked {
                    StatusSection::Untracked
                } else {
                    StatusSection::Unstaged
                }
            }
        },
    })
}

/// The section F1/F4 step through: the open file's, or once its last change
/// was staged or discarded and it left the list, the list it was in. The
/// split view cannot tell which that was, so tracked changes come first.
fn status_step_section(
    repo: &RepoState,
    path: &std::path::Path,
    area: DiffArea,
    change_tracking_view: ChangeTrackingView,
) -> Option<StatusSection> {
    status_navigation_section(repo, path, area, change_tracking_view).or_else(|| {
        [StatusSection::Unstaged, StatusSection::Untracked]
            .into_iter()
            .find(|section| {
                StatusSectionEntries::from_repo(repo, *section)
                    .is_some_and(|entries| entries.len() > 0)
            })
    })
}

/// Borrow the same files and share the same order as the displayed section.
/// A renderer without a list owner falls back to the source's order.
fn navigation_entries<'a>(
    repo: &'a RepoState,
    section: StatusSection,
    order: Option<&Arc<[usize]>>,
) -> Option<StatusSectionEntries<'a>> {
    match order {
        Some(order) => StatusSectionEntries::from_repo_with_order(repo, section, Arc::clone(order)),
        None => StatusSectionEntries::from_repo(repo, section),
    }
}

pub(super) fn status_navigation_context_for_repo<'a>(
    repo: &'a RepoState,
    diff_target: &DiffTarget,
    change_tracking_view: ChangeTrackingView,
    section_order: Option<&Arc<[usize]>>,
) -> Option<StatusNavigationContext<'a>> {
    let DiffTarget::WorkingTree { path, area, .. } = diff_target else {
        return None;
    };
    let section = status_navigation_section(repo, path.as_path(), *area, change_tracking_view)?;
    let entries = navigation_entries(repo, section, section_order)?;
    let current_ix = entries.iter().position(|entry| entry.path == *path)?;
    Some(StatusNavigationContext {
        section,
        entries,
        current_ix,
        open_file_listed: true,
    })
}

/// The list the open working-tree file was in, after its last change was
/// staged or discarded and it left the list. `None` while it is still listed
/// or the status is not loaded.
fn status_navigation_context_without_open_file<'a>(
    repo: &'a RepoState,
    diff_target: &DiffTarget,
    change_tracking_view: ChangeTrackingView,
    section_order: Option<&Arc<[usize]>>,
) -> Option<StatusNavigationContext<'a>> {
    let DiffTarget::WorkingTree { path, area, .. } = diff_target else {
        return None;
    };
    if repo.status_entry_for_path(*area, path).is_some() {
        return None;
    }
    let section = status_step_section(repo, path, *area, change_tracking_view)?;
    let entries = navigation_entries(repo, section, section_order)?;
    entries.get(0)?;
    Some(StatusNavigationContext {
        section,
        entries,
        current_ix: 0,
        open_file_listed: false,
    })
}

/// The open working-tree target's section, its place in the section's display
/// order and the section's length: the bar's "3 of 43 files" and its arrows.
/// Without a shared location, walk the section once without copying it.
pub(super) fn status_navigation_position(
    repo: &RepoState,
    diff_target: &DiffTarget,
    change_tracking_view: ChangeTrackingView,
    section_order: Option<&[usize]>,
) -> Option<(StatusSection, usize, usize)> {
    #[cfg(test)]
    DetailsPaneView::record_status_footer_work(|work| work.position_lookups += 1);
    let DiffTarget::WorkingTree { path, area, .. } = diff_target else {
        return None;
    };
    let section = status_navigation_section(repo, path.as_path(), *area, change_tracking_view)?;
    let mut len = 0usize;
    let mut current = None;
    let mut visit = |entry: &gitcomet_core::domain::FileStatus| {
        if current.is_none() && entry.path == *path {
            current = Some(len);
        }
        len += 1;
    };
    match section_order {
        Some(order) => {
            let entries = match section {
                StatusSection::Staged => repo.staged_status_entries()?,
                _ => repo.worktree_status_entries()?,
            };
            // Like the section iterator: an index past the end ends the list.
            order
                .iter()
                .map_while(|ix| entries.get(*ix))
                .for_each(&mut visit);
        }
        None => StatusSectionEntries::from_repo(repo, section)?
            .iter()
            .for_each(&mut visit),
    }
    let current = current?;
    Some((section, current, len))
}

/// Where the open file sits in the list it came from, for the bottom bar's
/// "3 of 43 files": its zero-based place, the list's length, and what the
/// list is, for the count's tooltip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::view) struct DiffFilePlace {
    pub(in crate::view) index: usize,
    pub(in crate::view) count: usize,
    pub(in crate::view) context: SharedString,
}

fn status_section_label(section: StatusSection) -> &'static str {
    match section {
        StatusSection::Staged => "Staged changes",
        StatusSection::Unstaged => "Unstaged changes",
        StatusSection::Untracked => "Untracked files",
        StatusSection::CombinedUnstaged => "Changes",
    }
}

/// `path`'s place among `files` as drawn, and how many are drawn.
/// `drawn_source_indices` is the list's display order; `None` means source
/// order.
fn file_position_in_list(
    files: &[gitcomet_core::domain::CommitFileChange],
    drawn_source_indices: Option<&[usize]>,
    path: &std::path::Path,
) -> Option<(usize, usize)> {
    match drawn_source_indices {
        Some(drawn) => drawn
            .iter()
            .position(|source_ix| files.get(*source_ix).is_some_and(|file| file.path == path))
            .map(|ix| (ix, drawn.len())),
        None => files
            .iter()
            .position(|file| file.path == path)
            .map(|ix| (ix, files.len())),
    }
}

/// The selected inline diff entry's place in the order drawn, and how many
/// are drawn; like [`adjacent_inline_diff_ix`].
fn inline_diff_file_position(
    selected_ix: usize,
    entries_len: usize,
    drawn_order: Option<&[usize]>,
) -> Option<(usize, usize)> {
    match drawn_order {
        Some(order) => order
            .iter()
            .position(|entry| *entry == selected_ix)
            .map(|ix| (ix, order.len())),
        None => (selected_ix < entries_len).then_some((selected_ix, entries_len)),
    }
}

/// Where `diff_target` sits in the list it came from, from the same data the
/// file arrows step through: the status section, the commit's files, or the
/// comparison's files. `None` when it came from no list.
pub(super) fn diff_file_position_for_repo(
    repo: &RepoState,
    diff_target: &DiffTarget,
    change_tracking_view: ChangeTrackingView,
    file_list_source_indices: Option<&[usize]>,
    status_section_order: Option<&[usize]>,
) -> Option<DiffFilePlace> {
    let (index, count, context): (usize, usize, SharedString) = match diff_target {
        DiffTarget::WorkingTree { .. } => {
            let (section, index, count) = status_navigation_position(
                repo,
                diff_target,
                change_tracking_view,
                status_section_order,
            )?;
            (index, count, status_section_label(section).into())
        }
        DiffTarget::Commit {
            commit_id, path, ..
        } => {
            let files = repo.history_state.listed_files(diff_target)?;
            let (index, count) = file_position_in_list(files, file_list_source_indices, path)?;
            let short: String = commit_id.0.chars().take(7).collect();
            (index, count, format!("Files in commit {short}").into())
        }
        DiffTarget::CommitRange {
            path: Some(path), ..
        } => {
            let files = repo.history_state.listed_files(diff_target)?;
            let (index, count) = file_position_in_list(files, file_list_source_indices, path)?;
            (index, count, "Files in comparison".into())
        }
        DiffTarget::CommitRange { path: None, .. } => return None,
    };
    Some(DiffFilePlace {
        index,
        count,
        context,
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum AdjacentDiffFileTarget {
    Range {
        target: DiffTarget,
        target_ix: usize,
    },
    WorkingTree {
        section: StatusSection,
        area: DiffArea,
        target_ix: usize,
        path: std::path::PathBuf,
        is_conflicted: bool,
    },
    Commit {
        commit_id: CommitId,
        target_ix: usize,
        path: std::path::PathBuf,
        old_path: Option<std::path::PathBuf>,
    },
}

impl AdjacentDiffFileTarget {
    fn working_tree(section: StatusSection, target_ix: usize, entry: &FileStatus) -> Self {
        let area = section.diff_area();
        Self::WorkingTree {
            section,
            area,
            target_ix,
            path: entry.path.clone(),
            is_conflicted: area == DiffArea::Unstaged && entry.kind == FileStatusKind::Conflicted,
        }
    }
}

/// The file `direction` steps to from `path` in a commit-diff file list, and
/// its position among the files as drawn. `drawn_source_indices` is the list's
/// display order; `None` means source order.
fn adjacent_file_in_list<'a>(
    files: &'a [gitcomet_core::domain::CommitFileChange],
    drawn_source_indices: Option<&[usize]>,
    path: &std::path::Path,
    delta: isize,
) -> Option<(usize, &'a gitcomet_core::domain::CommitFileChange)> {
    let (current_ix, len) = file_position_in_list(files, drawn_source_indices, path)?;
    let target_ix = step_ix(current_ix, len, delta)?;
    let source_ix = match drawn_source_indices {
        Some(drawn) => *drawn.get(target_ix)?,
        None => target_ix,
    };
    Some((target_ix, files.get(source_ix)?))
}

/// The entry an inline foreign diff should open when stepping `direction` from
/// `selected_ix`. Entries are in source order, so a sorted or tree-grouped list
/// passes `drawn_order` -- display position to entry index -- and navigation
/// follows the rows the user sees. An entry the list is not currently showing
/// has no neighbour, like the commit-file path above.
fn adjacent_inline_diff_ix(
    selected_ix: usize,
    entries_len: usize,
    drawn_order: Option<&[usize]>,
    delta: isize,
) -> Option<usize> {
    match drawn_order {
        Some(order) => {
            let display_ix = order.iter().position(|entry| *entry == selected_ix)?;
            order.get(step_ix(display_ix, order.len(), delta)?).copied()
        }
        None => step_ix(selected_ix, entries_len, delta),
    }
}

pub(super) fn adjacent_diff_file_target_for_repo(
    repo: &RepoState,
    diff_target: &DiffTarget,
    change_tracking_view: ChangeTrackingView,
    delta: isize,
    file_list_source_indices: Option<&[usize]>,
    status_section_order: Option<&Arc<[usize]>>,
) -> Option<AdjacentDiffFileTarget> {
    if delta == 0 {
        return None;
    }

    match diff_target {
        DiffTarget::WorkingTree { .. } => {
            let navigation = match status_navigation_context_for_repo(
                repo,
                diff_target,
                change_tracking_view,
                status_section_order,
            ) {
                Some(navigation) => navigation,
                None => status_navigation_context_without_open_file(
                    repo,
                    diff_target,
                    change_tracking_view,
                    status_section_order,
                )?,
            };
            let target_ix = if navigation.open_file_listed {
                navigation.adjacent_ix(delta)?
            } else if delta == isize::MAX {
                navigation.entries.iter().count().checked_sub(1)?
            } else {
                0
            };
            let entry = navigation.entries.get(target_ix)?;
            Some(AdjacentDiffFileTarget::working_tree(
                navigation.section,
                target_ix,
                entry,
            ))
        }
        DiffTarget::Commit {
            commit_id, path, ..
        } => {
            let files = repo.history_state.listed_files(diff_target)?;
            let (target_ix, file) =
                adjacent_file_in_list(files, file_list_source_indices, path, delta)?;

            Some(AdjacentDiffFileTarget::Commit {
                commit_id: commit_id.clone(),
                target_ix,
                path: file.path.clone(),
                old_path: file.old_path.clone(),
            })
        }
        DiffTarget::CommitRange {
            from_commit_id,
            to_commit_id,
            path: Some(path),
            ..
        } => {
            // The file list on screen must be this comparison's.
            let files = repo.history_state.listed_files(diff_target)?;
            let (target_ix, file) =
                adjacent_file_in_list(files, file_list_source_indices, path, delta)?;
            Some(AdjacentDiffFileTarget::Range {
                target: DiffTarget::commit_range(
                    from_commit_id.clone(),
                    to_commit_id.clone(),
                    None,
                )
                .for_change(file),
                target_ix,
            })
        }
        DiffTarget::CommitRange { path: None, .. } => None,
    }
}

/// Selected entry, entry count and drawn order of the open inline diff.
type InlineDiffFileState = (usize, usize, Option<std::sync::Arc<[usize]>>);

impl DiffRenderer {
    fn displayed_status_location(
        &self,
        view: ChangeTrackingView,
        cx: &App,
    ) -> Option<Option<StatusLocation>> {
        let repo = self.active_repo()?;
        self.status_location_for(
            repo,
            self.bound_diff_state(repo).diff_target.as_ref()?,
            view,
            cx,
        )
    }

    fn status_location_for(
        &self,
        repo: &RepoState,
        target: &DiffTarget,
        view: ChangeTrackingView,
        cx: &App,
    ) -> Option<Option<StatusLocation>> {
        let DiffTarget::WorkingTree { path, area, .. } = target else {
            return None;
        };
        self.commands
            .navigation
            .as_ref()?
            .status_position(repo, path, *area, view, cx)
    }

    /// Follow the file after a successful stage or discard, or its predecessor
    /// at the end of the section. Reuse the footer's verified location: a tree
    /// can have tens of thousands of entries, including folded directories.
    pub(in crate::view) fn status_neighbor(
        &self,
        repo: &RepoState,
        target: &DiffTarget,
        view: ChangeTrackingView,
        cx: &App,
    ) -> Option<(StatusSection, std::path::PathBuf)> {
        if let Some(location) = self.status_location_for(repo, target, view, cx) {
            let location = location?;
            let file = location
                .file_at(location.index + 1)
                .or_else(|| location.file_at(location.index.checked_sub(1)?))?;
            return Some((location.section, file.path.clone()));
        }
        self.status_neighbor_from_order(repo, target, view, cx)
    }

    /// A renderer without a shared list source uses its own data.
    pub(in crate::view) fn status_neighbor_from_order(
        &self,
        repo: &RepoState,
        target: &DiffTarget,
        view: ChangeTrackingView,
        cx: &App,
    ) -> Option<(StatusSection, std::path::PathBuf)> {
        let order = self.status_order_for(repo, target, view, cx);
        let navigation = status_navigation_context_for_repo(repo, target, view, order.as_ref())?;
        Some((navigation.section(), navigation.next_or_prev_path()?))
    }

    /// The display order of the section the open working-tree diff belongs to.
    /// The pane owns the sort, so navigation has to ask it rather than re-derive
    /// an order of its own.
    pub(super) fn active_status_section_order(
        &self,
        repo_id: RepoId,
        change_tracking_view: ChangeTrackingView,
        cx: &mut gpui::Context<Self>,
    ) -> Option<std::sync::Arc<[usize]>> {
        let repo = self.active_repo().filter(|repo| repo.id == repo_id)?;
        self.status_order_for(
            repo,
            self.bound_diff_state(repo).diff_target.as_ref()?,
            change_tracking_view,
            cx,
        )
    }

    fn status_order_for(
        &self,
        repo: &RepoState,
        target: &DiffTarget,
        change_tracking_view: ChangeTrackingView,
        cx: &App,
    ) -> Option<Arc<[usize]>> {
        let DiffTarget::WorkingTree { path, area, .. } = target else {
            return None;
        };
        let section = status_step_section(repo, path.as_path(), *area, change_tracking_view)?;
        self.commands
            .navigation
            .as_ref()?
            .status_order(repo, section, cx)
    }

    /// The drawn order of the commit-diff file list the open diff belongs to:
    /// the commit details list, or the comparison list.
    pub(super) fn active_file_list_source_indices(
        &self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<std::sync::Arc<[usize]>> {
        let repo = self.active_repo()?;
        let is_range = matches!(
            self.bound_diff_state(repo).diff_target,
            Some(DiffTarget::CommitRange { .. })
        );
        self.commands
            .navigation
            .as_ref()?
            .file_order(repo_id, is_range, cx)
    }

    /// Where the open file sits in the list it came from, for the bottom bar.
    /// Hosted panes have none of the window's lists; their owner says.
    pub(in crate::view) fn diff_file_place(
        &self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<DiffFilePlace> {
        if self.hosted_decor.is_some() {
            return None;
        }
        if let Some(inline) = self.active_inline_submodule_diff() {
            let worktree = matches!(
                inline.origin,
                gitcomet_state::model::ForeignDiffOrigin::Worktree { .. }
            );
            let (selected_ix, entries_len) = (inline.selected_ix, inline.entries.len());
            let path = inline.submodule_repo_path.clone();
            let drawn_order = worktree
                .then(|| {
                    self.commands
                        .navigation
                        .as_ref()?
                        .worktree_order(repo_id, &path, cx)
                })
                .flatten();
            let (index, count) =
                inline_diff_file_position(selected_ix, entries_len, drawn_order.as_deref())?;
            let context = if worktree {
                "Files in worktree"
            } else {
                "Files in submodule"
            };
            return Some(DiffFilePlace {
                index,
                count,
                context: context.into(),
            });
        }
        let change_tracking_view = self.active_change_tracking_view(cx);
        if let Some(position) = self.displayed_status_location(change_tracking_view, cx) {
            return position.map(|location| DiffFilePlace {
                index: location.index,
                count: location.count(),
                context: status_section_label(location.section).into(),
            });
        }
        let file_list_source_indices = self.active_file_list_source_indices(repo_id, cx);
        let status_section_order =
            self.active_status_section_order(repo_id, change_tracking_view, cx);
        let repo = self.active_repo()?;
        let diff_target = self.bound_diff_state(repo).diff_target.as_ref()?;
        diff_file_position_for_repo(
            repo,
            diff_target,
            change_tracking_view,
            file_list_source_indices.as_deref(),
            status_section_order.as_deref(),
        )
    }

    /// The previous footer path, retained for equivalence and allocation
    /// measurements through the actual pane/navigation implementation.
    #[cfg(test)]
    pub(in crate::view) fn uncached_diff_file_place_for_test(
        &self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<DiffFilePlace> {
        let file_list_source_indices = self.active_file_list_source_indices(repo_id, cx);
        let view = self.active_change_tracking_view(cx);
        let order = self.active_status_section_order(repo_id, view, cx);
        let repo = self.active_repo()?;
        let target = self.bound_diff_state(repo).diff_target.as_ref()?;
        diff_file_position_for_repo(
            repo,
            target,
            view,
            file_list_source_indices.as_deref(),
            order.as_deref(),
        )
    }

    /// The open inline diff's selected entry, entry count and drawn order.
    fn inline_diff_file_state(
        &self,
        repo_id: RepoId,
        cx: &mut gpui::Context<Self>,
    ) -> Option<InlineDiffFileState> {
        let inline = self.active_inline_submodule_diff()?;
        let selected_ix = match self.file_navigation.pending(self.active_repo()?) {
            Some(request) => {
                let index = request.inline_index()?;
                (Some(&inline.entries.get(index)?.target) == request.target()).then_some(index)?
            }
            None => inline.selected_ix,
        };
        let entries_len = inline.entries.len();
        // Worktree rows can be sorted or grouped into a tree; submodule rows
        // follow source order.
        let worktree_path = matches!(
            inline.origin,
            gitcomet_state::model::ForeignDiffOrigin::Worktree { .. }
        )
        .then(|| inline.submodule_repo_path.clone());
        let drawn_order = worktree_path.and_then(|path| {
            self.commands
                .navigation
                .as_ref()?
                .worktree_order(repo_id, &path, cx)
        });
        Some((selected_ix, entries_len, drawn_order))
    }

    fn try_select_adjacent_diff_file_inner(
        &mut self,
        repo_id: RepoId,
        delta: isize,
        focus_diff_panel: bool,
        review_landing: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if self.hosted_decor.is_some() {
            if !self.store.policy.file_navigation {
                return false;
            }
            let action = self.hosted_decor.as_ref().and_then(|decor| {
                if delta < 0 {
                    decor.options.file_navigation.previous.clone()
                } else {
                    decor.options.file_navigation.next.clone()
                }
            });
            if let Some(action) = action {
                action.invoke(cx);
                return true;
            }
            return false;
        }
        if let Some((selected_ix, entries_len, drawn_order)) =
            self.inline_diff_file_state(repo_id, cx)
        {
            let Some(next_ix) =
                adjacent_inline_diff_ix(selected_ix, entries_len, drawn_order.as_deref(), delta)
            else {
                return false;
            };
            if focus_diff_panel {
                window.focus(&self.diff_panel_focus_handle, cx);
            }
            if review_landing
                && let Some(target) = self
                    .active_inline_submodule_diff()
                    .and_then(|inline| inline.entries.get(next_ix))
                    .map(|entry| entry.target.clone())
            {
                self.prepare_review_file_jump(repo_id, target, delta < 0);
            }
            self.select_review_file(repo_id, ReviewFile::Inline(next_ix));
            return true;
        }

        let change_tracking_view = self.active_change_tracking_view(cx);
        let Some(target) = (|| {
            let repo = self.active_repo().filter(|repo| repo.id == repo_id)?;
            let pending = self.file_navigation.pending(repo);
            let diff_target = match pending.as_deref() {
                Some(request) if request.inline_index().is_some() => return None,
                Some(request) => request.target()?,
                None => self.bound_diff_state(repo).diff_target.as_ref()?,
            };
            // Revalidate even a pending target against the current list.
            if let Some(Some(location)) =
                self.status_location_for(repo, diff_target, change_tracking_view, cx)
            {
                let index = step_ix(location.index, location.count(), delta)?;
                return Some(AdjacentDiffFileTarget::working_tree(
                    location.section,
                    index,
                    location.file_at(index)?,
                ));
            }
            // The open file may have just left the list. Keep that recovery
            // path and source-order navigation for panes without a list owner.
            let file_list_source_indices = self.commands.navigation.as_ref().and_then(|nav| {
                nav.file_order(
                    repo_id,
                    matches!(diff_target, DiffTarget::CommitRange { .. }),
                    cx,
                )
            });
            let status_section_order =
                self.status_order_for(repo, diff_target, change_tracking_view, cx);
            adjacent_diff_file_target_for_repo(
                repo,
                diff_target,
                change_tracking_view,
                delta,
                file_list_source_indices.as_deref(),
                status_section_order.as_ref(),
            )
        })() else {
            return false;
        };

        if focus_diff_panel {
            window.focus(&self.diff_panel_focus_handle, cx);
        }
        match target {
            AdjacentDiffFileTarget::Range { target, target_ix } => {
                if review_landing {
                    self.prepare_review_file_jump(repo_id, target.clone(), delta < 0);
                }
                self.select_review_file(repo_id, ReviewFile::Diff(target));
                self.scroll_range_file_to_ix(target_ix, cx);
            }
            AdjacentDiffFileTarget::WorkingTree {
                section,
                area,
                target_ix,
                path,
                is_conflicted,
            } => {
                if review_landing {
                    self.prepare_review_file_jump(
                        repo_id,
                        DiffTarget::working_tree(path.clone(), area),
                        delta < 0,
                    );
                }
                self.open_status_file(repo_id, section, Some(target_ix), path, is_conflicted, cx);
            }
            AdjacentDiffFileTarget::Commit {
                commit_id,
                target_ix,
                path,
                old_path,
            } => {
                let target = DiffTarget::commit(commit_id, path).with_old_path(old_path);
                if review_landing {
                    self.prepare_review_file_jump(repo_id, target.clone(), delta < 0);
                }
                self.select_review_file(repo_id, ReviewFile::Diff(target));
                self.scroll_commit_details_file_to_ix(target_ix, cx);
            }
        }

        true
    }

    /// Opens a file of a status list, revealing its row.
    pub(super) fn open_status_file(
        &mut self,
        repo_id: RepoId,
        section: StatusSection,
        position_hint: Option<usize>,
        path: std::path::PathBuf,
        is_conflicted: bool,
        cx: &mut gpui::Context<Self>,
    ) {
        self.clear_status_multi_selection(repo_id, cx);
        self.scroll_status_section_to_path(section, &path, position_hint, cx);
        let file = if is_conflicted {
            ReviewFile::Conflict(path)
        } else {
            ReviewFile::Diff(DiffTarget::working_tree(path, section.diff_area()))
        };
        self.select_review_file(repo_id, file);
    }

    pub(in crate::view) fn try_select_adjacent_diff_file(
        &mut self,
        repo_id: RepoId,
        direction: i8,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.try_select_adjacent_diff_file_inner(
            repo_id,
            direction as isize,
            true,
            false,
            window,
            cx,
        )
    }

    pub(in crate::view) fn try_select_adjacent_diff_file_preserving_focus(
        &mut self,
        repo_id: RepoId,
        direction: i8,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.try_select_adjacent_diff_file_inner(
            repo_id,
            direction as isize,
            false,
            false,
            window,
            cx,
        )
    }

    pub(in crate::view) fn try_select_review_file(
        &mut self,
        repo_id: RepoId,
        direction: i8,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        self.try_select_adjacent_diff_file_inner(
            repo_id,
            direction as isize,
            false,
            true,
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pb(path: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(path)
    }

    fn repo_state(id: RepoId, path: &str) -> RepoState {
        RepoState::new_opening(id, gitcomet_core::domain::RepoSpec { workdir: pb(path) })
    }

    fn file_status(
        path: &str,
        kind: gitcomet_core::domain::FileStatusKind,
    ) -> gitcomet_core::domain::FileStatus {
        gitcomet_core::domain::FileStatus {
            path: pb(path),
            kind,
            conflict: None,
        }
    }

    /// Isolate choosing the next target in the displayed order. File loading
    /// and painting are covered separately by the real Git fixtures.
    #[test]
    #[ignore = "time and allocation cost of choosing an adjacent status file"]
    fn timing_status_step() {
        use gitcomet_core::domain::FileStatusKind::Modified;
        use std::sync::Arc;
        for count in [1_000usize, 50_000] {
            let mut repo = repo_state(RepoId(1), "/tmp/step");
            let entries = Arc::new(
                (0..count)
                    .map(|ix| file_status(&format!("src/file-{ix:05}.rs"), Modified))
                    .collect::<Vec<_>>(),
            );
            repo.worktree_status = Loadable::Ready(Arc::clone(&entries));
            let order: Arc<[usize]> = (0..count).rev().collect();
            for (edge, start) in [("start", 0), ("end", count - 2)] {
                for sample in 0..20 {
                    let (from, to, delta) = if sample % 2 == 0 {
                        (start, start + 1, 1)
                    } else {
                        (start + 1, start, -1)
                    };
                    let current = DiffTarget::working_tree(
                        entries[order[from]].path.clone(),
                        DiffArea::Unstaged,
                    );
                    let step = || {
                        adjacent_diff_file_target_for_repo(
                            &repo,
                            &current,
                            ChangeTrackingView::Combined,
                            delta,
                            None,
                            Some(&order),
                        )
                    };
                    let started = std::time::Instant::now();
                    let next = step();
                    let elapsed = started.elapsed().as_nanos();
                    let (checked, allocations) = crate::perf_alloc::measure_allocations(step);
                    for item in [next, checked] {
                        let Some(AdjacentDiffFileTarget::WorkingTree {
                            area,
                            target_ix,
                            path,
                            is_conflicted,
                            ..
                        }) = item
                        else {
                            panic!("missing adjacent file")
                        };
                        assert_eq!(area, DiffArea::Unstaged);
                        assert_eq!(target_ix, to);
                        assert_eq!(path, entries[order[to]].path);
                        assert!(!is_conflicted);
                    }
                    eprintln!(
                        "step count={count}_{edge} sample={sample} handler_ns={elapsed} allocated_bytes={}",
                        allocations.alloc_bytes
                    );
                }
            }
        }
    }

    #[test]
    fn navigation_shares_the_order_and_stops_at_the_first_invalid_index() {
        let mut repo = repo_state(RepoId(1), "/tmp/nav");
        repo.worktree_status = Loadable::Ready(Arc::new(
            ["a.rs", "b.rs", "c.rs"]
                .map(|name| file_status(name, gitcomet_core::domain::FileStatusKind::Modified))
                .to_vec(),
        ));
        let order: Arc<[usize]> = Arc::from([1, 0, 9, 2]);
        let view = ChangeTrackingView::Combined;
        let select = |name: &str| DiffTarget::working_tree(pb(name), DiffArea::Unstaged);
        let current =
            status_navigation_context_for_repo(&repo, &select("a.rs"), view, Some(&order)).unwrap();
        assert_eq!(Arc::strong_count(&order), 2);
        assert_eq!(current.next_ix(), None);
        assert_eq!(current.next_or_prev_path(), Some(pb("b.rs")));
        assert_eq!(current.adjacent_ix(isize::MAX), None);
        assert!(
            status_navigation_context_for_repo(&repo, &select("c.rs"), view, Some(&order))
                .is_none()
        );
        let target = adjacent_diff_file_target_for_repo(
            &repo,
            &select("gone.rs"),
            view,
            isize::MAX,
            None,
            Some(&order),
        );
        assert!(
            matches!(target, Some(AdjacentDiffFileTarget::WorkingTree { path, .. }) if path == pb("a.rs"))
        );
    }

    #[test]
    fn step_ix_clamps_and_reports_no_move() {
        assert_eq!(step_ix(2, 5, 1), Some(3));
        assert_eq!(step_ix(2, 5, -1), Some(1));
        assert_eq!(step_ix(0, 5, -1), None);
        assert_eq!(step_ix(4, 5, 1), None);
        assert_eq!(step_ix(1, 10, 4), Some(5));
        assert_eq!(step_ix(7, 10, 4), Some(9));
        assert_eq!(step_ix(7, 10, -40), Some(0));
        assert_eq!(step_ix(3, 5, isize::MIN), Some(0));
        assert_eq!(step_ix(3, 5, isize::MAX), Some(4));
        assert_eq!(step_ix(0, 0, 1), None);
        assert_eq!(step_ix(2, 5, 0), None);
    }

    /// The bar's one-pass place must agree with what the prev/next actions
    /// then do, for every entry, section order and change-tracking view: an
    /// arrow is enabled exactly when it has a file to step to.
    #[test]
    fn status_navigation_position_matches_adjacent_targets() {
        use gitcomet_core::domain::FileStatusKind::{Added, Modified, Untracked};
        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        let unstaged = vec![
            file_status("a.txt", Modified),
            file_status("b.txt", Untracked),
            file_status("c.txt", Modified),
            file_status("d.txt", Untracked),
            file_status("e.txt", Modified),
        ];
        let staged = vec![
            file_status("s1.txt", Added),
            file_status("s2.txt", Modified),
        ];
        repo.status = Loadable::Ready(
            gitcomet_core::domain::RepoStatus {
                staged: std::sync::Arc::new(staged.clone()),
                unstaged: std::sync::Arc::new(unstaged.clone()),
            }
            .into(),
        );
        let orders: [Option<Arc<[usize]>>; 4] = [
            None,
            Some(Arc::from([4, 2, 0])),
            Some(Arc::from([3, 1])),
            Some(Arc::from([1, 9, 0])),
        ];
        for view in [
            ChangeTrackingView::Combined,
            ChangeTrackingView::SplitUntracked,
        ] {
            for (paths, area) in [(&unstaged, DiffArea::Unstaged), (&staged, DiffArea::Staged)] {
                for entry in paths {
                    let target = DiffTarget::working_tree(entry.path.clone(), area);
                    for order in &orders {
                        let order = order.as_ref();
                        let expected = (
                            adjacent_diff_file_target_for_repo(
                                &repo, &target, view, -1, None, order,
                            )
                            .is_some(),
                            adjacent_diff_file_target_for_repo(
                                &repo, &target, view, 1, None, order,
                            )
                            .is_some(),
                        );
                        assert_eq!(
                            diff_file_position_for_repo(
                                &repo,
                                &target,
                                view,
                                None,
                                order.map(AsRef::as_ref)
                            )
                            .map(|place| (place.index > 0, place.index + 1 < place.count))
                            .unwrap_or((false, false)),
                            expected,
                            "{view:?} {target:?} {order:?}"
                        );
                    }
                }
            }
        }
    }

    /// Once the open file's last change is staged or discarded it leaves its
    /// list; F1/F4 then open the list's first file (End its last) instead of
    /// doing nothing.
    #[test]
    fn a_step_from_a_file_that_left_its_list_opens_the_first_file() {
        use gitcomet_core::domain::FileStatusKind::{Added, Modified, Untracked};
        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        repo.status = Loadable::Ready(
            gitcomet_core::domain::RepoStatus {
                staged: std::sync::Arc::new(vec![
                    file_status("s1.txt", Added),
                    file_status("s2.txt", Modified),
                ]),
                unstaged: std::sync::Arc::new(vec![
                    file_status("a.txt", Untracked),
                    file_status("b.txt", Modified),
                    file_status("c.txt", Modified),
                ]),
            }
            .into(),
        );
        let opened = |target: Option<AdjacentDiffFileTarget>| match target {
            Some(AdjacentDiffFileTarget::WorkingTree { path, .. }) => Some(path),
            _ => None,
        };
        for (view, area, order, first, last) in [
            (
                ChangeTrackingView::Combined,
                DiffArea::Unstaged,
                None,
                "a.txt",
                "c.txt",
            ),
            (
                ChangeTrackingView::Combined,
                DiffArea::Unstaged,
                Some(Arc::<[usize]>::from([2, 0, 1])),
                "c.txt",
                "b.txt",
            ),
            // The split view tries the tracked list first.
            (
                ChangeTrackingView::SplitUntracked,
                DiffArea::Unstaged,
                None,
                "b.txt",
                "c.txt",
            ),
            (
                ChangeTrackingView::Combined,
                DiffArea::Staged,
                None,
                "s1.txt",
                "s2.txt",
            ),
        ] {
            let gone = DiffTarget::working_tree("gone.txt".into(), area);
            let order = order.as_ref();
            let case = format!("{view:?} {area:?} {order:?}");
            for delta in [-1, 1, isize::MIN] {
                assert_eq!(
                    opened(adjacent_diff_file_target_for_repo(
                        &repo, &gone, view, delta, None, order
                    )),
                    Some(first.into()),
                    "{case} {delta}"
                );
            }
            assert_eq!(
                opened(adjacent_diff_file_target_for_repo(
                    &repo,
                    &gone,
                    view,
                    isize::MAX,
                    None,
                    order
                )),
                Some(last.into()),
                "{case} End"
            );
        }
    }

    /// The bar's "N of M" counts the section the file is in, in the order the
    /// section is drawn, and names it.
    #[test]
    fn a_working_tree_file_is_placed_in_its_section() {
        use gitcomet_core::domain::FileStatusKind::{Added, Modified, Untracked};
        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        repo.status = Loadable::Ready(
            gitcomet_core::domain::RepoStatus {
                staged: std::sync::Arc::new(vec![
                    file_status("s1.txt", Added),
                    file_status("s2.txt", Modified),
                ]),
                unstaged: std::sync::Arc::new(vec![
                    file_status("a.txt", Modified),
                    file_status("b.txt", Untracked),
                    file_status("c.txt", Modified),
                    file_status("d.txt", Untracked),
                    file_status("e.txt", Modified),
                ]),
            }
            .into(),
        );
        let place = |path: &str, area, view, order: Option<&[usize]>| {
            diff_file_position_for_repo(
                &repo,
                &DiffTarget::working_tree(pb(path), area),
                view,
                None,
                order,
            )
            .map(|place| (place.index, place.count, place.context.to_string()))
        };
        use ChangeTrackingView::{Combined, SplitUntracked};
        assert_eq!(
            place("s2.txt", DiffArea::Staged, Combined, None),
            Some((1, 2, "Staged changes".into()))
        );
        assert_eq!(
            place("c.txt", DiffArea::Unstaged, Combined, None),
            Some((2, 5, "Changes".into()))
        );
        assert_eq!(
            place("c.txt", DiffArea::Unstaged, SplitUntracked, None),
            Some((1, 3, "Unstaged changes".into()))
        );
        assert_eq!(
            place("d.txt", DiffArea::Unstaged, SplitUntracked, None),
            Some((1, 2, "Untracked files".into()))
        );
        // A sorted section: drawn e, c, a.
        assert_eq!(
            place("c.txt", DiffArea::Unstaged, Combined, Some(&[4, 2, 0])),
            Some((1, 3, "Changes".into()))
        );
        assert_eq!(place("zz.txt", DiffArea::Unstaged, Combined, None), None);
    }

    #[test]
    fn a_file_is_placed_in_a_list_as_drawn() {
        let files: Vec<gitcomet_core::domain::CommitFileChange> = ["a.rs", "b.rs", "c.rs"]
            .into_iter()
            .map(|path| {
                gitcomet_core::domain::CommitFileChange::new(
                    pb(path),
                    gitcomet_core::domain::FileStatusKind::Modified,
                )
            })
            .collect();
        assert_eq!(
            file_position_in_list(&files, None, &pb("b.rs")),
            Some((1, 3))
        );
        assert_eq!(
            file_position_in_list(&files, Some(&[2, 1, 0]), &pb("c.rs")),
            Some((0, 3))
        );
        // A filter that hides the file: no place.
        assert_eq!(
            file_position_in_list(&files, Some(&[0, 2]), &pb("b.rs")),
            None
        );
        assert_eq!(inline_diff_file_position(1, 3, None), Some((1, 3)));
        assert_eq!(inline_diff_file_position(1, 3, Some(&[2, 1])), Some((1, 2)));
        assert_eq!(inline_diff_file_position(5, 3, None), None);
    }

    #[test]
    fn split_untracked_navigation_scopes_to_untracked_section() {
        let status = gitcomet_core::domain::RepoStatus {
            staged: std::sync::Arc::new(Vec::new()),
            unstaged: std::sync::Arc::new(vec![
                file_status(
                    "new-a.txt",
                    gitcomet_core::domain::FileStatusKind::Untracked,
                ),
                file_status(
                    "src/lib.rs",
                    gitcomet_core::domain::FileStatusKind::Modified,
                ),
                file_status(
                    "new-b.txt",
                    gitcomet_core::domain::FileStatusKind::Untracked,
                ),
            ]),
        };
        let target = DiffTarget::working_tree(pb("new-a.txt"), DiffArea::Unstaged);

        let mut repo = repo_state(RepoId(1), "/tmp/nav");
        repo.status = Loadable::Ready(status.into());
        let navigation = status_navigation_context_for_repo(
            &repo,
            &target,
            ChangeTrackingView::SplitUntracked,
            None,
        )
        .expect("split untracked navigation");

        assert_eq!(navigation.section, StatusSection::Untracked);
        assert_eq!(navigation.current_ix, 0);
        assert_eq!(
            navigation
                .entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>(),
            vec![pb("new-a.txt"), pb("new-b.txt")]
        );
        assert_eq!(navigation.next_or_prev_path(), Some(pb("new-b.txt")));
    }

    #[test]
    fn split_tracked_navigation_scopes_to_tracked_section() {
        let status = gitcomet_core::domain::RepoStatus {
            staged: std::sync::Arc::new(Vec::new()),
            unstaged: std::sync::Arc::new(vec![
                file_status(
                    "new-a.txt",
                    gitcomet_core::domain::FileStatusKind::Untracked,
                ),
                file_status(
                    "src/lib.rs",
                    gitcomet_core::domain::FileStatusKind::Modified,
                ),
                file_status(
                    "src/main.rs",
                    gitcomet_core::domain::FileStatusKind::Modified,
                ),
            ]),
        };
        let target = DiffTarget::working_tree(pb("src/lib.rs"), DiffArea::Unstaged);

        let mut repo = repo_state(RepoId(1), "/tmp/nav");
        repo.status = Loadable::Ready(status.into());
        let navigation = status_navigation_context_for_repo(
            &repo,
            &target,
            ChangeTrackingView::SplitUntracked,
            None,
        )
        .expect("split tracked navigation");

        assert_eq!(navigation.section, StatusSection::Unstaged);
        assert_eq!(navigation.current_ix, 0);
        assert_eq!(navigation.prev_ix(), None);
        assert_eq!(navigation.next_ix(), Some(1));
        assert_eq!(
            navigation
                .entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>(),
            vec![pb("src/lib.rs"), pb("src/main.rs")]
        );
    }

    #[test]
    fn combined_navigation_keeps_untracked_and_tracked_together() {
        let status = gitcomet_core::domain::RepoStatus {
            staged: std::sync::Arc::new(Vec::new()),
            unstaged: std::sync::Arc::new(vec![
                file_status(
                    "new-a.txt",
                    gitcomet_core::domain::FileStatusKind::Untracked,
                ),
                file_status(
                    "src/lib.rs",
                    gitcomet_core::domain::FileStatusKind::Modified,
                ),
                file_status(
                    "new-b.txt",
                    gitcomet_core::domain::FileStatusKind::Untracked,
                ),
            ]),
        };
        let target = DiffTarget::working_tree(pb("src/lib.rs"), DiffArea::Unstaged);

        let mut repo = repo_state(RepoId(1), "/tmp/nav");
        repo.status = Loadable::Ready(status.into());
        let navigation =
            status_navigation_context_for_repo(&repo, &target, ChangeTrackingView::Combined, None)
                .expect("combined navigation");

        assert_eq!(navigation.section, StatusSection::CombinedUnstaged);
        assert_eq!(navigation.current_ix, 1);
        assert_eq!(navigation.prev_ix(), Some(0));
        assert_eq!(navigation.next_ix(), Some(2));
    }

    #[test]
    fn commit_details_file_navigation_selects_adjacent_commit_files() {
        let commit_id = CommitId("deadbeefdeadbeef".into());
        let file_a = pb("src/a.rs");
        let file_b = pb("src/b.rs");
        let file_c = pb("src/c.rs");

        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        repo.history_state.commit_details =
            Loadable::Ready(std::sync::Arc::new(gitcomet_core::domain::CommitDetails {
                id: commit_id.clone(),
                message: "subject".into(),
                author_name: String::new(),
                author_email: String::new(),
                authored_at_unix: 0,
                committed_at: "2026-04-14 12:00:00 +0300".into(),
                committed_at_unix: 0,
                parent_ids: vec![],
                files: vec![
                    gitcomet_core::domain::CommitFileChange::new(
                        file_a.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                    gitcomet_core::domain::CommitFileChange::new(
                        file_b.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                    gitcomet_core::domain::CommitFileChange::new(
                        file_c.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                ],
            }));

        let target = DiffTarget::commit(commit_id.clone(), file_b.clone());

        assert_eq!(
            adjacent_diff_file_target_for_repo(
                &repo,
                &target,
                ChangeTrackingView::Combined,
                -1,
                None,
                None,
            ),
            Some(AdjacentDiffFileTarget::Commit {
                commit_id: commit_id.clone(),
                target_ix: 0,
                path: file_a,
                old_path: None,
            })
        );
        assert_eq!(
            adjacent_diff_file_target_for_repo(
                &repo,
                &target,
                ChangeTrackingView::Combined,
                1,
                None,
                None,
            ),
            Some(AdjacentDiffFileTarget::Commit {
                commit_id,
                target_ix: 2,
                path: file_c,
                old_path: None,
            })
        );
    }

    #[test]
    fn commit_details_file_navigation_uses_the_visible_sorted_projection() {
        let commit_id = CommitId("deadbeefdeadbeef".into());
        let file_a = pb("src/a.rs");
        let file_b = pb("src/b.rs");
        let file_c = pb("src/c.rs");

        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        repo.history_state.commit_details =
            Loadable::Ready(std::sync::Arc::new(gitcomet_core::domain::CommitDetails {
                id: commit_id.clone(),
                message: "subject".into(),
                author_name: String::new(),
                author_email: String::new(),
                authored_at_unix: 0,
                committed_at: "2026-04-14 12:00:00 +0300".into(),
                committed_at_unix: 0,
                parent_ids: vec![],
                files: vec![
                    gitcomet_core::domain::CommitFileChange::new(
                        file_a.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                    gitcomet_core::domain::CommitFileChange::new(
                        file_b.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                    gitcomet_core::domain::CommitFileChange::new(
                        file_c.clone(),
                        gitcomet_core::domain::FileStatusKind::Modified,
                    ),
                ],
            }));

        let target = DiffTarget::commit(commit_id.clone(), file_b.clone());
        let visible_source_indices = [2, 1];

        assert_eq!(
            adjacent_diff_file_target_for_repo(
                &repo,
                &target,
                ChangeTrackingView::Combined,
                -1,
                Some(&visible_source_indices),
                None,
            ),
            Some(AdjacentDiffFileTarget::Commit {
                commit_id: commit_id.clone(),
                target_ix: 0,
                path: file_c,
                old_path: None,
            })
        );
        assert_eq!(
            adjacent_diff_file_target_for_repo(
                &repo,
                &target,
                ChangeTrackingView::Combined,
                1,
                Some(&visible_source_indices),
                None,
            ),
            None,
        );

        let hidden_target = DiffTarget::commit(commit_id, file_a);
        assert_eq!(
            adjacent_diff_file_target_for_repo(
                &repo,
                &hidden_target,
                ChangeTrackingView::Combined,
                1,
                Some(&visible_source_indices),
                None,
            ),
            None,
            "navigation is a no-op while the open diff is hidden by the filter"
        );
    }

    fn file_change(path: &std::path::Path) -> gitcomet_core::domain::CommitFileChange {
        gitcomet_core::domain::CommitFileChange::new(
            path.to_path_buf(),
            gitcomet_core::domain::FileStatusKind::Modified,
        )
    }

    #[test]
    fn comparison_file_navigation_steps_through_the_drawn_range_files() {
        let from = CommitId("1111111111111111".into());
        let to = CommitId("2222222222222222".into());
        let file_a = pb("src/a.rs");
        let file_b = pb("src/b.rs");
        let file_c = pb("src/c.rs");

        let mut repo = repo_state(RepoId(1), "/tmp/repo");
        repo.history_state.range_selection = Some(gitcomet_state::model::RangeSelection::new(
            from.clone(),
            Some(to.clone()),
            "from".into(),
            "to".into(),
        ));
        repo.history_state.range_files = Loadable::Ready(std::sync::Arc::new(vec![
            file_change(&file_a),
            file_change(&file_b),
            file_change(&file_c),
        ]));
        let target = DiffTarget::commit_range(from.clone(), Some(to.clone()), Some(file_b.clone()));
        let range_file = |path: &std::path::PathBuf, target_ix| AdjacentDiffFileTarget::Range {
            target: DiffTarget::commit_range(from.clone(), Some(to.clone()), Some(path.clone())),
            target_ix,
        };
        let adjacent = |repo: &RepoState, direction, drawn: Option<&[usize]>| {
            adjacent_diff_file_target_for_repo(
                repo,
                &target,
                ChangeTrackingView::Combined,
                direction,
                drawn,
                None,
            )
        };

        assert_eq!(adjacent(&repo, -1, None), Some(range_file(&file_a, 0)));
        assert_eq!(adjacent(&repo, 1, None), Some(range_file(&file_c, 2)));
        // A sorted list steps in display order, and its ends have no neighbour.
        assert_eq!(
            adjacent(&repo, -1, Some(&[2, 1, 0])),
            Some(range_file(&file_c, 0))
        );
        assert_eq!(adjacent(&repo, -1, Some(&[1, 0, 2])), None);

        // A diff left open from another comparison has no list on screen.
        repo.history_state.range_selection = Some(gitcomet_state::model::RangeSelection::new(
            from,
            None,
            "from".into(),
            "Working tree".into(),
        ));
        assert_eq!(adjacent(&repo, 1, None), None);
    }
}
