//! Built-in checks that are not about code: reading secret files, and calling
//! MCP servers that are not approved. Shell inspection is best effort; it is
//! not a sandbox.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mcli_contracts::{
    Finding as Report, HealthReport, HookEvalRequest, OnUnavailable, Payload, Severity, Trigger,
};
use mcli_core::{Decision, Mode};
use mcli_domain::host::{EvalContext, EvalError, Evaluator};
use mcli_domain::policy::{Finding, RulePolicy};
use serde_json::{Map, Value};

use crate::shell;

pub(crate) const ID: &str = "guard";
pub const SECRET_RULE: &str = "guard/secret-file-read";
pub const MCP_RULE: &str = "guard/unapproved-mcp-server";

/// Names a shell glob is tried against.
const SECRET_NAMES: &[&str] = &[
    ".env",
    ".env.local",
    ".env.production",
    ".env.development",
    ".envrc",
    "prod.env",
    "id_rsa",
    "id_ed25519",
    "server.pem",
    "server.key",
    ".netrc",
    ".npmrc",
];

/// The guard rules, to merge into a snapshot. They ship in `shadow`.
pub fn builtin_rules() -> BTreeMap<String, RulePolicy> {
    [
        (SECRET_RULE, Severity::Critical),
        (MCP_RULE, Severity::High),
    ]
    .into_iter()
    .map(|(id, severity)| {
        let rule = RulePolicy {
            evaluator: ID.into(),
            mode: Mode::Shadow,
            on_unavailable: OnUnavailable::FailClosed,
            concepts: vec!["sec:control".into()],
            severity,
            triggers: vec![Trigger::PreToolUse],
            ..RulePolicy::default()
        };
        (id.to_owned(), rule)
    })
    .collect()
}

pub(crate) fn check(rule_id: &str) -> Result<(), String> {
    if matches!(rule_id, SECRET_RULE | MCP_RULE) {
        Ok(())
    } else {
        Err("there is no such built-in check".into())
    }
}

/// Whether a file of this name holds secrets.
fn secret_name(path: &Path) -> bool {
    let lower = |name: Option<&std::ffi::OsStr>| {
        name.and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let name = lower(path.file_name());
    let parent = lower(path.parent().and_then(Path::file_name));
    let template = [".example", ".sample", ".template", ".dist", ".defaults"]
        .iter()
        .any(|end| name.ends_with(end));
    if template {
        return false;
    }
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || matches!(
            name.as_str(),
            ".envrc" | ".netrc" | ".npmrc" | ".pypirc" | ".git-credentials"
        )
        || matches!(
            name.as_str(),
            "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519"
        )
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|end| name.ends_with(end))
        || matches!(
            name.as_str(),
            "secrets.yaml" | "secrets.yml" | "secrets.json" | "secrets.toml"
        )
        || (name == "credentials" && parent == ".aws")
        || (name == "environ" && path.starts_with("/proc"))
}

/// Shell glob matching of one file name: `*`, `?` and `[...]`.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    // As in shells, a wildcard does not match a leading dot.
    if name.first() == Some(&b'.') && pattern.first() != Some(&b'.') {
        return false;
    }
    // Reachable positions in `name`, so no pattern can backtrack badly.
    let mut at = vec![false; name.len() + 1];
    at[0] = true;
    let mut p = 0;
    while p < pattern.len() {
        let mut next = vec![false; name.len() + 1];
        let close = (pattern[p] == b'[')
            .then(|| pattern.iter().skip(p + 2).position(|&c| c == b']'))
            .flatten()
            .map(|i| i + p + 2);
        if pattern[p] == b'*' {
            let mut seen = false;
            for i in 0..=name.len() {
                seen |= at[i];
                next[i] = seen;
            }
        } else {
            for i in (0..name.len()).filter(|&i| at[i]) {
                next[i + 1] = match close {
                    Some(end) => in_class(&pattern[p + 1..end], name[i]),
                    None => pattern[p] == b'?' || pattern[p] == name[i],
                };
            }
        }
        p = close.unwrap_or(p) + 1;
        at = next;
    }
    at[name.len()]
}

fn in_class(mut class: &[u8], c: u8) -> bool {
    let negated = matches!(class.first(), Some(b'!' | b'^'));
    if negated {
        class = &class[1..];
    }
    let mut hit = false;
    let mut i = 0;
    while i < class.len() {
        if i + 2 < class.len() && class[i + 1] == b'-' {
            hit |= (class[i]..=class[i + 2]).contains(&c);
            i += 3;
        } else {
            hit |= class[i] == c;
            i += 1;
        }
    }
    hit != negated
}

