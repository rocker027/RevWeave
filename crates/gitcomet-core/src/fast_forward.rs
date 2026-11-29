//! Verify the exact checkout and both commits before repairing or resuming a fast-forward.
use crate::domain::FastForwardContext;
use crate::error::{Error, ErrorKind};
use crate::path_utils::{canonicalize_or_original, resolved_git_dir};
use crate::services::{CancellationToken, Result};
use std::path::Path;
use std::process::Output;
use std::time::Duration;

fn changed() -> Error {
    Error::new(ErrorKind::Unsupported(
        "The fast-forward source, destination, or checkout has changed. Review the graph again.",
    ))
}

fn probe(workdir: &Path, args: &[&str]) -> Result<Output> {
    let mut command = crate::process::git_command();
    command.arg("-C").arg(workdir).args(args);
    Ok(crate::process::probe_output(
        command,
        Duration::from_secs(30),
        &CancellationToken::new(),
    )?)
}

impl FastForwardContext {
    pub fn verify(&self, workdir: &Path) -> Result<()> {
        if canonicalize_or_original(workdir.to_owned()) != self.workdir {
            return Err(changed());
        }
        let git_dir = resolved_git_dir(workdir).ok_or_else(changed)?;
        if [
            "MERGE_HEAD",
            "rebase-merge",
            "rebase-apply",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "sequencer",
        ]
        .iter()
        .any(|marker| git_dir.join(marker).exists())
        {
            return Err(changed());
        }
        self.verify_branch(workdir)?;
        let stash = probe(
            workdir,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "MERGE_AUTOSTASH^{commit}",
            ],
        )?;
        match (stash.status.code(), &self.merge_autostash) {
            (Some(1), None) => {}
            (Some(0), Some(expected))
                if std::str::from_utf8(&stash.stdout).ok().map(str::trim_end)
                    == Some(expected.as_ref()) => {}
            _ => return Err(changed()),
        }
        for (reference, tip) in [
            ("HEAD", &self.head),
            (self.reference.as_str(), &self.incoming),
        ] {
            let output = probe(
                workdir,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{reference}^{{commit}}"),
                ],
            )?;
            if !output.status.success()
                || std::str::from_utf8(&output.stdout).ok().map(str::trim_end) != Some(tip.as_ref())
            {
                return Err(changed());
            }
        }
        if self.head == self.incoming
            || !probe(
                workdir,
                &[
                    "merge-base",
                    "--is-ancestor",
                    self.head.as_ref(),
                    self.incoming.as_ref(),
                ],
            )?
            .status
            .success()
        {
            return Err(changed());
        }
        Ok(())
    }

    pub fn verify_branch(&self, workdir: &Path) -> Result<()> {
        let branch = probe(workdir, &["symbolic-ref", "--quiet", "HEAD"])?;
        match (&self.head_branch, branch.status.code()) {
            (None, Some(1)) => {}
            (Some(expected), Some(0))
                if std::str::from_utf8(&branch.stdout).ok().map(str::trim_end)
                    == Some(expected.as_str()) => {}
            _ => return Err(changed()),
        }
        Ok(())
    }
}
