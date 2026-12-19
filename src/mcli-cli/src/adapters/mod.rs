//! One adapter per assistant: its native hook format on one side, the v1
//! contract on the other. Adapters hold no policy.

pub mod claude_code;
pub mod git;

use std::fmt::Write;

use mcli_contracts::{HookEvalRequest, HookEvalResponse};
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
}

/// A new harness adds a line here and fixtures under `contracts/fixtures/harness/`.
pub const REGISTRY: &[Registration] = &[Registration {
    name: claude_code::NAME,
    new: |env| Box::new(claude_code::ClaudeCode::new(env)),
}];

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
