use super::{CancellationToken, CommitId, GixRepo, Result};
use crate::util::{
    push_literal_paths, push_read_only_diff_flags, run_git_parsed_stdout_cancellable,
};
use gitcomet_core::error::{Error, ErrorKind};
use gitcomet_core::history_find::{ChangeMatch, ChangeMatchRow, ChangeQuery, ChangeResults};
use std::io::Read;

const MAX_RESULTS: usize = 200;
const MAX_BYTES: u64 = 1024 * 1024;

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::Backend(message.to_owned()))
}

fn validate(query: &ChangeQuery) -> Result<()> {
    if query.text.is_empty() || query.text.len() > 1024 || query.text.contains(['\0', '\r', '\n']) {
        return Err(invalid("Enter one line of text, up to 1 KiB."));
    }
    if let Some(path) = &query.path
        && (path.as_os_str().is_empty()
            || path.as_os_str().len() > 4096
            || path.as_os_str().as_encoded_bytes().contains(&0)
            || !path.components().all(|part| {
                matches!(
                    part,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            }))
    {
        return Err(invalid(
            "Choose a path relative to the repository, without '..'.",
        ));
    }
    Ok(())
}

// Git -G takes a POSIX extended regex, unlike -S. Escape only the operators
// that are special outside a bracket expression.
fn literal_ere(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len());
    for ch in text.chars() {
        if r"\.^$|?*+()[{}".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern
}

impl GixRepo {
    pub(super) fn search_changes_impl(
        &self,
        query: &ChangeQuery,
        cancel: &CancellationToken,
    ) -> Result<ChangeResults> {
        cancel.check_cancelled()?;
        validate(query)?;
        let mut command = self.git_workdir_cmd();
        push_read_only_diff_flags(&mut command);
        command
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-pager",
                "--no-replace-objects",
                "log",
                "-z",
                "--format=%H%x00%s",
                "--no-patch",
                "--no-notes",
                "--no-color",
                "--no-decorate",
                "--no-show-signature",
                "--no-textconv",
                "--no-ext-diff",
                "--no-renames",
            ])
            .arg(format!("--max-count={}", MAX_RESULTS + 1))
            .arg(match query.mode {
                ChangeMatch::ChangedLines => format!("-G{}", literal_ere(&query.text)),
                ChangeMatch::OccurrenceCount => format!("-S{}", query.text),
            });
        if query.all_local_branches {
            command.arg("--branches");
        } else {
            command.arg("HEAD");
        }
        push_literal_paths(&mut command, query.path.iter());
        run_git_parsed_stdout_cancellable(command, "git log (code changes)", false, cancel, parse)
    }
}

fn parse(output: impl Read) -> Result<ChangeResults> {
    let mut bytes = Vec::new();
    output.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid(
            "Search output is too large. Narrow the path or text.",
        ));
    }
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(invalid("Incomplete change search output"));
    }
    let mut fields = bytes.split(|b| *b == 0);
    let mut rows = ChangeResults::default();
    while let Some(id) = fields.next() {
        if id.is_empty() && fields.clone().next().is_none() {
            break;
        }
        if !matches!(id.len(), 40 | 64) || !id.iter().all(u8::is_ascii_hexdigit) {
            return Err(invalid("Invalid commit in change search output"));
        }
        let subject = fields
            .next()
            .ok_or_else(|| invalid("Incomplete change search output"))?;
        if rows.commits.len() == MAX_RESULTS {
            rows.truncated = true;
            break;
        }
        rows.commits.push(ChangeMatchRow {
            id: CommitId(std::str::from_utf8(id).expect("hex id").into()),
            subject: String::from_utf8_lossy(subject)
                .chars()
                .filter(|c| !c.is_control())
                .take(280)
                .collect(),
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
