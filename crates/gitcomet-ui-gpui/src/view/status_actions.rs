use gitcomet_core::domain::DiffArea;
use gitcomet_state::model::{DiffState, RepoId, RepoState};
use gitcomet_state::msg::{Msg, RepoPathList};
use gitcomet_state::store::AppStore;
use std::path::{Path, PathBuf};

pub(in crate::view) struct StageSubmission {
    repo: RepoId,
    lifetime: u64,
    area: DiffArea,
    next: Option<PathBuf>,
    ops_rev: u64,
    status_rev: u64,
    canvas_requests: u64,
}

impl StageSubmission {
    pub(in crate::view) fn new(repo: &RepoState, area: DiffArea, next: Option<&Path>) -> Self {
        Self {
            repo: repo.id,
            lifetime: repo.lifetime(),
            area,
            next: next.map(Path::to_owned),
            ops_rev: repo.ops_rev,
            status_rev: Self::status_revision(repo, area),
            canvas_requests: repo.navigation.canvas_requests,
        }
    }

    fn status_revision(repo: &RepoState, area: DiffArea) -> u64 {
        match area {
            DiffArea::Unstaged => repo.worktree_status_cache_rev(),
            DiffArea::Staged => repo.staged_status_cache_rev(),
        }
    }

    fn awaiting_snapshot(&self, repo: &RepoState) -> bool {
        self.repo == repo.id
            && self.lifetime == repo.lifetime()
            && self.ops_rev == repo.ops_rev
            && self.canvas_requests == repo.navigation.canvas_requests
    }

    pub(in crate::view) fn refreshed(&self, repo: &RepoState, area: DiffArea, path: &Path) -> bool {
        self.repo == repo.id
            && self.lifetime == repo.lifetime()
            && self.area == area
            && self.next.as_deref() == Some(path)
            && self.canvas_requests.wrapping_add(1) == repo.navigation.canvas_requests
            && self.ops_rev != repo.ops_rev
            && self.status_rev != Self::status_revision(repo, area)
            && repo.status_entry_for_path(area, path).is_some()
    }
}

/// Cover the period before the first worker update and the button's handoff
/// to the other lane. A line action or discard can follow a whole-file action
/// on the same frame, before local_actions_in_flight has changed.
pub(in crate::view) fn stage_busy_warning(
    repo: &RepoState,
    renderer: Option<&super::DiffRenderer>,
    cx: &gpui::App,
) -> Option<&'static str> {
    let pending = renderer.is_some_and(|pane| {
        pane.stage_submission
            .as_ref()
            .is_some_and(|stage| stage.awaiting_snapshot(repo))
            || pane.stage_file_transfer.as_ref().is_some_and(|transfer| {
                transfer.repo_id == repo.id && transfer.repo_lifetime == repo.lifetime()
            })
    });
    (repo.local_actions_in_flight > 0 || pending).then(|| {
        crate::localization::text(
            cx,
            "Git is busy. This action was skipped. Try again when Git finishes.",
            "Git 正在處理其他操作。這次未執行，請稍後再試。",
        )
    })
}

/// One-sided files and submodules do not request a patch. Wait only for
/// the fields the reducer actually marked as loading.
pub(in crate::view) fn diff_load_pending(diff: &DiffState) -> bool {
    diff.diff_reload_in_flight
        || diff.diff.is_loading()
        || diff.diff_file.is_loading()
        || diff.diff_preview_text_file.is_loading()
        || diff.diff_file_image.is_loading()
        || diff.submodule_summary.is_loading()
}

pub(in crate::view) fn stage_loading_warning(
    repo: &RepoState,
    area: DiffArea,
    shown: Option<&DiffState>,
    cx: &gpui::App,
) -> Option<&'static str> {
    use crate::localization::text;

    let loading = match area {
        DiffArea::Unstaged => repo.worktree_status_is_loading(),
        DiffArea::Staged => repo.staged_status_is_loading(),
    };
    if loading {
        return Some(text(
            cx,
            "The file list is updating. Try again when it is ready.",
            "檔案清單更新中，這次未執行。更新完成後請再試。",
        ));
    }
    let diff = shown?;
    let conflict_loading = repo.conflict_state.conflict_file.is_loading()
        && repo.conflict_state.conflict_file_path.as_deref()
            == diff
                .diff_target
                .as_ref()
                .and_then(|target| target.file_path());
    if diff_load_pending(diff) || conflict_loading {
        return Some(text(
            cx,
            "The file is loading. Try again when it is ready.",
            "檔案載入中，這次未執行。載入完成後請再試。",
        ));
    }
    None
}

/// Row selection cleanup belongs to the caller. The store decides whether the
/// view currently on screen is the diff being moved out of this status area.
pub(in crate::view) fn stage_or_unstage_paths(
    store: &impl StatusDispatcher,
    repo_id: RepoId,
    area: DiffArea,
    paths: impl Into<RepoPathList>,
) {
    let paths = paths.into();
    store.dispatch(match area {
        DiffArea::Unstaged => Msg::StagePaths { repo_id, paths },
        DiffArea::Staged => Msg::UnstagePaths { repo_id, paths },
    });
}

pub(in crate::view) trait StatusDispatcher {
    fn dispatch(&self, msg: Msg);
}
impl StatusDispatcher for AppStore {
    fn dispatch(&self, msg: Msg) {
        AppStore::dispatch(self, msg);
    }
}
impl StatusDispatcher for std::sync::Arc<AppStore> {
    fn dispatch(&self, msg: Msg) {
        AppStore::dispatch(self, msg);
    }
}
impl StatusDispatcher for super::pane_store::PaneStore {
    fn dispatch(&self, msg: Msg) {
        super::pane_store::PaneStore::dispatch(self, msg);
    }
}
