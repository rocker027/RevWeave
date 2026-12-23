//! Report independent repositories as soon as their reads finish. Each retry
//! replaces its own slot and drops its previous cancellation token.
use super::*;
use std::time::SystemTime;

const MAX_READS: usize = 2;
const MAX_SAVED_ROWS: usize = 512;

#[derive(Default)]
pub(super) struct Snapshot {
    pub sources: Vec<Check>,
}

// Only presentation data survives a refresh. A saved result cannot open a
// checkout, issue an Orca query or carry a retained worktree cleanup target.
#[derive(Clone)]
struct Previous {
    info: Arc<RowInfo>,
    retained: bool,
}

pub(super) struct SavedSource {
    pub source: Source,
    last_success: Option<SystemTime>,
    previous: Vec<Previous>,
}

pub(super) struct Check {
    pub source: Source,
    pub phase: Phase,
    pub last_success: Option<SystemTime>,
    pub token: CancellationToken,
    rows: Vec<Row>,
    previous: Vec<Previous>,
}

pub(super) enum Phase {
    Queued,
    Loading,
    Ready(PathBuf),
    Duplicate,
    Failed(String),
}

impl Drop for Check {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

impl Check {
    pub fn pending(&self) -> bool {
        matches!(self.phase, Phase::Queued | Phase::Loading)
    }

    fn saved_rows(&self, limit: usize) -> Vec<Previous> {
        if self.pending() {
            return self.previous.iter().take(limit).cloned().collect();
        }
        self.rows
            .iter()
            .take(limit)
            .map(|row| Previous {
                info: Arc::clone(&row.info),
                retained: row.retained.is_some(),
            })
            .collect()
    }

    fn reset(&mut self, remaining: usize) {
        self.previous = self.saved_rows(remaining);
        self.rows = Vec::new();
        self.token.cancel();
        self.token = CancellationToken::new();
        self.phase = Phase::Queued;
    }
}

impl Snapshot {
    pub fn new(sources: Vec<Source>, previous: Vec<SavedSource>) -> Self {
        let mut previous: rustc_hash::FxHashMap<_, _> = previous
            .into_iter()
            .map(|saved| (saved.source.id, saved))
            .collect();
        let sources = sources
            .into_iter()
            .map(|source| {
                let saved = previous
                    .remove(&source.id)
                    .filter(|old| old.source == source);
                Check {
                    source,
                    phase: Phase::Queued,
                    last_success: saved.as_ref().and_then(|old| old.last_success),
                    token: CancellationToken::new(),
                    rows: Vec::new(),
                    previous: saved.map_or_else(Vec::new, |old| old.previous),
                }
            })
            .collect();
        Self { sources }
    }

    pub fn save(&self) -> Vec<SavedSource> {
        let mut remaining = MAX_SAVED_ROWS;
        self.sources
            .iter()
            .map(|check| {
                let previous = check.saved_rows(remaining);
                remaining -= previous.len();
                SavedSource {
                    source: check.source.clone(),
                    last_success: check.last_success,
                    previous,
                }
            })
            .collect()
    }

    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.sources.iter().flat_map(|check| &check.rows)
    }

    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut Row> {
        self.sources.iter_mut().flat_map(|check| &mut check.rows)
    }

    pub fn display_rows(&self) -> impl Iterator<Item = (&Arc<RowInfo>, Option<&Row>, bool)> {
        self.sources.iter().flat_map(|check| {
            check
                .rows
                .iter()
                .map(|row| (&row.info, Some(row), row.retained.is_some()))
                .chain(
                    check
                        .previous
                        .iter()
                        .map(|old| (&old.info, None, old.retained)),
                )
        })
    }

    fn next(&mut self) -> Option<(Source, CancellationToken)> {
        if self
            .sources
            .iter()
            .filter(|r| matches!(r.phase, Phase::Loading))
            .count()
            >= MAX_READS
        {
            return None;
        }
        let request = self
            .sources
            .iter_mut()
            .find(|r| matches!(r.phase, Phase::Queued))?;
        request.phase = Phase::Loading;
        Some((request.source.clone(), request.token.clone()))
    }
}

