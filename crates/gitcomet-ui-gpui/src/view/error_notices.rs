//! Errors shown as toasts that stay until the user closes them, and what the
//! details dialog shows and offers for each.

use super::*;
use crate::localization::Language;
use gitcomet_core::text_format::TextFormat;
use std::path::PathBuf;
use std::time::SystemTime;

/// Identifies the command result within its repository, across close and reopen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RepairNoticeId {
    pub(crate) lifetime: u64,
    pub(crate) sequence: u64,
}

/// An error to show the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ErrorReport {
    pub(crate) repo_id: Option<RepoId>,
    pub(crate) repair_id: Option<RepairNoticeId>,
    pub(crate) repair_guard_workdir: Option<PathBuf>,
    pub(crate) message: String,
    pub(crate) display_message: Option<String>,
    pub(crate) actions: Vec<ErrorAction>,
}

impl ErrorReport {
    pub(crate) fn message(repo_id: Option<RepoId>, message: impl Into<String>) -> Self {
        Self {
            repo_id,
            repair_id: None,
            repair_guard_workdir: None,
            message: message.into(),
            display_message: None,
            actions: Vec::new(),
        }
    }

    pub(crate) fn with_action(mut self, action: ErrorAction) -> Self {
        self.actions.push(action);
        self
    }

    pub(crate) fn command_failure(
        repo_id: RepoId,
        entry: &gitcomet_state::model::CommandLogEntry,
        language: Language,
    ) -> Self {
        use gitcomet_state::model::CommandLogKind;
        if let CommandLogKind::RepairBlocked { workdir } = &entry.kind {
            let mut report = Self::message(Some(repo_id), entry.summary.clone());
            report.repair_guard_workdir = Some(workdir.clone());
            return report;
        }
        if entry.failure_id != Some(gitcomet_core::error::GitFailureId::WorktreeWouldBeOverwritten)
            || entry.kind != gitcomet_state::model::CommandLogKind::Pull
        {
            let mut report = Self::message(Some(repo_id), entry.summary.clone());
            if language == Language::TraditionalChinese {
                report.display_message = localized_command_failure(&entry.summary, language);
            }
            return report;
        }

        let mut details = String::new();
        for output in [&entry.stdout, &entry.stderr] {
            if !output.trim().is_empty() {
                details.push_str("\n\n");
                for (index, line) in output.lines().enumerate() {
                    if index != 0 {
                        details.push('\n');
                    }
                    details.push_str("    ");
                    details.push_str(line);
                }
            }
        }
        let message = |heading, next_step| {
            format!("{heading}\n\n    {}\n\n{next_step}{details}", entry.command)
        };
        let mut report = Self::message(
            Some(repo_id),
            message(
                "Pull blocked by local changes:",
                "Commit or stash your changes, then pull again.",
            ),
        )
        .with_action(ErrorAction::ReviewLocalChanges { repo_id });
        if language == Language::TraditionalChinese {
            report.display_message = Some(message(
                "本機變更阻擋了拉取",
                "請先提交或貯藏變更，再重新拉取。",
            ));
        }
        report
    }

    fn display_text(&self) -> ErrorText {
        ErrorText::parse(self.display_message.as_deref().unwrap_or(&self.message))
    }
}

fn localized_command_failure(message: &str, language: Language) -> Option<String> {
    // Only translate the app-generated heading. Keep the detail block as given by Git.
    let (heading, details) = message.split_once('\n').unwrap_or((message, ""));
    let heading = heading.trim_end_matches(':');
    for (suffix, outcome) in [
        (" failed", "失敗"),
        (" cancelled", "已取消"),
        (" timed out", "逾時"),
        (" stopped at conflicts", "遇到衝突，已停止"),
        (" blocked by local changes", "因本機變更受阻"),
    ] {
        if let Some(label) = heading.strip_suffix(suffix) {
            let translation = git_operation_label(label, language);
            if translation != label {
                return Some(if details.is_empty() {
                    format!("{translation}{outcome}")
                } else {
                    format!("{translation}{outcome}\n{details}")
                });
            }
        }
    }
    None
}

