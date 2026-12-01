//! Launches Orca chat tasks for commit messages and pending merge repairs.
//!
//! The agent is started as a chat with `orca agent launch`, and its reply is
//! read back with `orca agent read` once the turn is done. The reply is
//! untrusted text for the user to review.

use super::orca_dispatcher::{OrcaCliDispatcher, parse_agent_launch, parse_installed_agents};
use gitcomet_core::worktree_finish::sanitize_assistant_message;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

/// The prompt template used until the user saves their own in Settings.
pub const DEFAULT_COMMIT_MESSAGE_PROMPT: &str = "請依據下方已暫存的變更撰寫一則 Git 提交訊息。

格式：
- 第一行是標題，採用 Conventional Commits 格式，例如 feat(ui): 新增複製按鈕，不超過 72 字元。
- 第二行空白。
- 第三行起是內文，用條列說明改了什麼與為什麼。
- 使用繁體中文（台灣用語），程式碼識別字保留英文。";

const OUTPUT_INSTRUCTION: &str =
    "只輸出提交訊息本身，不要加任何說明、前言或 Markdown 程式碼區塊，也不要修改任何檔案。";
/// Linux caps one argument at 128 KiB; Windows caps the whole command line
/// at 32,767 UTF-16 units.
#[cfg(not(windows))]
const MAX_DIFF_BYTES: usize = 100_000;
#[cfg(windows)]
const MAX_DIFF_BYTES: usize = 24_000;
const MAX_MESSAGE_CHARS: usize = 8_000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const REPLY_TIMEOUT: Duration = Duration::from_secs(300);

/// The exact pair of Git trees shown to the agent, including the base of an
/// unborn branch. File names and status entries cannot distinguish two edits
/// to the same staged file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedTrees {
    base: String,
    index: String,
}

fn git_output(workdir: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    gitcomet_core::process::git_command()
        .arg("-C")
        .arg(workdir)
        .args(args)
        .output()
        .map_err(|err| format!("git {}: {err}", args[0]))
}

fn git_text(workdir: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_output(workdir, args)?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl StagedTrees {
    pub fn read(workdir: &Path) -> Result<Self, String> {
        let index = git_text(workdir, &["write-tree"])?.trim().to_owned();
        let head = git_output(
            workdir,
            &["rev-parse", "--verify", "--quiet", "HEAD^{tree}"],
        )?;
        let base = if head.status.success() {
            String::from_utf8_lossy(&head.stdout).trim().to_owned()
        } else if head.status.code() == Some(1) {
            use gitcomet_core::domain::{CommitId, empty_tree_id_like};
            empty_tree_id_like(&CommitId(index.as_str().into()))
                .ok_or("Invalid Git tree ID")?
                .to_string()
        } else {
            return Err(String::from_utf8_lossy(&head.stderr).trim().to_owned());
        };
        Ok(Self { base, index })
    }

    fn diff(&self, workdir: &Path) -> Result<String, String> {
        let diff = git_text(
            workdir,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                &self.base,
                &self.index,
                "--",
            ],
        )?;
        if diff.trim().is_empty() {
            return Err("沒有已暫存的變更。".to_string());
        }
        Ok(diff)
    }

    pub fn check_current(&self, workdir: &Path) -> Result<(), String> {
        if *self == Self::read(workdir)? {
            Ok(())
        } else {
            Err("已暫存的變更已更新，請重新產生提交訊息。".into())
        }
    }
}

/// Reads a frozen staged diff and verifies that the reply still describes it.
pub fn generate_staged_commit_message(
    workdir: &Path,
    template: &str,
) -> Result<(String, StagedTrees), String> {
    let trees = StagedTrees::read(workdir)?;
    let prompt = build_prompt(template, &trees.diff(workdir)?, &trees);
    let message = OrcaCliDispatcher::new().request_commit_message(
        workdir,
        &prompt,
        COMMAND_TIMEOUT,
        POLL_INTERVAL,
    )?;
    trees.check_current(workdir)?;
    Ok((message, trees))
}

pub fn generate_commit_message(workdir: &Path, template: &str) -> Result<String, String> {
    generate_staged_commit_message(workdir, template).map(|(message, _)| message)
}