type Batch = Result<(PathBuf, Vec<Row>), String>;

fn scan(store: &AppStore, source: &Source, cancel: &CancellationToken) -> Batch {
    if cancel.is_cancelled() || !source.valid(&store.snapshot()) {
        return Err("Repository no longer open".to_owned());
    }
    let repo = store
        .repository(source.id, source.lifetime)
        .ok_or_else(|| "Repository unavailable".to_owned())?;
    let common = source
        .common
        .as_ref()
        .ok_or_else(|| "Unknown repository identity".to_owned())?;
    let actual = repo
        .common_dir()
        .ok_or_else(|| "Repository unavailable".to_owned())?;
    let actual = std::fs::canonicalize(actual).map_err(|e| e.to_string())?;
    let matches = || {
        std::fs::canonicalize(common).ok().as_ref() == Some(&actual)
            && std::fs::canonicalize(&repo.spec().workdir)
                .ok()
                .zip(std::fs::canonicalize(&source.current).ok())
                .is_some_and(|(a, b)| a == b)
    };
    if !matches() {
        return Err("Repository identity changed".to_owned());
    }
    let trees = repo.list_worktrees(cancel).map_err(|e| e.to_string())?;
    let Some(primary) = trees.first().map(|t| t.path.clone()) else {
        return Err("No registered worktrees".to_owned());
    };
    let mut statuses =
        worktree_workspace_status::read(Some(common), &trees, &source.current, cancel);
    let mut rows = Vec::with_capacity(trees.len());
    for tree in trees {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        let retained = store.retained_finish_target(source.id, source.lifetime, &tree);
        rows.push(Row {
            info: Arc::new(RowInfo {
                source: source.clone(),
                primary: primary.clone(),
                status: statuses.remove(&tree.path).unwrap_or_default(),
                tree,
            }),
            retained,
            activity: activity::Observation::default(),
        });
    }
    if !matches() || !source.valid(&store.snapshot()) {
        return Err("Repository identity changed".to_owned());
    }
    Ok((actual, rows))
}

impl Snapshot {
    fn finish(&mut self, source: &Source, token: &CancellationToken, batch: Batch) -> bool {
        if token.is_cancelled() {
            return false;
        }
        let Some(index) = self
            .sources
            .iter()
            .position(|r| r.source == *source && matches!(r.phase, Phase::Loading))
        else {
            return false;
        };
        self.sources[index].previous = Vec::new();
        match batch {
            Ok((actual, rows)) => {
                if self
                    .sources
                    .iter()
                    .any(|r| matches!(&r.phase,Phase::Ready(path) if path==&actual))
                {
                    self.sources[index].phase = Phase::Duplicate;
                    return false;
                }
                let request = &mut self.sources[index];
                request.phase = Phase::Ready(actual);
                request.last_success = Some(SystemTime::now());
                request.rows = rows;
                true
            }
            Err(message) => {
                self.sources[index].phase = Phase::Failed(message);
                false
            }
        }
    }

    fn retry(&mut self, source: &Source, token: &CancellationToken) -> bool {
        if token.is_cancelled() {
            return false;
        }
        let reserved: usize = self.sources.iter().map(|check| check.previous.len()).sum();
        let Some(check) = self.sources.iter_mut().find(|r| r.source == *source) else {
            return false;
        };
        if check.pending() {
            return false;
        }
        check.reset(MAX_SAVED_ROWS.saturating_sub(reserved));
        true
    }
}

