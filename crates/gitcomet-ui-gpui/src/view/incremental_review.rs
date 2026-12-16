//! Incremental review belongs to a repository and the actual base tree. A new
//! tip can reuse a mark only when both sides of that file still match exactly.
use super::*;
use crate::kit::interaction::{self as controls, ControlInteractionExt as _};
use crate::localization::{Language, text};
use crate::view::rows::FileListId;
use gitcomet_core::domain::{CommitFileChange, FileMode, ObjectHash};
use gitcomet_core::services::ComparisonBase;
use gitcomet_state::model::{RangeSelection, RepositoryPreferenceUpdate};
use std::path::Path;

mod notes;
mod preview;
pub(super) use notes::Notebook;
pub(super) use preview::Preview;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Filter {
    #[default]
    All,
    Pending,
    Reviewed,
    Changed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Unavailable,
    New,
    Reviewed,
    Changed,
}
impl Filter {
    fn includes(self, mark: Mark) -> bool {
        match self {
            Self::All => true,
            Self::Pending => mark != Mark::Reviewed,
            Self::Reviewed => mark == Mark::Reviewed,
            Self::Changed => mark == Mark::Changed,
        }
    }
}

fn base(range: &RangeSelection) -> Option<&CommitId> {
    range.to.as_ref()?;
    if range.options.base == ComparisonBase::MergeBase && range.base.is_none() {
        return None;
    }
    Some(range.diff_from())
}

fn path_key(path: &Path) -> String {
    // Prefix the representation as well: a real path could start with the
    // session encoder's reserved prefix.
    format!(
        "{}{}",
        if path.to_str().is_some() { "u" } else { "b" },
        session::path_storage_key(path)
    )
}

fn side(id: Option<&ObjectHash>, mode: Option<FileMode>) -> Option<String> {
    let mode = match mode? {
        FileMode::Regular => "f",
        FileMode::Executable => "x",
        FileMode::Gitlink => "g",
        FileMode::Symlink => "s",
    };
    let oid = &id?.0;
    if !matches!(oid.len(), 40 | 64)
        || !oid.bytes().all(|b| b.is_ascii_hexdigit())
        || oid.bytes().all(|b| b == b'0')
    {
        return None;
    }
    Some(format!("{mode}{oid}"))
}

