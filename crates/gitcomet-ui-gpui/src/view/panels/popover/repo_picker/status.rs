use super::*;
use gitcomet_core::domain::{HeadTracking, UpstreamDivergence};
use gitcomet_state::model::RepoIncomingState;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(in crate::view::panels::popover) enum StatusFilter {
    #[default]
    All,
    Changes,
    Sync,
}

impl StatusFilter {
    fn matches(self, status: &RowStatus) -> bool {
        match self {
            Self::All => true,
            Self::Changes => {
                !status.bare && (status.staged.count() > 0 || status.unstaged.count() > 0)
            }
            Self::Sync => matches!(
                status.sync,
                SyncStatus::Tracked(counts) if counts.ahead > 0 || counts.behind > 0
            ),
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum SyncStatus {
    Unknown,
    Detached,
    NoUpstream,
    Tracked(UpstreamDivergence),
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum LaneCount {
    Unknown,
    Current(usize),
    LastKnown(usize),
}

impl LaneCount {
    fn from_lane<T>(lane: &Loadable<Arc<Vec<T>>>, combined_count: Option<usize>) -> Self {
        match lane {
            Loadable::Ready(entries) => Self::Current(entries.len()),
            Loadable::Error(_) => Self::Unknown,
            Loadable::NotLoaded | Loadable::Loading => {
                combined_count.map(Self::LastKnown).unwrap_or(Self::Unknown)
            }
        }
    }

    fn count(self) -> usize {
        match self {
            Self::Current(n) | Self::LastKnown(n) => n,
            Self::Unknown => 0,
        }
    }

    fn label(self, lane: &str, language: Language) -> Option<String> {
        match self {
            Self::Current(0) | Self::Unknown => None,
            Self::Current(n) => Some(format!("{n} {lane}")),
            Self::LastKnown(n) => Some(format!(
                "{n} {lane} {}",
                language.text("(last known)", "（上次狀態）")
            )),
        }
    }
}

/// Both lane lengths and the tracking snapshot can be read without waking a tab.
#[derive(Hash)]
pub(in crate::view::panels::popover) struct RowStatus {
    bare: bool,
    staged: LaneCount,
    unstaged: LaneCount,
    sync: SyncStatus,
    stale: bool,
}

impl RowStatus {
    pub(in crate::view::panels::popover) fn from_repo(repo: &RepoState) -> Self {
        let tracking = match &repo.incoming {
            RepoIncomingState::Current(snapshot) | RepoIncomingState::Stale(snapshot) => {
                Some(&snapshot.tracking)
            }
            RepoIncomingState::Unknown => None,
        };
        let sync = match tracking {
            Some(HeadTracking::Detached) => SyncStatus::Detached,
            Some(HeadTracking::Untracked { .. }) => SyncStatus::NoUpstream,
            Some(HeadTracking::Tracking {
                divergence: Some(counts),
                ..
            }) => SyncStatus::Tracked(*counts),
            _ => SyncStatus::Unknown,
        };
        let combined = repo.status.ready();
        Self {
            bare: repo.is_bare(),
            staged: LaneCount::from_lane(
                &repo.staged_status,
                combined.map(|status| status.staged.len()),
            ),
            unstaged: LaneCount::from_lane(
                &repo.worktree_status,
                combined.map(|status| status.unstaged.len()),
            ),
            sync,
            stale: tracking.is_some() && repo.incoming_is_stale(),
        }
    }

    fn detail(&self, language: Language) -> String {
        let mut parts = Vec::new();
        if !self.bare {
            parts.extend(
                self.staged
                    .label(language.text("staged", "已暫存"), language),
            );
            parts.extend(
                self.unstaged
                    .label(language.text("unstaged", "未暫存"), language),
            );
            if self.staged == LaneCount::Unknown || self.unstaged == LaneCount::Unknown {
                parts.push(language.text("Changes unknown", "變更狀態未知").to_owned());
            }
        }
        let mut sync = Vec::new();
        match self.sync {
            SyncStatus::Tracked(counts) => {
                if counts.ahead > 0 {
                    sync.push(format!("↑{}", counts.ahead));
                }
                if counts.behind > 0 {
                    sync.push(format!("↓{}", counts.behind));
                }
            }
            SyncStatus::Unknown => {
                sync.push(language.text("Sync unknown", "同步狀態未知").to_owned())
            }
            SyncStatus::NoUpstream => {
                sync.push(language.text("No upstream", "無上游分支").to_owned())
            }
            SyncStatus::Detached => {
                sync.push(language.text("Detached HEAD", "HEAD 已分離").to_owned())
            }
        }
        if self.stale {
            if sync.is_empty() {
                sync.push(language.text("Up to date", "已同步").to_owned());
            }
            sync.push(language.text("(last known)", "（上次狀態）").to_owned());
        }
        if !sync.is_empty() {
            parts.push(sync.join(" "));
        }
        parts.join(" · ")
    }
}

pub(super) fn open_row(
    repo: &RepoState,
    section: &'static str,
    recency: usize,
    filter: StatusFilter,
    language: Language,
) -> Option<SortableRow> {
    let status = RowStatus::from_repo(repo);
    if !filter.matches(&status) {
        return None;
    }
    let mut row = sortable_row(
        RepoPickerEntry::Open(repo.id),
        &repo.spec.workdir,
        section,
        recency,
        false,
    );
    let detail = status.detail(language);
    if !detail.is_empty() {
        row.item = row
            .item
            .secondary_parts([components::PickerPromptItemPart::new(detail).searchable(false)]);
    }
    Some(row)
}

/// A background refresh can remove or insert a matching row while the picker is open.
pub(in crate::view::panels::popover) fn refresh_filtered_selection(
    this: &mut PopoverHost,
    cx: &mut gpui::Context<PopoverHost>,
) {
    if this.repo_picker_status_filter == StatusFilter::All || this.repo_picker_sort_menu_open {
        return;
    }
    let Some(index) = this
        .picker_row_menu
        .as_ref()
        .map(|menu| menu.display_index)
        .or(this.repo_picker_selected_index)
    else {
        return;
    };
    let query = &this.repo_picker_search_query;
    let selected = this.repo_picker_rows_cache.displayed_payload(query, index);
    let next_index = selected.and_then(|entry| {
        let rows = cached_for_language(this, query, Language::current(cx));
        rows.layout
            .item_indices
            .iter()
            .position(|&ix| rows.payloads.get(ix) == Some(&entry))
    });
    match (&mut this.picker_row_menu, next_index) {
        (Some(menu), Some(index)) => menu.display_index = index,
        (Some(_), None) => picker_row_menu::close(this, cx),
        (None, index) => this.repo_picker_selected_index = index,
    }
}

pub(super) fn control(
    this: &PopoverHost,
    cx: &mut gpui::Context<PopoverHost>,
) -> gpui::Stateful<gpui::Div> {
    let language = Language::current(cx);
    let scale = super::super::popover_ui_scale(cx);
    let filters = [StatusFilter::All, StatusFilter::Changes, StatusFilter::Sync];
    let labels = [
        ("repo_picker_filter_all", language.text("All", "全部")),
        (
            "repo_picker_filter_changes",
            language.text("Changes", "有改動"),
        ),
        (
            "repo_picker_filter_sync",
            language.text("Needs sync", "待同步"),
        ),
    ];
    let mut control = components::SegmentedControl::new("repo_picker_status_filter");
    for (filter, (id, label)) in filters.into_iter().zip(labels) {
        control = control.segment(
            components::Segment::new(id, label).selected(this.repo_picker_status_filter == filter),
        );
    }
    control.render(this.theme, scale, cx, move |this, index, window, cx| {
        let query = this.repo_picker_search_query.clone();
        picker_row_menu::close(this, cx);
        this.repo_picker_sort_menu_open = false;
        this.repo_picker_status_filter = filters[index];
        let rows = cached_for_language(this, &query, Language::current(cx));
        this.repo_picker_selected_index =
            (!query.is_empty() && !rows.layout.item_indices.is_empty()).then_some(0);
        this.picker_prompt_scroll
            .set_offset(point(px(0.0), px(0.0)));
        if let Some(input) = &this.repo_picker_search_input {
            window.focus(&input.read(cx).focus_handle(), cx);
        }
        cx.notify();
    })
}