/// Whether reading `word`, from `cwd`, reads a secret: by its own name, by what
/// a glob in it can match, or by the file a link leads to.
fn reads_secret(word: &str, cwd: &Path) -> bool {
    let word = word.strip_prefix("file://").unwrap_or(word);
    let word = ["${PWD}/", "$PWD/", "$(pwd)/"]
        .iter()
        .find_map(|p| word.strip_prefix(p))
        .unwrap_or(word);
    if word.is_empty() || word.contains('\0') {
        return false;
    }
    let path = Path::new(word);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.contains(['*', '?', '[']) {
        let pattern = name.to_ascii_lowercase();
        // `*` or `*.*` name everything; only a pattern that singles files out counts.
        if !pattern.starts_with('.') && pattern.bytes().all(|b| b"*?.".contains(&b)) {
            return false;
        }
        return SECRET_NAMES
            .iter()
            .any(|secret| glob(pattern.as_bytes(), secret.as_bytes()));
    }
    if secret_name(path) {
        return true;
    }
    let full = match word.strip_prefix("~/") {
        Some(rest) => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(rest),
            None => return false,
        },
        None => cwd.join(path),
    };
    full.canonicalize().is_ok_and(|real| secret_name(&real))
}

/// The first secret a tool call would read.
fn secret_read(tool: &str, arguments: &Map<String, Value>, root: &Path) -> Option<String> {
    // These put nothing of a file's content in front of the assistant.
    if matches!(tool, "Write" | "Glob" | "LS") {
        return None;
    }
    for (key, value) in arguments {
        let words: Vec<&str> = match value {
            Value::String(s) => vec![s],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => continue,
        };
        let found = match key.as_str() {
            "file_path" | "path" | "paths" | "filepath" | "filename" | "file" | "files"
            | "notebook_path" | "uri" | "glob" | "include" => words
                .into_iter()
                .find(|w| reads_secret(w, root))
                .map(str::to_owned),
            "command" | "cmd" | "script" => {
                // A list is an argument vector: each element is one word.
                let line = match value {
                    Value::Array(_) => words.iter().map(|w| shell::quote(w)).collect::<Vec<_>>(),
                    _ => words.iter().map(|w| w.to_string()).collect(),
                }
                .join(" ");
                shell::reads(&line, root)
                    .into_iter()
                    .find(|(word, cwd)| reads_secret(word, cwd))
                    .map(|(word, _)| word)
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The server of an `mcp__<server>__<tool>` name.
fn mcp_server(tool: &str) -> Option<&str> {
    let rest = tool.strip_prefix("mcp__")?;
    Some(rest.split_once("__").map_or(rest, |(server, _)| server))
}

/// Server names as assistants spell them in tool names.
fn normalized(server: &str) -> String {
    server
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn approved(server: &str, list: &BTreeSet<String>) -> bool {
    let server = normalized(server);
    list.iter().any(|a| normalized(a) == server)
}

#[derive(Debug, Default)]
pub struct GuardEvaluator;

impl Evaluator for GuardEvaluator {
    fn id(&self) -> &str {
        ID
    }

    fn evaluate(
        &self,
        req: &HookEvalRequest,
        ctx: &EvalContext,
    ) -> Result<Vec<Finding>, EvalError> {
        let Payload::ToolCall {
            tool_name,
            arguments,
        } = &req.payload
        else {
            return Ok(Vec::new());
        };
        let active = |id: &str| {
            ctx.snapshot
                .rules
                .get(id)
                .filter(|r| r.evaluator == ID && r.mode != Mode::Off && r.runs_on(req.trigger))
        };
        let mut findings = Vec::new();
        let mut report = |id: &str, rule: &RulePolicy, message: String, path: Option<String>| {
            findings.push(Finding {
                report: Report {
                    rule_id: id.to_owned(),
                    severity: rule.severity,
                    message,
                    path,
                    line: None,
                    concepts: rule.concepts.clone(),
                },
                verdict: Decision::Deny,
                patch: None,
                escalation: None,
            });
        };
        if let Some(rule) = active(SECRET_RULE) {
            if let Some(path) = secret_read(tool_name, arguments, Path::new(&req.workspace_root)) {
                report(
                    SECRET_RULE,
                    rule,
                    "reads a secret file into assistant context".into(),
                    Some(path),
                );
            }
        }
        if let (Some(rule), Some(list)) = (active(MCP_RULE), &ctx.snapshot.approved_mcp_servers) {
            if let Some(server) = mcp_server(tool_name).filter(|s| !approved(s, list)) {
                let message = format!("MCP server `{server}` is not on the approved list");
                report(MCP_RULE, rule, message, None);
            }
        }
        Ok(findings)
    }

    fn health(&self) -> HealthReport {
        crate::health(ID)
    }
}
