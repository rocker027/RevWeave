//! A snapshot pane keeps the full comparison, its scroll position and the
//! persisted review mark intact. Never use a blob id as a commit or a path.
use super::*;
use gitcomet_core::services::CancellationToken;
use gitcomet_extension_api::{DiffPane, DiffPaneOptions, DiffPanePolicy, DiffSnapshot};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pair {
    old: String,
    new: String,
}

impl Pair {
    pub(super) fn parse(previous: &str, current: &str) -> Option<Self> {
        // The current version was produced by identity(). Require exactly the
        // same kind, base side (if any), and regular/executable file mode.
        let (prefix, new) = current.rsplit_once(':')?;
        if prefix != "a" && !prefix.starts_with("m:") {
            return None;
        }
        let (prior_prefix, old) = previous.rsplit_once(':')?;
        let mode = new.as_bytes().first()?;
        if prefix != prior_prefix
            || !matches!(mode, b'f' | b'x')
            || old.as_bytes().first() != Some(mode)
            || old.len() != new.len()
            || !matches!(old.len(), 41 | 65)
            || old.eq_ignore_ascii_case(new)
            || !old[1..].bytes().all(|b| b.is_ascii_hexdigit())
            || old[1..].bytes().all(|b| b == b'0')
        {
            return None;
        }
        Some(Self {
            old: old[1..].into(),
            new: new[1..].into(),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    repo: RepoId,
    scope: Scope,
    path: PathBuf,
}

impl Selection {
    fn current(repo: &RepoState) -> Option<Self> {
        let DiffTarget::CommitRange {
            from_commit_id,
            to_commit_id: Some(to),
            path: Some(path),
            ..
        } = repo.diff_state.diff_target.as_ref()?
        else {
            return None;
        };
        let scope = scope(repo)?;
        (scope.base == *from_commit_id && scope.tip == *to).then(|| Self {
            repo: repo.id,
            scope,
            path: path.clone(),
        })
    }
}

enum Body {
    Loading,
    Unavailable,
    Snapshot(DiffPane),
}

pub(in crate::view) struct Preview {
    selection: Selection,
    pair: Pair,
    request: Arc<CancellationToken>,
    body: Body,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.request.cancel();
    }
}

impl DetailsPaneView {
    pub(super) fn review_preview_button(
        &self,
        repo: &RepoState,
        index: &Index,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let selection = Selection::current(repo)?;
        let Some(pair) = index.versions.get(&selection.path)?.clone() else {
            return Some(
                div()
                    .text_xs()
                    .text_color(self.theme.colors.foreground.secondary)
                    .child(text(
                        cx,
                        "File type or version changed. Showing full diff.",
                        "檔案類型或版本不相容，顯示完整差異。",
                    ))
                    .debug_selector(|| "review_incompatible".into())
                    .into_any_element(),
            );
        };
        Some(
            components::Button::new(
                "review_since",
                text(cx, "Since last review", "上次審查後的差異"),
            )
            .style(components::ButtonStyle::Subtle)
            .on_click(self.theme, cx, move |this, _, _, cx| {
                let _ = this.root_view.update(cx, |root, cx| {
                    root.open_review_preview(selection.clone(), pair.clone(), cx);
                });
            })
            .debug_selector(|| "review_since".into())
            .into_any_element(),
        )
    }
}

impl GitCometView {
    /// Share the normal hosted-pane shortcuts and preferences. A main window
    /// without extensions needs a host only once a snapshot is ready to show.
    pub(in crate::view) fn review_snapshot_pane(
        &mut self,
        snapshot: DiffSnapshot,
        cx: &mut gpui::Context<Self>,
    ) -> Option<DiffPane> {
        if self.view_mode != GitCometViewMode::Normal {
            return None;
        }
        let host = self.extension_window.get_or_insert_with(|| {
            extension_host::ExtensionWindow::new(
                Default::default(),
                &self.store,
                self.state.clone(),
                self.theme,
                self.diff_environment.clone(),
                gitcomet_core::identity::WindowKind::Main,
                cx,
            )
        });
        let mut policy = DiffPanePolicy::read_only();
        policy.search = true;
        host.host()
            .create_snapshot_pane(
                snapshot,
                DiffPaneOptions {
                    policy,
                    ..Default::default()
                },
                cx,
            )
            .ok()
    }

    fn open_review_preview(
        &mut self,
        selection: Selection,
        pair: Pair,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.active_repo().and_then(Selection::current).as_ref() != Some(&selection) {
            return;
        }
        if self.review_notes.is_open() {
            return;
        }
        let request = Arc::new(CancellationToken::new());
        self.review_preview = Some(Preview {
            selection: selection.clone(),
            pair: pair.clone(),
            request: request.clone(),
            body: Body::Loading,
        });
        let store = self.store.clone();
        let cancel = request.clone();
        let task = cx.background_spawn(async move {
            let repo = store.repository(selection.repo, selection.scope.lifetime)?;
            let old = repo.review_blob_text(&pair.old, &cancel).ok()??;
            let new = repo.review_blob_text(&pair.new, &cancel).ok()??;
            Some(DiffSnapshot::new(selection.path, old, new))
        });
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update(cx, |this, cx| {
                this.discard_stale_review_preview(cx);
                if !this
                    .review_preview
                    .as_ref()
                    .is_some_and(|preview| Arc::ptr_eq(&preview.request, &request))
                {
                    return;
                }
                let pane = snapshot.and_then(|snapshot| this.review_snapshot_pane(snapshot, cx));
                if let Some(preview) = &mut this.review_preview {
                    preview.body = pane.map_or(Body::Unavailable, Body::Snapshot);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::view) fn discard_stale_review_preview(&mut self, cx: &mut gpui::Context<Self>) {
        if self.review_preview.as_ref().is_some_and(|p| {
            self.active_repo().and_then(Selection::current).as_ref() != Some(&p.selection)
        }) {
            self.review_preview = None;
            cx.notify();
        }
    }

    pub(in crate::view) fn review_snapshot_visible(&self) -> bool {
        self.review_preview
            .as_ref()
            .is_some_and(|p| matches!(p.body, Body::Snapshot(_)))
    }

    pub(in crate::view) fn with_review_preview(
        &self,
        full: AnyElement,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let Some(preview) = self.review_preview.as_ref().filter(|p| {
            matches!(self.main_slot(), repository_views::MainSlot::History)
                && self.active_repo().and_then(Selection::current).as_ref() == Some(&p.selection)
        }) else {
            return full;
        };
        let language = Language::current(cx);
        let (label, selector, body) = match &preview.body {
            Body::Loading => (
                language.text("Loading review…", "正在讀取審查版本…"),
                "review_loading",
                full,
            ),
            Body::Unavailable => (
                language.text(
                    "Text unavailable. Showing full diff.",
                    "無法取得文字版本，顯示完整差異。",
                ),
                "review_fallback",
                full,
            ),
            Body::Snapshot(pane) => (
                language.text("Since last review", "上次審查後的差異"),
                "review_snapshot",
                div()
                    .size_full()
                    .track_focus(&self.repository_view_focus)
                    .child(pane.view())
                    .into_any_element(),
            ),
        };
        let title = format!(
            "{label}  {} → {}  {}",
            &preview.pair.old[..10],
            &preview.pair.new[..10],
            preview.selection.path.display()
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .debug_selector(move || selector.into())
                    .child(
                        components::Button::new(
                            "review_full",
                            language.text("Full diff", "完整差異"),
                        )
                        .on_click(self.theme, cx, |this, _, _, cx| {
                            this.review_preview = None;
                            cx.notify();
                        })
                        .debug_selector(|| "review_full".into()),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_xs().child(title)),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_review_requires_a_matching_path_kind_base_and_mode() {
        for len in [40, 64] {
            let id = "a".repeat(len);
            let other = "b".repeat(len);
            for prefix in [String::from("a"), format!("m:f{id}")] {
                for mode in ["f", "x"] {
                    let old = format!("{prefix}:{mode}{id}");
                    let new = format!("{prefix}:{mode}{other}");
                    assert_eq!(
                        Pair::parse(&old, &new),
                        Some(Pair {
                            old: id.clone(),
                            new: other.clone()
                        })
                    );
                    for bad in [
                        new.clone(),
                        format!("{prefix}:s{id}"),
                        format!("{prefix}:f{}", "0".repeat(len)),
                        format!("{prefix}:f{}", "q".repeat(len)),
                        format!("{prefix}:f{}", &id[1..]),
                        format!("r:f{id}:f{other}:usrc/old"),
                        format!("d:f{id}"),
                        format!("m:f{other}:f{id}"),
                        format!("{prefix}:界{id}"),
                    ] {
                        assert!(Pair::parse(&bad, &new).is_none(), "{bad}");
                    }
                }
            }
        }
    }
}