/// Something the details dialog can do about an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ErrorAction {
    Hosted(gitcomet_extension_api::HostedAction),
    /// Open this repository's working changes without changing any files.
    ReviewLocalChanges {
        repo_id: RepoId,
    },
    /// Write the editor's buffer of `path` in `format`.
    SaveEditorAs {
        repo_id: RepoId,
        path: PathBuf,
        format: TextFormat,
    },
    /// Put the editor's caret on `ch`, at a 1-based line and column.
    RevealInEditor {
        repo_id: RepoId,
        path: PathBuf,
        line: u32,
        column: u32,
        ch: char,
    },
    OpenUrl {
        url: String,
        label: String,
    },
}

impl ErrorAction {
    pub(crate) fn label(&self, language: Language) -> String {
        match self {
            Self::Hosted(action) => action.label().to_string(),
            Self::ReviewLocalChanges { .. } => language
                .text("Review local changes", "查看本機變更")
                .to_owned(),
            Self::SaveEditorAs { format, .. } => {
                let bom = if format.bom && !format.encoding.is_utf16() {
                    " with BOM"
                } else {
                    ""
                };
                format!("Save as {}{bom}", format.encoding.name())
            }
            Self::RevealInEditor { ch, .. } => format!("Go to ‘{ch}’"),
            Self::OpenUrl { label, .. } => label.clone(),
        }
    }
}

/// An error on screen: its text, its actions, and how often it has happened.
#[derive(Clone, Debug)]
pub(crate) struct ErrorNotice {
    pub(crate) repo_id: Option<RepoId>,
    pub(crate) repair_id: Option<RepairNoticeId>,
    pub(crate) repair_guard_workdir: Option<PathBuf>,
    pub(crate) message: String,
    pub(crate) text: ErrorText,
    pub(crate) actions: Vec<ErrorAction>,
    /// When it last happened.
    pub(crate) time: SystemTime,
    pub(crate) count: u32,
}

impl ErrorNotice {
    pub(crate) fn new(report: ErrorReport) -> Self {
        Self {
            text: report.display_text(),
            repo_id: report.repo_id,
            repair_id: report.repair_id,
            repair_guard_workdir: report.repair_guard_workdir,
            message: report.message,
            actions: report.actions,
            time: SystemTime::now(),
            count: 1,
        }
    }

    pub(crate) fn matches_report(&self, report: &ErrorReport) -> bool {
        self.repo_id == report.repo_id
            && self.repair_id == report.repair_id
            && self.repair_guard_workdir == report.repair_guard_workdir
            && self.message == report.message
    }

    pub(crate) fn repeat(&mut self, report: ErrorReport) {
        debug_assert!(self.matches_report(&report));
        self.count = self.count.saturating_add(1);
        self.time = SystemTime::now();
        self.text = report.display_text();
        if !report.actions.is_empty() {
            self.actions = report.actions;
        }
    }

    /// Everything the dialog shows, for the clipboard.
    pub(crate) fn details_for_copy(&self) -> String {
        let mut out = self.text.summary.clone();
        if let Some(command) = &self.text.command {
            out.push_str("\n\n");
            out.push_str(command);
        }
        if let Some(details) = &self.text.details {
            out.push_str("\n\n");
            out.push_str(details);
        }
        out
    }
}

/// An error message split the way `format_failure_summary` writes one: a
/// first paragraph, then 4-space-indented blocks with the `git` command and
/// its output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ErrorText {
    /// The first paragraph, e.g. "Push failed".
    pub(crate) summary: String,
    /// The first indented block that is a `git` command, unindented.
    pub(crate) command: Option<String>,
    /// The rest, unindented, with runs of blank lines collapsed.
    pub(crate) details: Option<String>,
}

