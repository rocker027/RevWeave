//! Read-only destinations shared by the CLI, the instance broker and the UI.
//! Never forward a revision expression or a remote URL to a repository.
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BrowserAction {
    Compare {
        from: String,
        to: String,
        pending: bool,
    },
    Commit {
        reference: String,
    },
    Worktrees,
}

impl BrowserAction {
    pub fn validate(&self, path: &Path) -> Result<(), &'static str> {
        let bytes = path.as_os_str().as_encoded_bytes();
        if bytes.is_empty()
            || bytes.contains(&0)
            || bytes.windows(3).any(|w| w == b"://")
            || (path.is_relative()
                && bytes
                    .split(|b| *b == b'/')
                    .next()
                    .is_some_and(|part| part.contains(&b':')))
        {
            return Err("Expected a local repository path.");
        }
        let valid = |name: &str| {
            !name.is_empty()
                && name.len() <= 1024
                && !name.contains(char::is_whitespace)
                && (name == "HEAD" || gitcomet_core::branch_name::is_valid_branch_name(name))
        };
        if match self {
            Self::Commit { reference } => valid(reference),
            Self::Compare { from, to, .. } => valid(from) && valid(to),
            Self::Worktrees => true,
        } {
            Ok(())
        } else {
            Err("Use a branch, tag, commit ID or HEAD. Revision expressions are unsupported.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directed_browser_only_accepts_simple_references_and_local_paths() {
        let action = |name: &str| BrowserAction::Commit {
            reference: name.into(),
        };
        for name in [
            "HEAD",
            "refs/tags/v1",
            "feature/預覽",
            "a234e12",
            "origin/main",
        ] {
            action(name)
                .validate(Path::new("path with spaces"))
                .unwrap();
        }
        for name in [
            "",
            "--help",
            "@",
            "a..b",
            "x^",
            ":/msg",
            "a:b",
            "x@{1}",
            "..",
            "a/b.lock",
            "a\nb",
            "a\0b",
            &"q".repeat(1025),
        ] {
            assert!(action(name).validate(Path::new(".")).is_err(), "{name:?}");
        }
        for path in ["", "file:///tmp/repo", "git@host:project", "x\0y"] {
            assert!(
                BrowserAction::Worktrees.validate(Path::new(path)).is_err(),
                "{path:?}"
            );
        }
    }
}
