//! One status position shared by the footer and keyboard navigation.
//!
//! The caller resolves source readiness before querying. It supplies immutable
//! order inputs rather than a materialized drawn-order vector. A cache hit asks
//! for the previously resolved section's inputs, so split-untracked selection
//! does not search the source just to decide whether a cached result is usable.

use crate::view::{ChangeTrackingView, StatusSection, rows::FileListPlan};
use gitcomet_core::domain::{DiffArea, FileStatus};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

/// The diff, status header and footer often resolve the same file during one
/// draw. Share a single hint on the UI thread. A weak reference pins only the
/// allocation identity, never the file list, and every hit rechecks the path.
struct RowHint {
    source: Weak<Vec<FileStatus>>,
    index: usize,
}

pub(super) fn status_entry_for_path<'a>(
    repo: &'a gitcomet_state::model::RepoState,
    area: DiffArea,
    path: &Path,
) -> Option<&'a FileStatus> {
    let source = repo.status_source_for_area(area)?;
    thread_local! {
        static LAST_ROW: std::cell::RefCell<Option<RowHint>> = const { std::cell::RefCell::new(None) };
    }
    LAST_ROW.with_borrow_mut(|last| {
        if let Some(hint) = last
            && hint.source.as_ptr() == Arc::as_ptr(source)
            && let Some(entry) = source.get(hint.index)
            && entry.path == path
        {
            return Some(entry);
        }
        let index = source.iter().position(|entry| entry.path == path)?;
        *last = Some(RowHint {
            source: Arc::downgrade(source),
            index,
        });
        source.get(index)
    })
}

#[derive(Clone)]
pub(super) struct OrderSnapshot {
    pub(super) projection: Arc<[usize]>,
    pub(super) plan: Arc<FileListPlan>,
}

impl OrderSnapshot {
    pub(super) fn source_index_at(&self, position: usize) -> Option<usize> {
        let ordinal = self.plan.ordered().get(position)?;
        self.projection.get(ordinal).copied()
    }

    pub(super) fn position(&self, source: &[FileStatus], path: &Path) -> Option<usize> {
        // Include folded files. If several change kinds share a name,
        // navigation has always followed the first displayed occurrence.
        self.plan.ordered().position(|ordinal| {
            self.projection
                .get(ordinal)
                .and_then(|&ix| source.get(ix))
                .is_some_and(|entry| entry.path == path)
        })
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.projection, &other.projection) && Arc::ptr_eq(&self.plan, &other.plan)
    }
}

/// A resolved position carries the very same source and order used for its
/// count. A step never applies a previous snapshot's row number to new data.
pub(super) struct StatusLocation {
    pub(super) section: StatusSection,
    pub(super) index: usize,
    source: Arc<Vec<FileStatus>>,
    order: OrderSnapshot,
}

impl StatusLocation {
    pub(super) fn count(&self) -> usize {
        self.order.plan.ordered().len()
    }

    pub(super) fn file_at(&self, position: usize) -> Option<&FileStatus> {
        self.source.get(self.order.source_index_at(position)?)
    }
}

struct Entry {
    repo: u64,
    source: Arc<Vec<FileStatus>>,
    path: PathBuf,
    area: DiffArea,
    view: ChangeTrackingView,
    section: Option<StatusSection>,
    order: Option<OrderSnapshot>,
    position: Option<usize>,
}

impl Entry {
    fn location(&self) -> Option<StatusLocation> {
        Some(StatusLocation {
            section: self.section?,
            index: self.position?,
            source: Arc::clone(&self.source),
            order: self.order.clone()?,
        })
    }
}

#[derive(Default)]
pub(super) struct StatusPositionCache {
    entry: Option<Entry>,
}

pub(super) struct PositionQuery<'a> {
    pub(super) repo: u64,
    pub(super) source: Option<&'a Arc<Vec<FileStatus>>>,
    pub(super) path: &'a Path,
    pub(super) area: DiffArea,
    pub(super) view: ChangeTrackingView,
}

impl StatusPositionCache {
    pub(super) fn lookup(
        &mut self,
        query: PositionQuery<'_>,
        mut order_for: impl FnMut(StatusSection) -> Option<OrderSnapshot>,
        resolve_section: impl FnOnce() -> Option<StatusSection>,
        compute: impl FnOnce(&OrderSnapshot) -> Option<usize>,
    ) -> Option<StatusLocation> {
        let PositionQuery {
            repo,
            source,
            path,
            area,
            view,
        } = query;
        let Some(source) = source else {
            self.entry = None;
            return None;
        };
        if let Some(entry) = self.entry.as_ref()
            && entry.repo == repo
            && Arc::ptr_eq(&entry.source, source)
            && entry.area == area
            && entry.view == view
            && entry.path == path
        {
            let section = entry.section?;
            let order = order_for(section);
            let same_order = match (&entry.order, &order) {
                (None, None) => true,
                (Some(previous), Some(current)) => previous.same(current),
                _ => false,
            };
            if same_order {
                return entry.location();
            }
        }

        let section = resolve_section();
        let order = section.and_then(&mut order_for);
        let position = order.as_ref().and_then(compute);
        self.entry = Some(Entry {
            repo,
            source: Arc::clone(source),
            path: path.to_owned(),
            area,
            view,
            section,
            order,
            position,
        });
        self.entry.as_ref()?.location()
    }
}
