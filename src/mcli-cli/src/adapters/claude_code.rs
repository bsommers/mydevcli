//! Claude Code command hooks (`PreToolUse`, `PostToolUse`), as documented at
//! https://code.claude.com/docs/en/hooks on 2026-12-13.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use mcli_contracts::{Actor, HookEvalRequest, HookEvalResponse, Payload, Trigger};
use mcli_core::{Decision, Env};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::{describe, AdapterError, AdapterOutput, AssistantAdapter};
use crate::hook::{ids, project_root};

pub const NAME: &str = "claude-code";

/// Claude Code caps `systemMessage` at 10,000 characters.
const MAX_MESSAGE: usize = 9_000;
/// Largest file read to reconstruct an `Edit`.
const MAX_FILE: u64 = mcli_contracts::MAX_DOCUMENT_BYTES as u64;
/// Exit code that makes Claude Code block the action.
const BLOCK: u8 = 2;

/// Claude Code marks the environment of the commands it runs.
pub fn running(env: &dyn Env) -> Option<Option<String>> {
    env.var("CLAUDECODE").filter(|v| !v.is_empty())?;
    Some(
        env.var("CLAUDE_CODE_SESSION_ID")
            .and_then(|id| id.into_string().ok()),
    )
}

pub struct ClaudeCode {
    /// `CLAUDE_PROJECT_DIR`: unlike `cwd`, it does not move with `cd`.
    project: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Input {
    session_id: Option<String>,
    cwd: PathBuf,
    hook_event_name: String,
    tool_name: String,
    tool_input: Map<String, Value>,
}

impl ClaudeCode {
    pub fn new(env: &dyn Env) -> Self {
        Self {
            project: env.var("CLAUDE_PROJECT_DIR").map(PathBuf::from),
        }
    }
}

impl AssistantAdapter for ClaudeCode {
    fn parse(&self, stdin: &[u8]) -> Result<HookEvalRequest, AdapterError> {
        let bad = |why: &str| AdapterError(format!("unreadable hook input: {why}"));
        // The error text could quote the input, so it is not passed on.
        let input: Input =
            serde_json::from_slice(stdin).map_err(|_| bad("not the expected JSON"))?;
        let trigger = match input.hook_event_name.as_str() {
            "PreToolUse" => Trigger::PreToolUse,
            "PostToolUse" => Trigger::PostToolUse,
            _ => return Err(bad("an event this adapter does not handle")),
        };
        if !input.cwd.is_absolute() {
            return Err(bad("cwd is not absolute"));
        }
        let project = self.project.as_deref().filter(|p| p.is_absolute());
        let root = project_root(project.unwrap_or(&input.cwd));
        let payload = file_write(&root, trigger, &input).unwrap_or_else(|| Payload::ToolCall {
            tool_name: input.tool_name.clone(),
            arguments: input.tool_input.clone(),
        });
        let (request_id, trace_id) = ids();
        Ok(HookEvalRequest {
            api_version: "v1".into(),
            request_id,
            trace_id,
            trigger,
            workspace_root: root.to_string_lossy().into_owned(),
            actor: Actor {
                surface: NAME.into(),
                // The hook input does not carry it.
                surface_version: String::new(),
                session_id: input.session_id,
            },
            payload,
        })
    }

    fn render(&self, response: &HookEvalResponse, note: Option<&str>) -> AdapterOutput {
        let text = describe(response, note);
        // Never `permissionDecision: allow`: that would skip the user's prompt.
        if response.decision != Decision::Allow {
            return AdapterOutput {
                stderr: format!("mcli did not allow this action.\n{text}"),
                code: BLOCK,
                ..Default::default()
            };
        }
        if text.is_empty() {
            return AdapterOutput::default();
        }
        let message: String = format!("mcli: {text}").chars().take(MAX_MESSAGE).collect();
        AdapterOutput {
            stdout: format!("{}\n", json!({ "systemMessage": message })),
            ..Default::default()
        }
    }
}

/// `Write` and `Edit` as the content they produce; `None` for anything else, or
/// when that content cannot be known.
fn file_write(root: &Path, trigger: Trigger, input: &Input) -> Option<Payload> {
    let text = |key: &str| input.tool_input.get(key)?.as_str();
    let file = Path::new(text("file_path")?);
    let content = match input.tool_name.as_str() {
        "Write" => text("content")?.to_string(),
        // Already applied: the file is the result.
        "Edit" if trigger == Trigger::PostToolUse => read(file)?,
        "Edit" => {
            let (old, new) = (text("old_string")?, text("new_string")?);
            let before = read(file)?;
            if old.is_empty() || !before.contains(old) {
                return None;
            }
            let all = input.tool_input.get("replace_all") == Some(&Value::Bool(true));
            let times = if all { usize::MAX } else { 1 };
            before.replacen(old, new, times)
        }
        _ => return None,
    };
    Some(Payload::FileWrite {
        path: relative(root, file),
        content,
    })
}

fn read(path: &Path) -> Option<String> {
    // Opening a pipe would block.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let read = File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .ok()?;
    (read as u64 <= MAX_FILE).then_some(text)
}

/// `file` below `root`. A file outside stays absolute, which the agent refuses:
/// the fail policy then applies.
fn relative(root: &Path, file: &Path) -> String {
    let below = file.strip_prefix(root).map(Path::to_path_buf).ok();
    // `root` is canonical; the path may reach it through a symlink.
    let below = below.or_else(|| {
        let existing = file.ancestors().skip(1).find(|a| a.is_dir())?;
        let rest = file.strip_prefix(existing).ok()?;
        let real = existing.canonicalize().ok()?.join(rest);
        real.strip_prefix(root).map(Path::to_path_buf).ok()
    });
    below
        .as_deref()
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned()
}
