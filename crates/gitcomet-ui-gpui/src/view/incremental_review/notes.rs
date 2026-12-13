//! Window-local review drafts. A file selection picks the next comment's
//! subject; it never rewrites an existing comment or an outgoing packet.
use super::*;
use gitcomet_state::store::orca_merge_repair::review::{ReviewKey, ReviewNote, ReviewPacket};
use std::path::PathBuf;

mod panel;

#[derive(Default)]
pub(in crate::view) struct Notebook {
    drafts: FxHashMap<ReviewKey, Draft>,
    editor: Option<Editor>,
    revision: u64,
}

#[derive(Default)]
struct Draft {
    notes: Vec<ReviewNote>,
    sending: bool,
    report: Option<String>,
}

struct Editor {
    key: ReviewKey,
    files_rev: u64,
    selected: Option<PathBuf>,
    input: Entity<components::TextInput>,
    editing: Option<usize>,
    preview: Option<ReviewPacket>,
    confirming: bool,
    notice: Option<String>,
}

impl Notebook {
    pub(in crate::view) fn is_open(&self) -> bool {
        self.editor.is_some()
    }

    fn retain_open(&mut self, repos: &[RepoState]) {
        self.drafts.retain(|key, draft| {
            (draft.sending
                || !draft.notes.is_empty()
                || draft.report.is_some()
                || self
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.key == *key))
                && repos
                    .iter()
                    .any(|r| r.id == key.repo && r.lifetime() == key.lifetime)
        });
    }

    fn accept_action(&mut self, revision: u64) -> bool {
        if self.revision != revision {
            return false;
        }
        self.revision += 1;
        true
    }

    fn close(&mut self) {
        self.editor = None;
        self.revision += 1;
    }
}

fn selected_file(repo: &RepoState, key: &ReviewKey) -> Option<PathBuf> {
    let DiffTarget::CommitRange {
        from_commit_id,
        to_commit_id: Some(to),
        path: Some(path),
        ..
    } = repo.diff_state.diff_target.as_ref()?
    else {
        return None;
    };
    if *from_commit_id != key.base || *to != key.tip {
        return None;
    }
    repo.history_state
        .range_files
        .ready()?
        .iter()
        .find(|file| file.path == *path)
        .map(|file| file.path.clone())
}

#[derive(Clone, Copy)]
enum Action {
    Close,
    Save,
    Edit(usize),
    Delete(usize),
    CancelEdit,
    Preview,
    Back,
    Copy,
    Prepare,
    Send,
}

impl DetailsPaneView {
    pub(in crate::view) fn review_notes_button(
        &self,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let key = ReviewKey::current(self.active_repo()?)?;
        Some(
            components::Button::new("review_notes", text(cx, "Review comments…", "審查意見…"))
                .style(components::ButtonStyle::Subtle)
                .on_click(self.theme, cx, move |this, _, window, cx| {
                    let _ = this.root_view.update(cx, |root, cx| {
                        root.open_review_notes(key.clone(), window, cx);
                    });
                })
                .debug_selector(|| "review_notes".into())
                .into_any_element(),
        )
    }
}

impl GitCometView {
    pub(in crate::view) fn sync_review_notes(&mut self, cx: &mut gpui::Context<Self>) {
        self.review_notes.retain_open(&self.state.repos);
        if let Some(editor) = &self.review_notes.editor
            && !self.active_repo().is_some_and(|repo| {
                ReviewKey::current(repo).as_ref() == Some(&editor.key)
                    && repo.history_state.range_files_rev == editor.files_rev
                    && selected_file(repo, &editor.key) == editor.selected
            })
        {
            self.review_notes.close();
            cx.notify();
        }
    }