impl SidebarPaneView {
    pub(super) fn run_overview_reads(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(page) = self.worktree_overview.as_mut() else {
            return;
        };
        while let Some((source, token)) = page.data.next() {
            let store = self.store.clone();
            let cancel = token.clone();
            let key = source.clone();
            let read = cx.background_spawn(async move { scan(&store, &key, &cancel) });
            cx.spawn(async move |view, cx| {
                let result = read.await;
                let _ = view.update(cx, |this, cx| {
                    if token.is_cancelled() {
                        return;
                    }
                    let Some(page) = this.worktree_overview.as_mut() else {
                        return;
                    };
                    let batch = if source.valid(&this.state) {
                        result
                    } else {
                        Err("Repository changed".into())
                    };
                    if page.data.finish(&source, &token, batch) {
                        this.check_overview_agents(Some(source.id), cx);
                    }
                    this.run_overview_reads(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

pub(super) fn progress(
    page: &Overview,
    state: &AppState,
    theme: AppTheme,
    lang: Language,
    compact: bool,
    cx: &mut gpui::Context<SidebarPaneView>,
) -> AnyElement {
    let mut list = div()
        .id("overview_progress")
        .flex()
        .flex_col()
        .flex_none()
        .max_h(theme.ui_text(if compact { 40. } else { 132. }))
        .overflow_y_scroll()
        .px_2()
        .gap_1()
        .border_b_1()
        .border_color(theme.colors.stroke.subtle);
    for (index, check) in page.data.sources.iter().enumerate() {
        let source = check.source.clone();
        let valid = source.valid(state);
        let (kind, label) = match &check.phase {
            _ if !valid => ("stale", lang.text("Refresh all", "請重新整理全部")),
            Phase::Queued => ("queued", lang.text("Queued", "等候中")),
            Phase::Loading => ("loading", lang.text("Scanning…", "讀取中…")),
            Phase::Ready(_) => ("loaded", lang.text("Ready", "已載入")),
            Phase::Duplicate => ("duplicate", lang.text("Already listed", "已列出")),
            Phase::Failed(_) => ("failed", lang.text("Failed", "失敗")),
        };
        let retry = matches!(check.phase, Phase::Failed(_));
        let name = source.current.display().to_string();
        let text = match &check.phase {
            Phase::Failed(reason) if valid => format!("{label} · {name} · {reason}"),
            _ => format!("{label} · {name}"),
        };
        let mut row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .debug_selector(move || format!("overview_{kind}_{index}"))
            .text_size(theme.ui_text(12.))
            .child(
                div()
                    .id(("overview_name", index))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if retry {
                        theme.colors.status.danger.foreground
                    } else {
                        theme.colors.foreground.secondary
                    })
                    .child(text.clone())
                    .gitcomet_tooltip(theme, text.into()),
            );
        if let Some(at) = check.last_success {
            let mut time = String::new();
            crate::view::date_time::format_datetime_into(
                &mut time,
                at,
                DateTimeFormat::YmdHms,
                Timezone::SystemLocal,
                false,
            );
            let label = lang.text("Updated", "更新於");
            row = row.child(
                div()
                    .debug_selector(move || format!("overview_updated_{index}"))
                    .text_xs()
                    .child(format!("{label} {time}")),
            );
        }
        let token = check.token.clone();
        let button = if retry {
            lang.text("Retry", "重試")
        } else {
            lang.text("Refresh", "重新整理")
        };
        let key = if retry { "retry" } else { "refresh" };
        list = list.child(
            row.child(
                components::Button::new(format!("overview_update_{index}"), button)
                    .style(components::ButtonStyle::Subtle)
                    .disabled(
                        !valid
                            || page.navigating
                            || check.pending()
                            || matches!(check.phase, Phase::Duplicate),
                    )
                    .on_click(theme, cx, move |this, _, _, cx| {
                        if source.valid(&this.state)
                            && let Some(page) = this.worktree_overview.as_mut()
                            && !page.navigating
                            && page.data.retry(&source, &token)
                        {
                            this.run_overview_reads(cx);
                            cx.notify();
                        }
                    })
                    .debug_selector(move || format!("overview_{key}_{index}")),
            ),
        );
    }
    list.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(n: u64) -> Source {
        Source {
            id: RepoId(n),
            lifetime: 100 + n,
            current: format!("/workspace/{n}").into(),
            common: None,
        }
    }

    fn row(source: &Source, name: &str) -> Row {
        Row {
            info: Arc::new(RowInfo {
                source: source.clone(),
                primary: source.current.clone(),
                tree: Worktree {
                    path: source.current.join(name),
                    bare: false,
                    head: None,
                    branch: Some(name.into()),
                    detached: false,
                },
                status: WorktreeStatus {
                    available: true,
                    ..Default::default()
                },
            }),
            retained: None,
            activity: activity::Observation::default(),
        }
    }

    #[test]
    fn refresh_retains_only_read_only_presentations_and_replaces_them_in_order() {
        let mut data = Snapshot::new(vec![source(1), source(2)], Vec::new());
        for name in ["old", "second"] {
            let (source, token) = data.next().unwrap();
            assert!(data.finish(
                &source,
                &token,
                Ok((source.current.clone(), vec![row(&source, name)]))
            ));
        }
        let mut refresh = Snapshot::new(vec![source(1), source(2)], data.save());
        let (first, a) = refresh.next().unwrap();
        let (second, b) = refresh.next().unwrap();
        let labels = |page: &Snapshot| {
            page.display_rows()
                .map(|(info, live, _)| (info.tree.branch.clone().unwrap(), live.is_some()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&refresh),
            [("old".into(), false), ("second".into(), false)]
        );
        assert_eq!(refresh.rows().count(), 0);
        assert!(refresh.finish(
            &second,
            &b,
            Ok((second.current.clone(), vec![row(&second, "new")]))
        ));
        assert_eq!(
            labels(&refresh),
            [("old".into(), false), ("new".into(), true)]
        );
        assert_eq!(refresh.rows().count(), 1);
        assert!(!refresh.finish(&first, &a, Err("offline".into())));
        assert_eq!(labels(&refresh), [("new".into(), true)]);
        assert!(refresh.retry(&second, &b));
        assert_eq!(labels(&refresh), [("new".into(), false)]);
        assert!(refresh.rows().next().is_none());
        let mut reopened = second.clone();
        reopened.lifetime += 1;
        assert!(labels(&Snapshot::new(vec![reopened], refresh.save())).is_empty());
        let again = Snapshot::new(vec![second], refresh.save());
        assert_eq!(labels(&again), [("new".into(), false)]);
        assert!(again.rows().next().is_none());
    }

    #[test]
    fn repeated_per_repo_refreshes_share_one_preview_budget() {
        let mut data = Snapshot::new(vec![source(1), source(2)], Vec::new());
        let mut requests = Vec::new();
        for _ in 0..2 {
            let (source, token) = data.next().unwrap();
            let rows = (0..MAX_SAVED_ROWS)
                .map(|n| row(&source, &n.to_string()))
                .collect();
            assert!(data.finish(&source, &token, Ok((source.current.clone(), rows))));
            requests.push((source, token));
        }
        assert_eq!(data.rows().count(), MAX_SAVED_ROWS * 2);
        for (source, token) in requests {
            assert!(data.retry(&source, &token));
        }
        assert_eq!(data.rows().count(), 0);
        assert_eq!(data.display_rows().count(), MAX_SAVED_ROWS);
    }

    #[test]
    fn bounded_reads_publish_early_and_ignore_superseded_completions() {
        let mut data = Snapshot::new(vec![source(1), source(2), source(3)], Vec::new());
        let (first, a) = data.next().unwrap();
        let (second, b) = data.next().unwrap();
        assert!(data.next().is_none());
        assert!(data.finish(&second, &b, Ok(("common".into(), Vec::new()))));
        assert!(data.sources[0].pending());
        assert!(data.sources[1].last_success.is_some());
        let (third, c) = data.next().unwrap();
        assert!(!data.finish(&third, &c, Ok(("common".into(), Vec::new()))));
        assert!(matches!(data.sources[2].phase, Phase::Duplicate));
        assert!(!data.finish(&first, &a, Err("unavailable".into())));
        assert!(data.retry(&first, &a));
        let (_, retry) = data.next().unwrap();
        assert!(a.is_cancelled());
        assert!(!data.finish(&first, &a, Ok(("old".into(), Vec::new()))));
        assert!(data.sources[0].pending());
        assert!(data.finish(&first, &retry, Ok(("new".into(), Vec::new()))));
        assert!(!data.retry(&first, &a));
        let mut reopened = first.clone();
        reopened.lifetime += 1;
        let next = Snapshot::new(vec![reopened, second], data.save());
        drop(data);
        assert!(retry.is_cancelled() && b.is_cancelled());
        assert!(next.sources[0].last_success.is_none());
        assert!(next.sources[1].last_success.is_some());
    }
}