/// The template, the output instruction, then the staged diff, cut at
/// [`MAX_DIFF_BYTES`] so the prompt stays within the argument size limit.
fn build_prompt(template: &str, diff: &str, trees: &StagedTrees) -> String {
    let template = match template.trim() {
        "" => DEFAULT_COMMIT_MESSAGE_PROMPT,
        template => template,
    };
    let truncated = diff.len() > MAX_DIFF_BYTES;
    let diff = if truncated {
        let mut end = MAX_DIFF_BYTES;
        while !diff.is_char_boundary(end) {
            end -= 1;
        }
        &diff[..end]
    } else {
        diff
    };
    let mut prompt = format!(
        "{template}\n\n{OUTPUT_INSTRUCTION}\n\n已暫存的變更（git diff --cached）：\n{diff}"
    );
    if truncated {
        prompt.push_str(&format!(
            "\n\n（差異過長已截斷。需要完整內容時，請在工作目錄執行 git diff {} {} --。）",
            trees.base, trees.index
        ));
    }
    prompt
}

/// The reply without surrounding whitespace or a wrapping code fence.
pub(crate) fn clean_reply(reply: &str) -> String {
    let trimmed = reply.trim();
    let unfenced = trimmed
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        .map(|body| body.split_once('\n').map_or(body, |(_, rest)| rest))
        .unwrap_or(trimmed);
    sanitize_assistant_message(unfenced, MAX_MESSAGE_CHARS)
}

/// The text of the newest assistant message once the latest turn is done,
/// or an error when the agent stopped to wait for the user.
pub(crate) fn finished_reply(json: &Value) -> Result<Option<String>, String> {
    let Some(result) = json.get("result") else {
        return Ok(None);
    };
    match result.get("state").and_then(Value::as_str) {
        Some("done") => {}
        Some(state @ ("blocked" | "waiting")) => {
            return Err(format!(
                "AI agent 正在等待處理（{state}），請到 Orca 查看。"
            ));
        }
        _ => return Ok(None),
    }
    Ok(result
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .rev()
        .find(|entry| {
            entry.get("kind").and_then(Value::as_str) == Some("message")
                && entry.get("role").and_then(Value::as_str) == Some("assistant")
        })
        .and_then(|entry| entry.get("text").and_then(Value::as_str))
        .map(ToOwned::to_owned))
}

// A send receipt acknowledges mail delivery, while agent read can still expose
// the previous finished turn. Accept only the report that follows our message
// or explicitly echoes its receipt when earlier transcript entries were trimmed.
fn fresh_repair_reply(json: &Value, marker: &str) -> Result<Option<String>, String> {
    let Some(entries) = json.pointer("/result/entries").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut saw_prompt = false;
    let mut saw_report = false;
    for entry in entries {
        if entry.get("kind").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let has_marker = entry
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(marker));
        match entry.get("role").and_then(Value::as_str) {
            Some("user") => {
                saw_prompt = has_marker;
                saw_report = false;
            }
            Some("assistant") => saw_report = saw_prompt || has_marker,
            _ => {}
        }
    }
    if saw_prompt || saw_report {
        let reply = finished_reply(json)?;
        if saw_report {
            return Ok(reply.map(|text| text.replace(marker, "").trim().to_owned()));
        }
    }
    Ok(None)
}

impl OrcaCliDispatcher {
    fn request_commit_message(
        self,
        workdir: &Path,
        prompt: &str,
        command_timeout: Duration,
        poll_interval: Duration,
    ) -> Result<String, String> {
        // A read may echo the full staged diff before the assistant's message.
        let dispatcher = self.with_timeout_and_stdout_limit(command_timeout, usize::MAX);
        let selector = format!("path:{}", workdir.display());
        let agent = dispatcher.default_agent_id(&selector)?;
        let id =
            parse_agent_launch(&dispatcher.launch_chat_receipt(&selector, &agent, prompt, None)?)
                .session_id
                .ok_or_else(|| {
                    "Orca 沒有回傳 agent 的 session ID。請在 Orca 確認是否已啟動。".to_string()
                })?;
        dispatcher.read_repair_turn(&id, poll_interval, REPLY_TIMEOUT, None)
    }