    fn open_review_notes(
        &mut self,
        key: ReviewKey,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(repo) = self
            .active_repo()
            .filter(|r| ReviewKey::current(r).as_ref() == Some(&key))
        else {
            return;
        };
        let selected = selected_file(repo, &key);
        let files_rev = repo.history_state.range_files_rev;
        if self.review_notes.is_open() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = components::TextInput::new(
                components::TextInputOptions {
                    placeholder: text(cx, "Describe the change you want…", "寫下希望如何修改…")
                        .into(),
                    multiline: true,
                    soft_wrap: true,
                    min_lines: 3,
                    ..Default::default()
                },
                window,
                cx,
            );
            input.set_scrollable(ScrollHandle::new(), 140., cx);
            input
        });
        if selected.is_some() {
            window.focus(&input.read(cx).focus_handle(), cx);
        }
        self.review_preview = None;
        self.review_notes.drafts.entry(key.clone()).or_default();
        self.review_notes.revision += 1;
        self.review_notes.editor = Some(Editor {
            key,
            files_rev,
            selected,
            input,
            editing: None,
            preview: None,
            confirming: false,
            notice: None,
        });
        cx.notify();
    }

    fn review_action(
        &mut self,
        action: Action,
        revision: u64,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if !self.review_notes.accept_action(revision) {
            return;
        }
        let state = self.state.clone();
        let Some(repo) = state.repos.iter().find(|r| Some(r.id) == state.active_repo) else {
            return;
        };
        let Some(editor) = &mut self.review_notes.editor else {
            return;
        };
        let key = editor.key.clone();
        if ReviewKey::current(repo).as_ref() != Some(&key) {
            return;
        }
        cx.notify();
        if matches!(action, Action::Close) {
            self.review_notes.close();
            return;
        }
        let Some(draft) = self.review_notes.drafts.get_mut(&key) else {
            return;
        };
        if draft.sending {
            return;
        }
        let language = Language::current(cx);
        editor.notice = None;
        match action {
            Action::Close => {}
            Action::Save => {
                let path = editor
                    .editing
                    .and_then(|i| draft.notes.get(i))
                    .map(|n| &n.path)
                    .or(editor.selected.as_ref());
                let Some(path) = path else { return };
                let mut notes = draft.notes.clone();
                let note = ReviewNote {
                    path: path.clone(),
                    text: editor.input.read(cx).text().to_owned(),
                };
                if let Some(i) = editor.editing {
                    notes[i] = note;
                } else {
                    notes.push(note);
                }
                if let Err(e) = key.packet(repo, &notes) {
                    editor.notice = Some(e.into());
                    return;
                }
                draft.notes = notes;
                editor.input.update(cx, |input, cx| input.set_text("", cx));
                editor.editing = None;
            }
            Action::Delete(i) => {
                if i < draft.notes.len() && editor.editing.is_none() {
                    draft.notes.remove(i);
                }
            }
            Action::CancelEdit => {
                editor.editing = None;
                editor.input.update(cx, |input, cx| input.set_text("", cx));
            }
            Action::Edit(i) => {
                let Some(note) = draft.notes.get(i) else {
                    return;
                };
                if !editor.input.read(cx).text().is_empty() {
                    editor.notice = Some(
                        language
                            .text(
                                "Save or clear the comment first.",
                                "請先儲存或清空輸入內容。",
                            )
                            .into(),
                    );
                    return;
                }
                editor.editing = Some(i);
                editor
                    .input
                    .update(cx, |input, cx| input.set_text(note.text.clone(), cx));
                window.focus(&editor.input.read(cx).focus_handle(), cx);
            }
            Action::Preview => {
                if !editor.input.read(cx).text().is_empty() {
                    editor.notice = Some(
                        language
                            .text(
                                "Save or clear the comment first.",
                                "請先儲存或清空輸入內容。",
                            )
                            .into(),
                    );
                    return;
                }
                match key.packet(repo, &draft.notes) {
                    Ok(packet) => editor.preview = Some(packet),
                    Err(e) => editor.notice = Some(e.into()),
                }
            }
            Action::Back => {
                if editor.confirming {
                    editor.confirming = false;
                } else {
                    editor.preview = None;
                }
            }
            Action::Copy => {
                if let Some(packet) = &editor.preview {
                    crate::clipboard::write_text(
                        cx,
                        packet.prompt().to_owned(),
                        crate::clipboard::CopySource::ReviewRequest,
                    );
                    editor.notice = Some(language.text("Copied", "已複製").into());
                }
            }
            Action::Prepare => editor.confirming = editor.preview.is_some(),
            Action::Send => {
                if !editor.confirming {
                    return;
                }
                let Some(packet) = editor.preview.take() else {
                    return;
                };
                editor.confirming = false;
                draft.sending = true;
                draft.report = None;
                let store = self.store.clone();
                let task = cx.background_spawn(async move { store.send_review(packet) });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |root, cx| {
                        let Some(draft) = root.review_notes.drafts.get_mut(&key) else {
                            return;
                        };
                        draft.sending = false;
                        draft.report = Some(match result {
                            Ok(report) => format!(
                                "{}\n{report}",
                                language.text(
                                    "Agent report · inspect changes locally",
                                    "代理回報，請在本機檢查變更"
                                )
                            ),
                            Err(e) => format!(
                                "{}\n{e}",
                                language.text(
                                    "No confirmed report. Check Orca before retrying.",
                                    "未收到確認回報，重試前請先檢查 Orca。"
                                )
                            ),
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitcomet_core::domain::RepoSpec;

    #[test]
    fn review_comments_isolate_windows_drop_retired_repos_and_ignore_duplicate_actions() {
        let open = || {
            RepoState::new_opening(
                RepoId(12),
                RepoSpec {
                    workdir: "/repo".into(),
                },
            )
        };
        let repo = open();
        let key = ReviewKey {
            repo: repo.id,
            lifetime: repo.lifetime(),
            base: CommitId("a".repeat(40).into()),
            tip: CommitId("b".repeat(40).into()),
        };
        let draft = |message: &str| {
            let mut book = Notebook::default();
            book.drafts
                .entry(key.clone())
                .or_default()
                .notes
                .push(ReviewNote {
                    path: "file".into(),
                    text: message.into(),
                });
            book
        };
        let (mut first, mut second) = (draft("first"), draft("second"));
        let revision = first.revision;
        assert!(first.accept_action(revision));
        assert!(!first.accept_action(revision));
        first.drafts.get_mut(&key).unwrap().notes.clear();
        second.retain_open(std::slice::from_ref(&repo));
        assert_eq!(second.drafts[&key].notes[0].text, "second");
        second.retain_open(&[open()]);
        assert!(second.drafts.is_empty());
    }
}