impl ErrorText {
    pub(crate) fn parse(message: &str) -> Self {
        let lines = message.trim_matches('\n').lines().collect::<Vec<_>>();
        let is_code = |line: &str| line.starts_with("    ");
        let summary_end = lines
            .iter()
            .position(|line| line.trim().is_empty() || is_code(line))
            .unwrap_or(lines.len());
        let summary = lines[..summary_end]
            .iter()
            .map(|line| line.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let summary = summary.trim_end_matches(':').trim_end().to_string();

        let mut command = None;
        let mut rest = Vec::new();
        let mut ix = summary_end;
        while ix < lines.len() {
            let line = lines[ix];
            let starts_command = command.is_none()
                && is_code(line)
                && line.trim_start().starts_with("git ")
                && (ix == 0 || !is_code(lines[ix - 1]));
            if starts_command {
                let start = ix;
                while ix < lines.len() && is_code(lines[ix]) {
                    ix += 1;
                }
                command = Some(
                    lines[start..ix]
                        .iter()
                        .map(|line| &line[4..])
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
                continue;
            }
            rest.push(line.strip_prefix("    ").unwrap_or(line));
            ix += 1;
        }

        let mut details = String::new();
        let mut blank_run = false;
        for line in rest {
            let blank = line.trim().is_empty();
            if blank && (blank_run || details.is_empty()) {
                blank_run = true;
                continue;
            }
            if !details.is_empty() {
                details.push('\n');
            }
            details.push_str(line);
            blank_run = blank;
        }
        let details = details.trim_end().to_string();

        if summary.is_empty() {
            // A message that starts with output: lead with its first line.
            let mut body = details.lines();
            let first = body.next().unwrap_or_default().trim().to_string();
            let remainder = body.collect::<Vec<_>>().join("\n").trim().to_string();
            return Self {
                summary: first,
                command,
                details: (!remainder.is_empty()).then_some(remainder),
            };
        }
        Self {
            summary,
            command,
            details: (!details.is_empty()).then_some(details),
        }
    }

    /// One line under the summary in the toast: where the output starts,
    /// past any fetch transcript a failed pull leads with.
    pub(crate) fn preview(&self) -> Option<&str> {
        let lines: Vec<&str> = self
            .details
            .as_deref()?
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        // The "From <remote>" header is translated, so it is recognized by
        // the ref-update line that follows it.
        let transcript = |ix: usize| {
            is_ref_update(lines[ix]) || lines.get(ix + 1).is_some_and(|next| is_ref_update(next))
        };
        let first = *lines.first()?;
        Some(
            (0..lines.len())
                .find(|&ix| !transcript(ix))
                .map_or(first, |ix| lines[ix]),
        )
    }
}

/// A `git fetch` ref-update line such as `* branch dev -> FETCH_HEAD`.
/// Rejections (`! [rejected] …`) are the failure itself and are kept.
fn is_ref_update(line: &str) -> bool {
    if !line.contains(" -> ") {
        return false;
    }
    let flag = line.split_whitespace().next().unwrap_or_default();
    matches!(flag, "*" | "+" | "-" | "=" | "t") || flag.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_git_command_splits_into_summary_command_and_output() {
        let text = ErrorText::parse(
            "Push failed:\n\n    git push origin main\n\n     ! [rejected] main -> main (fetch first)\n    error: failed to push some refs",
        );
        assert_eq!(text.summary, "Push failed");
        assert_eq!(text.command.as_deref(), Some("git push origin main"));
        assert_eq!(
            text.details.as_deref(),
            Some(" ! [rejected] main -> main (fetch first)\nerror: failed to push some refs")
        );
        assert_eq!(
            text.preview(),
            Some("! [rejected] main -> main (fetch first)")
        );
    }

    #[test]
    fn a_failed_pull_previews_past_the_fetch_transcript() {
        let text = ErrorText::parse(
            "Pull failed:\n\n    git pull --no-prune\n\n    From .\n     * branch            dev        -> FETCH_HEAD\n       1a2b3c4..5d6e7f8  main -> origin/main\n    error: Your local changes would be overwritten by merge",
        );
        assert_eq!(
            text.preview(),
            Some("error: Your local changes would be overwritten by merge")
        );

        // Nothing past the transcript: show where the output starts.
        let text = ErrorText::parse("Pull failed:\n\n    git pull\n\n    From .");
        assert_eq!(text.preview(), Some("From ."));
    }

    #[test]
    fn a_localized_fetch_header_is_skipped_too() {
        let text = ErrorText::parse(
            "Pull failed:\n\n    git pull\n\n    Von .\n     * branch            dev        -> FETCH_HEAD\n    Fehler: Ihre lokalen Änderungen würden überschrieben",
        );
        assert_eq!(
            text.preview(),
            Some("Fehler: Ihre lokalen Änderungen würden überschrieben")
        );
    }

    #[test]
    fn a_pull_stopped_at_conflicts_previews_what_to_do() {
        let text = ErrorText::parse(
            "Pull stopped at conflicts:\n\n    git pull --no-rebase --ff --no-prune . dev\n\n    Merge conflict in a.txt. Resolve it, then commit, or abort the merge.\n\n    CONFLICT (content): Merge conflict in a.txt\n    From .",
        );
        assert_eq!(text.summary, "Pull stopped at conflicts");
        assert_eq!(
            text.preview(),
            Some("Merge conflict in a.txt. Resolve it, then commit, or abort the merge.")
        );
    }

    #[test]
    fn a_one_line_message_is_all_summary() {
        let text = ErrorText::parse("Cannot push: no remotes configured");
        assert_eq!(
            text,
            ErrorText {
                summary: "Cannot push: no remotes configured".into(),
                command: None,
                details: None,
            }
        );
        assert_eq!(text.preview(), None);
    }

    #[test]
    fn prose_details_and_later_code_blocks_are_kept_in_order() {
        let text = ErrorText::parse(
            "Pull failed:\n\nNot possible to fast-forward.\n\n\n    hint: use --rebase\n    hint: or --no-ff",
        );
        assert_eq!(text.summary, "Pull failed");
        assert_eq!(text.command, None);
        assert_eq!(
            text.details.as_deref(),
            Some("Not possible to fast-forward.\n\nhint: use --rebase\nhint: or --no-ff")
        );
    }

    #[test]
    fn a_message_that_starts_with_output_leads_with_its_first_line() {
        let text = ErrorText::parse("    fatal: not a git repository\n    (or any parent)");
        assert_eq!(text.summary, "fatal: not a git repository");
        assert_eq!(text.details.as_deref(), Some("(or any parent)"));
    }

    #[test]
    fn repeats_count_within_the_same_repository_and_operation() {
        let mut notice = ErrorNotice::new(ErrorReport::message(Some(RepoId(3)), "boom"));
        notice.repeat(ErrorReport::message(Some(RepoId(3)), "boom"));
        assert_eq!(notice.count, 2);
        assert!(!notice.matches_report(&ErrorReport::message(Some(RepoId(4)), "boom")));
        assert!(!notice.matches_report(&ErrorReport::message(None, "boom")));
        let mut repair = ErrorReport::message(Some(RepoId(3)), "boom");
        repair.repair_id = Some(RepairNoticeId {
            lifetime: 1,
            sequence: 2,
        });
        assert!(!notice.matches_report(&repair));
        let first = ErrorNotice::new(repair.clone());
        assert!(first.matches_report(&repair));
        repair.repair_id.as_mut().unwrap().sequence += 1;
        assert!(!first.matches_report(&repair));
    }

    #[test]
    fn save_labels_name_the_encoding() {
        let save = |format| ErrorAction::SaveEditorAs {
            repo_id: RepoId(1),
            path: "a.txt".into(),
            format,
        };
        assert_eq!(
            save(TextFormat::UTF_8).label(Language::English),
            "Save as UTF-8"
        );
        assert_eq!(
            save(TextFormat {
                encoding: gitcomet_core::text_format::TextEncoding::UTF_8,
                bom: true,
            })
            .label(Language::English),
            "Save as UTF-8 with BOM"
        );
    }
}
