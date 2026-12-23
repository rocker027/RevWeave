//! One review for a file, a selection, a status folder, or the whole worktree.
use super::*;
use crate::localization::Language;
use gitcomet_state::model::{LoadKind, RepoLifetime};
use std::path::{Path, PathBuf};

mod plan;
mod presentation;
use plan::{Action, Plan};

#[derive(Debug)]
enum Request {
    Files {
        area: DiffArea,
        path: Option<PathBuf>,
    },
    Folder {
        section: StatusSection,
        folder: Arc<Path>,
    },
    All,
}

impl Request {
    fn area(&self) -> DiffArea {
        match self {
            Self::Files { area, .. } => *area,
            Self::Folder { section, .. } => section.diff_area(),
            Self::All => DiffArea::Unstaged,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Problem {
    Busy,
    Reading,
    Unavailable,
    SubmodulesUnavailable,
    ConflictedSubmodule,
    AddedSubmodule,
    WrongRepository,
    Missing,
    Unsupported,
    Changed,
}

pub(super) struct Review {
    repo_id: RepoId,
    lifetime: Option<RepoLifetime>,
    request: Request,
    shown: Option<Rc<Plan>>,
    last_read: Option<(u64, u64, u64)>,
    changed: bool,
    check_publication: bool,
    body: gpui::ScrollHandle,
    scroll: UniformListScrollHandle,
    visible_rows: usize,
}

impl Review {
    pub(super) fn open(kind: &PopoverKind, repo: Option<&RepoState>) -> Option<Self> {
        let (repo_id, request) = match kind {
            PopoverKind::DiscardChangesConfirm {
                repo_id,
                area,
                path,
            } => (
                *repo_id,
                Request::Files {
                    area: *area,
                    path: path.clone(),
                },
            ),
            PopoverKind::DiscardFolderChangesConfirm {
                repo_id,
                section,
                folder,
            } => (
                *repo_id,
                Request::Folder {
                    section: *section,
                    folder: Arc::clone(folder),
                },
            ),
            PopoverKind::DiscardAllConfirm { repo_id } => (*repo_id, Request::All),
            _ => return None,
        };
        Some(Self {
            repo_id,
            request,
            lifetime: repo.filter(|r| r.id == repo_id).map(RepoState::lifetime_id),
            shown: None,
            last_read: None,
            changed: false,
            check_publication: false,
            body: gpui::ScrollHandle::new(),
            scroll: UniformListScrollHandle::new(),
            visible_rows: 0,
        })
    }

    fn check<'a>(
        &self,
        repo: Option<&'a RepoState>,
        host: &PopoverHost,
        cx: &gpui::App,
    ) -> Result<&'a RepoState, Problem> {
        if !host.store.admits_file_discard() {
            return Err(Problem::Unsupported);
        }
        let repo = repo
            .filter(|r| r.id == self.repo_id && Some(r.lifetime_id()) == self.lifetime)
            .ok_or(Problem::WrongRepository)?;
        if repo.open.ready().is_none() {
            return Err(Problem::WrongRepository);
        }
        if !repo.has_working_tree() {
            return Err(Problem::Unsupported);
        }
        if repo.file_discard_busy()
            || crate::view::status_actions::stage_busy_warning(
                repo,
                Some(host.diff_renderer.read(cx)),
                cx,
            )
            .is_some()
        {
            return Err(Problem::Busy);
        }
        let pending = |kind| repo.loads_in_flight.is_in_flight(kind);
        let staged = self.request.area() == DiffArea::Staged;
        if repo.worktree_status_is_loading()
            || pending(LoadKind::WorktreeStatus)
            || (staged && (repo.staged_status_is_loading() || pending(LoadKind::StagedStatus)))
            || pending(LoadKind::Submodules)
            || repo.submodules.is_loading()
        {
            return Err(Problem::Reading);
        }
        if repo.worktree_status_entries().is_none()
            || (staged && repo.staged_status_entries().is_none())
        {
            return Err(Problem::Unavailable);
        }
        match &repo.submodules {
            Loadable::Ready(_) => Ok(repo),
            Loadable::Error(_) => Err(Problem::SubmodulesUnavailable),
            _ => Err(Problem::Reading),
        }
    }

    fn preview(
        &mut self,
        host: &PopoverHost,
        cx: &gpui::App,
        confirm: bool,
    ) -> Result<Rc<Plan>, Problem> {
        let repo = self.check(host.active_repo(), host, cx)?;
        if self.changed {
            return Err(Problem::Changed);
        }
        // Keep the layout tied to the painted state. On mouse-down the
        // worker may already have published a later snapshot. Verify that
        // snapshot at activation, without moving buttons under the pointer
        // on hover before the view receives the corresponding update.
        if confirm || self.check_publication {
            self.check_published(host, cx)?;
            self.check_publication = false;
        }
        let revision = (
            repo.worktree_status_cache_rev(),
            repo.staged_status_cache_rev(),
            repo.submodules_rev,
        );
        // Scrolling, theme changes and unrelated notifications don't need
        // another walk. On click, re-check even view-local selections/filters.
        if let Some(shown) = self.shown.as_ref() {
            let reuse = match self.request {
                Request::All => shown.same_worktree(repo),
                _ => !confirm && self.last_read == Some(revision),
            };
            if reuse {
                return Ok(Rc::clone(shown));
            }
        }
        let plan = Plan::read(repo, &self.request, host.details_pane.read(cx))?;
        if let Some(shown) = self.shown.as_ref() {
            if **shown != plan {
                return Err(Problem::Changed);
            }
        } else {
            self.shown = Some(Rc::new(plan));
        }
        self.last_read = Some(revision);
        Ok(Rc::clone(self.shown.as_ref().unwrap()))
    }

    // Publication can precede the next paint. Never mix a newer repository
    // from the store with a selection or filtered folder from the old frame.
    fn check_published(&self, host: &PopoverHost, cx: &gpui::App) -> Result<(), Problem> {
        let state = host.store.snapshot().ok_or(Problem::WrongRepository)?;
        let current = state.repos.iter().find(|r| Some(r.id) == state.active_repo);
        let current = self.check(current, host, cx)?;
        let painted = host.active_repo().ok_or(Problem::WrongRepository)?;
        if current.status_source_for_area(DiffArea::Unstaged)
            != painted.status_source_for_area(DiffArea::Unstaged)
            || (self.request.area() == DiffArea::Staged
                && current.status_source_for_area(DiffArea::Staged)
                    != painted.status_source_for_area(DiffArea::Staged))
            || current.submodules.ready() != painted.submodules.ready()
        {
            return Err(Problem::Changed);
        }
        Ok(())
    }
}

pub(super) fn panel(
    host: &mut PopoverHost,
    window: &Window,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Div {
    let Some(mut review) = host.discard_review.take() else {
        return div();
    };
    let preview = review.preview(host, cx, false);
    if matches!(preview, Err(Problem::Changed)) {
        review.changed = true;
    }
    let panel = presentation::render(host, &mut review, preview, window, cx);
    host.discard_review = Some(review);
    panel
}

impl Review {
    pub(super) fn scroll_targets(
        &self,
    ) -> (
        &gpui::ScrollHandle,
        Option<(&UniformListScrollHandle, usize, usize)>,
    ) {
        let rows = self
            .shown
            .as_ref()
            .filter(|_| self.visible_rows > 0)
            .map(|plan| (&self.scroll, plan.items.len(), self.visible_rows));
        (&self.body, rows)
    }
}

fn confirm(
    host: &mut PopoverHost,
    seen: &Rc<Plan>,
    window: &mut Window,
    cx: &mut gpui::Context<PopoverHost>,
) {
    let Some(mut review) = host.discard_review.take() else {
        return;
    };
    if !review
        .shown
        .as_ref()
        .is_some_and(|current| Rc::ptr_eq(current, seen))
        || seen.items.is_empty()
    {
        host.discard_review = Some(review);
        return;
    }
    let result = review.preview(host, cx, true);
    if let Err(problem) = result {
        // Keep the refusal visible even if the worker published a new
        // operation between the last paint and this click.
        review.changed |= problem == Problem::Changed;
        review.check_publication = true;
        host.discard_review = Some(review);
        cx.notify();
        return;
    }
    // A worker can still refuse the review. Let status reconciliation drop
    // only the rows that actually disappeared and keep the others selected.
    let msg = seen.message(review.repo_id, review.lifetime.expect("checked repository"));
    if matches!(review.request, Request::Folder { .. }) {
        host.store.dispatch(msg);
    } else {
        host.dispatch_open_file_change(msg, cx);
    }
    host.close_popover_and_restore_focus(window, cx);
}

// Keep the existing file-selection checks on the production classifier.
#[cfg(test)]
pub(super) fn conflict_discard_note<'a>(
    state: &AppState,
    repo_id: RepoId,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Option<&'static str> {
    let repo = state.repos.iter().find(|r| r.id == repo_id)?;
    Plan::from_paths(
        repo,
        DiffArea::Unstaged,
        paths.into_iter().map(Path::to_owned).collect(),
    )
    .ok()?
    .conflict_note()
}
