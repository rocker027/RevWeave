use super::*;
use crate::localization::text;
use std::time::Duration;

// Match the commit details panel. A short read gets a new title immediately
// without flashing a second heading in the body.
const NOTICE_DELAY: Duration = Duration::from_millis(100);

struct PendingNotice {
    repo: Option<RepoId>,
    target: Option<DiffTarget>,
    visible: bool,
    _timer: gpui::Task<()>,
}

impl PendingNotice {
    fn new(
        repo: Option<RepoId>,
        target: Option<&DiffTarget>,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let timer = cx.background_executor().timer(NOTICE_DELAY);
        Self {
            repo,
            target: target.cloned(),
            visible: false,
            _timer: cx.spawn(async move |notice, cx| {
                timer.await;
                let _ = notice.update(cx, |notice, cx| {
                    notice.visible = true;
                    cx.notify();
                });
            }),
        }
    }
}

pub(super) enum DiffProgress {
    File,
    Diff,
    Preview,
    Image,
    Preparing,
}

impl DiffRenderer {
    pub(super) fn diff_progress(
        &self,
        phase: DiffProgress,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        // This state lives only while the pane paints a placeholder. The
        // same file shares one deadline across I/O and row preparation.
        let repo = self.active_repo_id();
        let target = self.rendered_diff_target();
        let key = ("diff_progress", cx.entity_id());
        let notice = window.use_keyed_state(key, cx, |_, cx| PendingNotice::new(repo, target, cx));
        let pending = notice.read(cx);
        if pending.repo != repo || pending.target.as_ref() != target {
            notice.update(cx, |pending, cx| {
                *pending = PendingNotice::new(repo, target, cx)
            });
        }
        if !notice.read(cx).visible {
            return div().size_full().into_any_element();
        }
        let message = match phase {
            DiffProgress::File => text(cx, "Loading file…", "正在載入檔案…"),
            DiffProgress::Diff => text(cx, "Loading changes…", "正在載入變更…"),
            DiffProgress::Preview => text(cx, "Preparing preview…", "正在準備預覽…"),
            DiffProgress::Image => text(cx, "Loading image…", "正在載入圖片…"),
            DiffProgress::Preparing => text(cx, "Preparing diff…", "正在整理差異…"),
        };
        div()
            .debug_selector(|| "diff_progress_notice".to_string())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(self.theme.ui_text(14.0))
            .text_color(self.theme.colors.foreground.secondary)
            .child(message)
            .into_any_element()
    }
}