    pub(super) fn launch_chat_receipt(
        &self,
        selector: &str,
        agent: &str,
        prompt: &str,
        retry: Option<&str>,
    ) -> Result<Value, String> {
        let mut launch_args = [
            "agent",
            "launch",
            "--agent",
            agent,
            "--worktree",
            selector,
            "--surface",
            "chat",
            "--prompt",
            prompt,
            "--json",
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(id) = retry {
            launch_args.extend(["--retry-launch".to_owned(), id.to_owned()]);
        }
        self.run_orca(&launch_args)
    }

    pub(super) fn read_repair_turn(
        &self,
        session_id: &str,
        poll_interval: Duration,
        timeout: Duration,
        marker: Option<&str>,
    ) -> Result<String, String> {
        let read_args = [
            "agent".to_owned(),
            "read".to_owned(),
            format!("orca_session_id:{session_id}"),
            "--limit".to_owned(),
            "5".to_owned(),
            "--json".to_owned(),
        ];
        let deadline = Instant::now() + timeout;
        loop {
            std::thread::sleep(poll_interval);
            let reply = self
                .run_orca(&read_args)
                .and_then(|json| {
                    if let Some(marker) = marker {
                        return fresh_repair_reply(&json, marker);
                    }
                    finished_reply(&json)
                })
                .map_err(|err| format!("{err} 請在 Orca 查看工作階段 {session_id}。"))?;
            if let Some(reply) = reply {
                let message = clean_reply(&reply);
                if message.is_empty() {
                    return Err("AI 沒有回傳內容。".to_string());
                }
                return Ok(message);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "等待 AI 回覆逾時（{} 秒）。請在 Orca 查看工作階段 {session_id}。",
                    timeout.as_secs()
                ));
            }
        }
    }

    pub(super) fn default_agent_id(&self, selector: &str) -> Result<String, String> {
        let args = ["agent", "installed", "--worktree", selector, "--json"].map(str::to_owned);
        let agents = parse_installed_agents(&self.run_orca(&args)?);
        agents
            .iter()
            .find(|agent| agent.is_default)
            .or_else(|| agents.first())
            .map(|agent| agent.id.clone())
            .ok_or_else(|| "Orca 找不到已安裝的 agent。".to_string())
    }

    pub(super) fn run_orca(&self, args: &[String]) -> Result<Value, String> {
        self.run_json(args, None).map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_message_uses_frozen_trees_and_detects_external_edits_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git_text(path, &["init", "-q"]).unwrap();
        std::fs::write(path.join("file"), "one\n").unwrap();
        git_text(path, &["add", "file"]).unwrap();
        let source = StagedTrees::read(path).unwrap();
        std::fs::write(path.join("file"), "two\n").unwrap();
        source.check_current(path).unwrap();
        git_text(path, &["add", "file"]).unwrap();
        assert!(source.check_current(path).is_err());
        let diff = source.diff(path).unwrap();
        assert!(diff.contains("+one"));
        assert!(!diff.contains("+two"));
    }

    #[test]
    fn build_prompt_falls_back_to_default_and_truncates_long_diffs() {
        let trees = StagedTrees {
            base: "a".repeat(40),
            index: "b".repeat(40),
        };
        let prompt = build_prompt("  ", "diff --git a/x b/x", &trees);
        assert!(prompt.starts_with(DEFAULT_COMMIT_MESSAGE_PROMPT));
        assert!(prompt.contains(OUTPUT_INSTRUCTION));
        assert!(prompt.ends_with("diff --git a/x b/x"));

        let long_diff = format!("a{}", "ж".repeat(MAX_DIFF_BYTES));
        let prompt = build_prompt("自訂模板", &long_diff, &trees);
        assert!(prompt.starts_with("自訂模板"));
        assert!(prompt.contains("差異過長已截斷"));
        assert_eq!(
            prompt.matches('ж').count(),
            (MAX_DIFF_BYTES - 1) / 'ж'.len_utf8()
        );
    }

    #[test]
    fn clean_reply_strips_whitespace_and_code_fences() {
        assert_eq!(clean_reply("  feat: x\n\nbody  "), "feat: x\n\nbody");
        assert_eq!(
            clean_reply("```text\nfeat: x\n\nbody\n```"),
            "feat: x\n\nbody"
        );
        assert_eq!(clean_reply("```\nfix: y\n```"), "fix: y");
    }

    #[test]
    fn finished_reply_waits_for_done_and_takes_the_last_assistant_message() {
        let working = serde_json::json!({
            "ok": true,
            "result": {"state": "working", "entries": [
                {"kind": "message", "role": "assistant", "text": "partial"}
            ]}
        });
        assert_eq!(finished_reply(&working), Ok(None));

        let blocked =
            serde_json::json!({"ok": true, "result": {"state": "blocked", "entries": []}});
        assert!(finished_reply(&blocked).unwrap_err().contains("blocked"));

        let done = serde_json::json!({
            "ok": true,
            "result": {"state": "done", "entries": [
                {"kind": "message", "role": "user", "text": "prompt"},
                {"kind": "message", "role": "assistant", "text": "first"},
                {"kind": "tool", "name": "Bash", "state": "completed"},
                {"kind": "message", "role": "assistant", "text": "feat: final"}
            ]}
        });
        assert_eq!(finished_reply(&done), Ok(Some("feat: final".to_string())));
    }

    #[cfg(unix)]
    fn fake_orca(dir: &Path) -> OrcaCliDispatcher {
        use std::os::unix::fs::PermissionsExt as _;

        let fake_orca = dir.join("fake-orca");
        let arg_dump = dir.join("args.txt");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" >> "{dump}"
if test -f "$0.$2.wait"; then exec sleep 5; fi
if test "$2" = read && test -f "$0.reply"; then exec cat "$0.reply"; fi
case "$2" in
  installed) printf '{{"ok":true,"result":{{"agents":[{{"id":"codex","default":false}},{{"id":"claude","default":true}}]}}}}\n' ;;
  launch) printf '{{"ok":true,"result":{{"outcome":{{"kind":"structured","sessionId":"sess_9"}}}}}}\n' ;;
  read) printf '{{"ok":true,"result":{{"state":"done","entries":[{{"kind":"message","role":"assistant","text":"feat: generated\\n\\n- body"}}]}}}}\n' ;;
