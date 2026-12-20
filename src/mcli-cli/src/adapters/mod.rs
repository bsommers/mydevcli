//! One adapter per assistant: its native hook format on one side, the v1
//! contract on the other. Adapters hold no policy.

pub mod claude_code;
pub mod git;

use std::fmt::Write;

use mcli_contracts::{Actor, HookEvalRequest, HookEvalResponse};
use mcli_core::Env;

/// Why the native input could not be read.
#[derive(Debug, PartialEq, Eq)]
pub struct AdapterError(pub String);

/// What the hook prints and how it exits.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AdapterOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: u8,
}

pub trait AssistantAdapter {
    fn parse(&self, stdin: &[u8]) -> Result<HookEvalRequest, AdapterError>;
    /// `note` says what became of a saved patch; it precedes the diff.
    fn render(&self, response: &HookEvalResponse, note: Option<&str>) -> AdapterOutput;
}

pub struct Registration {
    /// The `<harness>` of `ai:<harness>:pre`.
    pub name: &'static str,
    pub new: fn(&dyn Env) -> Box<dyn AssistantAdapter>,
    /// If this harness is what runs the command: its session id, if it says.
    pub running: fn(&dyn Env) -> Option<Option<String>>,
}

/// A new harness adds a line here and fixtures under `contracts/fixtures/harness/`.
pub const REGISTRY: &[Registration] = &[Registration {
    name: claude_code::NAME,
    new: |env| Box::new(claude_code::ClaudeCode::new(env)),
    running: claude_code::running,
}];

/// Who runs a verb: the assistant whose environment this is, else a person at
/// the command line. Self-declared, so it is recorded and never trusted.
pub(crate) fn actor(env: &dyn Env) -> Actor {
    let (surface, session_id) = REGISTRY
        .iter()
        .find_map(|a| Some((a.name, (a.running)(env)?)))
        .unwrap_or(("cli", None));
    // An odd id must not get the whole request refused, and so left unchecked.
    let session_id = session_id.filter(|id| {
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    Actor {
        surface: surface.into(),
        surface_version: String::new(),
        session_id,
    }
}

/// The findings, gaps and patch, one item to a line. Control characters are
/// dropped: rule text and paths reach a terminal.
pub(crate) fn describe(response: &HookEvalResponse, note: Option<&str>) -> String {
    let mut out = String::new();
    for f in &response.findings {
        let _ = write!(out, "{}: {}", clean(&f.rule_id), clean(&f.message));
        if let Some(path) = &f.path {
            let _ = write!(out, " ({}", clean(path));
            if let Some(line) = f.line {
                let _ = write!(out, ":{line}");
            }
            out.push(')');
        }
        out.push('\n');
    }
    let gaps: Vec<String> = response
        .degraded
        .iter()
        .filter(|d| {
            ![
                "agent",
                "bypassed",
                "local-config",
                "org-config",
                "repo-config",
            ]
            .contains(&d.as_str())
        })
        .map(|d| clean(d))
        .collect();
    if !gaps.is_empty() {
        let _ = writeln!(
            out,
            "unavailable, so not fully checked: {}",
            gaps.join(", ")
        );
    }
    for (mark, line) in [
        (
            "bypassed",
            "MCLI_BYPASS_REASON: bypassable rules only recorded",
        ),
        (
            "local-config",
            "config.yaml is not usable; the last good one applies",
        ),
        ("repo-config", ".mcli.yaml is not usable and was ignored"),
        (
            "org-config",
            "the organisation configuration is not fully in place; see `mcli org status`",
        ),
    ] {
        if response.degraded.iter().any(|d| d == mark) {
            let _ = writeln!(out, "{line}");
        }
    }
    if let Some(patch) = &response.patch {
        // Before the diff, which may be long enough to be cut off.
        if let Some(note) = note {
            let _ = writeln!(out, "{}", clean(note));
        }
        out.push_str("suggested patch (not applied):\n");
        for line in patch.unified_diff.lines() {
            let _ = writeln!(out, "{}", clean(line));
        }
    }
    out
}

pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect()
}
