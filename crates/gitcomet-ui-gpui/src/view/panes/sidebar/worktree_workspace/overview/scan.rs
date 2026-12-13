//! Report independent repositories as soon as their reads finish. Each retry
//! replaces its own slot and drops its previous cancellation token.
use super::*;
use std::time::SystemTime;

const MAX_READS: usize = 2;

#[derive(Default)]
pub(super) struct Snapshot {
    pub rows: Vec<Row>,
    pub sources: Vec<Check>,
}

pub(super) struct Check {
    pub source: Source,
    pub phase: Phase,
    pub last_success: Option<SystemTime>,
    pub token: CancellationToken,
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

    fn reset(&mut self) {
        self.token.cancel();
        self.token = CancellationToken::new();
        self.phase = Phase::Queued;
    }
}

impl Snapshot {
    pub fn new(sources: Vec<Source>, previous: Option<&Snapshot>) -> Self {
        let sources = sources
            .into_iter()
            .map(|source| {
                let last_success = previous.and_then(|old| {
                    old.sources
                        .iter()
                        .find(|r| r.source == source)?
                        .last_success
                });
                Check {
                    source,
                    phase: Phase::Queued,
                    last_success,
                    token: CancellationToken::new(),
                }
            })
            .collect();
        Self {
            sources,
            rows: Vec::new(),
        }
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
        rows.push(Row {
            key: Arc::new(()),
            source: source.clone(),
            primary: primary.clone(),
            status: statuses.remove(&tree.path).unwrap_or_default(),
            retained: store.retained_finish_target(source.id, source.lifetime, &tree),
            activity: activity::Observation::default(),
            tree,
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
                // The opening order stays stable even if a later repo responds first.
                let pos = self
                    .rows
                    .iter()
                    .position(|row| {
                        self.sources[index + 1..]
                            .iter()
                            .any(|r| r.source.id == row.source.id)
                    })
                    .unwrap_or(self.rows.len());
                self.rows.splice(pos..pos, rows);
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
        let Some(check) = self.sources.iter_mut().find(|r| r.source == *source) else {
            return false;
        };
        if check.pending() {
            return false;
        }
        check.reset();
        self.rows.retain(|row| row.source.id != source.id);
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
    cx: &mut gpui::Context<SidebarPaneView>,
) -> AnyElement {
    let mut list = div()
        .id("overview_progress")
        .flex()
        .flex_col()
        .flex_none()
        .max_h(theme.ui_text(132.))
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

    #[test]
    fn bounded_reads_publish_early_and_ignore_superseded_completions() {
        let mut data = Snapshot::new(vec![source(1), source(2), source(3)], None);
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
        let next = Snapshot::new(vec![reopened, second], Some(&data));
        drop(data);
        assert!(retry.is_cancelled() && b.is_cancelled());
        assert!(next.sources[0].last_success.is_none());
        assert!(next.sources[1].last_success.is_some());
    }
}