esac
"#,
            dump = arg_dump.display()
        );
        std::fs::write(&fake_orca, script).expect("write fake orca");
        let mut perms = std::fs::metadata(&fake_orca).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_orca, perms).unwrap();

        OrcaCliDispatcher::with_executable(fake_orca)
    }

    #[cfg(unix)]
    #[test]
    fn fake_orca_cli_generates_message_from_launch_and_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dispatcher = fake_orca(dir.path());
        let message = dispatcher
            .request_commit_message(
                dir.path(),
                "prompt with $(touch should_not_exist)",
                COMMAND_TIMEOUT,
                Duration::ZERO,
            )
            .expect("generate via fake orca");
        assert_eq!(message, "feat: generated\n\n- body");
        assert!(!dir.path().join("should_not_exist").exists());

        let dumped =
            std::fs::read_to_string(dir.path().join("args.txt")).expect("read dumped args");
        assert!(dumped.contains("--agent\nclaude\n"));
        assert!(dumped.contains("--surface\nchat\n"));
        assert!(dumped.contains("orca_session_id:sess_9"));
    }

    #[cfg(unix)]
    #[test]
    fn commit_message_times_out_stuck_commands_and_allows_another_request() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = fake_orca(dir.path());
        for command in ["installed", "launch", "read"] {
            let marker = dir.path().join(format!("fake-orca.{command}.wait"));
            std::fs::write(&marker, "").unwrap();
            let error = dispatcher
                .clone()
                .request_commit_message(
                    dir.path(),
                    "prompt",
                    Duration::from_millis(500),
                    Duration::ZERO,
                )
                .unwrap_err();
            assert!(
                error.contains(&std::io::ErrorKind::TimedOut.to_string()),
                "{command}: {error}"
            );
            std::fs::remove_file(marker).unwrap();
        }
        let message = dispatcher
            .request_commit_message(dir.path(), "retry", COMMAND_TIMEOUT, Duration::ZERO)
            .unwrap();
        assert_eq!(message, "feat: generated\n\n- body");
    }

    #[cfg(unix)]
    #[test]
    fn commit_message_reads_a_transcript_larger_than_the_probe_limit() {
        let dir = tempfile::tempdir().unwrap();
        let dispatcher = fake_orca(dir.path());
        let json = serde_json::json!({"ok": true, "result": {"state": "done", "entries": [
            {"kind": "message", "role": "user", "text": "x".repeat(80_000)},
            {"kind": "message", "role": "assistant", "text": "feat: final"}
        ]}});
        std::fs::write(dir.path().join("fake-orca.reply"), json.to_string()).unwrap();
        let message = dispatcher
            .request_commit_message(dir.path(), "prompt", COMMAND_TIMEOUT, Duration::ZERO)
            .unwrap();
        assert_eq!(message, "feat: final");
    }
}