fn identity(base: &CommitId, file: &CommitFileChange) -> Option<(String, String)> {
    let old = || side(file.old_id.as_ref(), file.old_mode);
    let new = || side(file.new_id.as_ref(), file.new_mode);
    let version = match file.kind {
        FileStatusKind::Added => format!("a:{}", new()?),
        FileStatusKind::Deleted => format!("d:{}", old()?),
        FileStatusKind::Modified => format!("m:{}:{}", old()?, new()?),
        FileStatusKind::Renamed => format!(
            "r:{}:{}:{}",
            old()?,
            new()?,
            path_key(file.old_path.as_deref()?)
        ),
        FileStatusKind::Untracked | FileStatusKind::Conflicted => return None,
    };
    Some((format!("v1:{}:{}", base.0, path_key(&file.path)), version))
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Scope {
    lifetime: u64,
    files_rev: u64,
    base: CommitId,
    tip: CommitId,
    preferences: Option<u64>,
}
fn scope(repo: &RepoState) -> Option<Scope> {
    let range = repo.history_state.range_selection.as_ref()?;
    Some(Scope {
        lifetime: repo.lifetime(),
        files_rev: repo.history_state.range_files_rev,
        base: base(range)?.clone(),
        tip: range.to.clone()?,
        preferences: repo.shared_preferences.as_ref().map(|p| p.revision),
    })
}

#[derive(Default)]
pub(super) struct Review {
    pub(super) filter: Filter,
    cache: Option<(Scope, Arc<Index>)>,
}

#[derive(Default)]
pub(super) struct Index {
    marks: Vec<Mark>,
    reviewed: usize,
    changed: usize,
    versions: FxHashMap<std::path::PathBuf, Option<preview::Pair>>,
    available: usize,
}

impl Index {
    fn build(base: &CommitId, files: &[CommitFileChange], saved: &[(String, String)]) -> Self {
        let by_path: FxHashMap<_, _> = saved
            .iter()
            .map(|(key, v)| (key.as_str(), v.as_str()))
            .collect();
        let mut index = Self {
            marks: Vec::with_capacity(files.len()),
            ..Default::default()
        };
        for file in files {
            let mark = if let Some((key, version)) = identity(base, file) {
                index.available += 1;
                match by_path.get(key.as_str()) {
                    None => Mark::New,
                    Some(&v) if v == version => {
                        index.reviewed += 1;
                        Mark::Reviewed
                    }
                    Some(&previous) => {
                        index
                            .versions
                            .insert(file.path.clone(), preview::Pair::parse(previous, &version));
                        index.changed += 1;
                        Mark::Changed
                    }
                }
            } else {
                Mark::Unavailable
            };
            index.marks.push(mark);
        }
        index
    }

    pub(super) fn includes(&self, filter: Filter, ix: usize) -> bool {
        self.available == 0 || self.marks.get(ix).is_none_or(|&m| filter.includes(m))
    }
}

impl DetailsPaneView {
    pub(super) fn review_fingerprint(&self, id: RepoId) -> impl Hash {
        self.state.repos.iter().find(|r| r.id == id).and_then(scope)
    }

    pub(super) fn review_index(&self, repo: &RepoState) -> Option<Arc<Index>> {
        let Loadable::Ready(files) = &repo.history_state.range_files else {
            return None;
        };
        let scope = scope(repo)?;
        let controller = self.file_controller(repo.id, FileListId::RangeFiles);
        let mut controller = controller.borrow_mut();
        let review = &mut controller.review;
        if let Some((key, index)) = &review.cache
            && *key == scope
        {
            return (index.available > 0).then(|| index.clone());
        }
        let saved = repo
            .shared_preferences
            .as_ref()
            .map_or(&[][..], |p| p.preferences.reviewed_files.as_slice());
        let index = Arc::new(Index::build(&scope.base, files, saved));
        review.cache = Some((scope, index.clone()));
        (index.available > 0).then_some(index)
    }

    pub(super) fn set_review_filter(
        &mut self,
        id: RepoId,
        filter: Filter,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.active_repo_id() != Some(id) {
            return;
        }
        let list = FileListId::RangeFiles;
        self.file_controller(id, list).borrow_mut().review.filter = filter;
        self.file_list_selection.remove(&(id, list));
        self.range_files_scroll
            .scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
        self.notify_commit_file_projection_dependents(cx);
        cx.notify();
    }

    pub(super) fn review_bar(&self, cx: &mut gpui::Context<Self>) -> Option<AnyElement> {
        let repo = self.active_repo()?;
        let id = repo.id;
        let index = self.review_index(repo)?;
        let theme = self.theme;
        let language = Language::current(cx);
        let selected = self
            .file_controller(id, FileListId::RangeFiles)
            .borrow()
            .review
            .filter;
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .min_w_0()
            .gap_1()
            .w_full();
        let total = index.marks.len();
        for (filter, key, label, count) in [
            (
                Filter::All,
                "range_review_all",
                language.text("All", "全部"),
                total,
            ),
            (
                Filter::Pending,
                "range_review_pending",
                language.text("To do", "待審"),
                total - index.reviewed,
            ),
            (
                Filter::Reviewed,
                "range_review_reviewed",
                language.text("Seen", "已審"),
                index.reviewed,
            ),
            (
                Filter::Changed,
                "range_review_changed",
                language.text("Recheck", "重審"),
                index.changed,
            ),
        ] {
            let label = format!("{label} {count}");
            bar = bar.child(
                div()
                    .id(key)
                    .debug_selector(move || key.to_string())
                    .min_w_0()
                    .truncate()
                    .control_interaction(
                        controls::InteractionStyle::new(theme),
                        controls::InteractionState::default().selected(
                            selected == filter,
                            theme.colors.interaction.selected_background,
                        ),
                    )
                    .px_1()
                    .py_0p5()
                    .text_size(theme.ui_text(12.))
                    .text_color(if selected == filter {
                        theme.colors.accent.foreground
                    } else {
                        theme.colors.foreground.secondary
                    })
                    .when(selected == filter, |el| {
                        el.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(label.clone())
                    .gitcomet_tooltip(theme, label.into())
                    .on_activate(
                        false,
                        controls::ControlActivation::Action,
                        cx.listener(move |this, _, _, cx| {
                            this.set_review_filter(id, filter, cx);
                        }),
                    ),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .child(bar)
                .children(self.review_preview_button(repo, &index, cx))
                .into_any_element(),
        )
    }

    pub(super) fn review_mark(
        &self,
        repo: &RepoState,
        ix: usize,
        file: &CommitFileChange,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let index = self.review_index(repo)?;
        let mark = *index.marks.get(ix)?;
        let theme = self.theme;
        let (symbol, tip) = match mark {
            Mark::Unavailable => {
                return Some(
                    div()
                        .id(("range_review_unavailable", ix))
                        .child("·")
                        .gitcomet_tooltip(
                            theme,
                            text(cx, "File identity unavailable", "無法確認檔案版本").into(),
                        )
                        .into_any_element(),
                );
            }
            Mark::Reviewed => ("✓", text(cx, "Mark as pending", "改為待審")),
            Mark::New => ("○", text(cx, "Mark as reviewed", "標為已審")),
            Mark::Changed => (
                "↻",
                text(
                    cx,
                    "Changed since review. Mark this version as reviewed.",
                    "上次審查後已變更。將這個版本標為已審。",
                ),
            ),
        };
        let repo_id = repo.id;
        let expected = scope(repo)?;
        let (key, version) = identity(&expected.base, file)?;
        Some(
            div()
                .id(("range_review_file", ix))
                .debug_selector(move || format!("range_review_file_{ix}"))
                .flex_none()
                .control_interaction(
                    controls::InteractionStyle::new(theme),
                    controls::InteractionState::default(),
                )
                .px_1()
                .text_size(theme.ui_text(14.))
                .text_color(if mark == Mark::New {
                    theme.colors.foreground.secondary
                } else {
                    theme.colors.accent.foreground
                })
                .child(symbol)
                .gitcomet_tooltip(theme, tip.into())
                .on_activate(
                    false,
                    controls::ControlActivation::Nested,
                    cx.listener(move |this, event: &ClickEvent, _, _| {
                        if !event.standard_click() {
                            return;
                        }
                        let Some(current) = this.active_repo().filter(|r| r.id == repo_id) else {
                            return;
                        };
                        if scope(current).as_ref() != Some(&expected) {
                            return;
                        }
                        this.store.dispatch(Msg::UpdateRepositoryPreference {
                            repo_id,
                            update: RepositoryPreferenceUpdate::ReviewFile {
                                key: key.clone(),
                                version: version.clone(),
                                reviewed: mark != Mark::Reviewed,
                            },
                        });
                    }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file() -> CommitFileChange {
        CommitFileChange::new("src/lib.rs".into(), FileStatusKind::Modified)
            .with_ids(
                Some(ObjectHash("1".repeat(40).into())),
                Some(ObjectHash("2".repeat(40).into())),
            )
            .with_modes(Some(FileMode::Regular), Some(FileMode::Regular))
    }
    #[test]
    fn incremental_review_pins_only_the_resolved_base_and_file_version() {
        let mut range = RangeSelection::new(
            CommitId("a".into()),
            Some(CommitId("b".into())),
            "main".into(),
            "feature".into(),
        );
        let mut f = file();
        let saved = [identity(base(&range).unwrap(), &f).unwrap()];
        let status = |range: &RangeSelection, f: &CommitFileChange| {
            Index::build(base(range).unwrap(), std::slice::from_ref(f), &saved).marks[0]
        };
        range.to = Some(CommitId("another tip".into()));
        assert_eq!(status(&range, &f), Mark::Reviewed);
        f.new_mode = Some(FileMode::Executable);
        assert_eq!(status(&range, &f), Mark::Changed);
        f = file();
        f.new_id = Some(ObjectHash("3".repeat(40).into()));
        assert_eq!(status(&range, &f), Mark::Changed);
        f.new_id = None;
        assert_eq!(status(&range, &f), Mark::Unavailable);
        f = file();
        f.path = "other".into();
        assert_eq!(status(&range, &f), Mark::New);
        range.options.base = ComparisonBase::MergeBase;
        assert!(base(&range).is_none());
        range.base = Some(CommitId("new base".into()));
        assert_eq!(status(&range, &file()), Mark::New);
        range.to = None;
        assert!(base(&range).is_none());
    }

    #[test]
    fn incremental_review_rename_and_delete_fail_closed() {
        let base = CommitId("base".into());
        let mut f = file();
        f.kind = FileStatusKind::Renamed;
        assert!(identity(&base, &f).is_none());
        f.old_path = Some("old".into());
        let saved = [identity(&base, &f).unwrap()];
        f.old_path = Some("another".into());
        let index = Index::build(&base, &[f.clone()], &saved);
        assert!(index.includes(Filter::Pending, 0) && index.includes(Filter::Changed, 0));
        assert!(!index.includes(Filter::Reviewed, 0));
        f.kind = FileStatusKind::Deleted;
        f.new_id = None;
        f.new_mode = None;
        assert!(identity(&base, &f).is_some());
        f.old_id = None;
        assert!(identity(&base, &f).is_none());
    }
    #[test]
    #[cfg(unix)]
    fn incremental_review_paths_are_byte_exact() {
        use std::os::unix::ffi::OsStrExt;
        let raw = Path::new(std::ffi::OsStr::from_bytes(&[255]));
        assert_ne!(path_key(raw), path_key(Path::new("�")));
        assert_ne!(
            path_key(raw),
            path_key(Path::new(&session::path_storage_key(raw)))
        );
    }
}
