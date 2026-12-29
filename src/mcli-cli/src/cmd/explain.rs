//! `mcli explain` (plan 24): one rule in force, as the agent sees it.

use std::fmt::Write;

use mcli_agent::client::Failure;
use mcli_contracts::{Explanation, VerbResult};
use mcli_core::{Env, McliHome};
use mcli_domain::verbs;
use serde_json::Value;

use super::config::{encode, request};
use crate::{exit, hook, Outcome};

/// The answer's explanation and gaps, or why there is none and the exit code.
type Asked = (Result<Explanation, String>, Vec<String>, u8);

fn ask(env: &dyn Env, rule_id: &str) -> Asked {
    let failed = |why: String, code| (Err(why), Vec::new(), code);
    let home = match McliHome::resolve(env) {
        Ok(home) => home,
        Err(e) => return failed(e.to_string(), exit::FAILED),
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => return failed(format!("cannot tell where this runs: {e}"), exit::FAILED),
    };
    let root = hook::worktree(&cwd);
    let target = format!(
        "/v1/rules?id={}&workspace={}",
        encode(rule_id),
        encode(&root.to_string_lossy())
    );
    let mut answer = match request(&home, "GET", &target, b"") {
        Ok(answer) => answer,
        Err(Failure::Refused(why)) => return failed(why, exit::FAILED),
        Err(Failure::Unreachable(why)) => {
            let why = format!("the agent did not answer: {why}");
            return failed(why, exit::UNAVAILABLE);
        }
    };
    let degraded = serde_json::from_value(answer["degraded"].take()).unwrap_or_default();
    match serde_json::from_value::<Option<Explanation>>(answer["explanation"].take()) {
        Ok(Some(explanation)) => (Ok(explanation), degraded, exit::OK),
        Ok(None) => (
            Err(format!("no rule {rule_id:?} is in force")),
            degraded,
            exit::FAILED,
        ),
        Err(e) => failed(
            format!("the agent's answer is not usable: {e}"),
            exit::FAILED,
        ),
    }
}

/// A pack's text on the terminal: no control characters but line breaks.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect()
}

/// The contract's word for a value.
fn word(value: &impl serde::Serialize) -> String {
    let value = serde_json::to_value(value).unwrap_or(Value::Null);
    value.as_str().unwrap_or_default().to_owned()
}

fn describe(result: &VerbResult, e: &Explanation) -> String {
    let one_line = |text: &str| clean(text).replace('\n', " ");
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut out = format!("{}\n", one_line(&e.rule_id));
    let _ = writeln!(out, "  severity: {}", word(&e.severity));
    let _ = writeln!(out, "  mode: {}", word(&e.mode));
    let triggers: Vec<String> = e.triggers.iter().map(word).collect();
    let _ = writeln!(
        out,
        "  runs on: {}",
        match triggers.is_empty() {
            true => "every hook".into(),
            false => triggers.join(", "),
        }
    );
    let _ = writeln!(out, "  if it cannot run: {}", word(&e.on_unavailable));
    let _ = writeln!(out, "  bypassable: {}", yes(e.bypassable));
    let _ = writeln!(out, "  downgradable: {}", yes(e.downgradable));
    for (field, layer) in &e.set_by {
        let _ = writeln!(out, "  {field} set by: {}", one_line(layer));
    }
    for c in &e.concepts {
        let _ = write!(out, "  about: {} ({})", one_line(&c.label), one_line(&c.id));
        if let Some(url) = &c.source {
            let _ = write!(out, " {}", one_line(url));
        }
        out.push('\n');
    }
    let from = e.pack.as_deref().map_or("built into mcli".into(), one_line);
    let _ = writeln!(out, "  from: {from}");
    if let Some(reference) = &e.reference {
        let _ = writeln!(out, "  source: {}", one_line(reference));
    }
    if let Some(remediation) = &e.remediation {
        out.push_str("  how to fix:\n");
        for line in clean(remediation).lines() {
            let _ = writeln!(out, "    {line}");
        }
    }
    if let Some(pattern) = &e.remediation_pattern {
        let _ = writeln!(out, "  approved pattern: {}", one_line(pattern));
    }
    if !result.degraded.is_empty() {
        let _ = writeln!(
            out,
            "not taken into account: {}",
            result.degraded.join(", ")
        );
    }
    out
}

pub(super) fn run(env: &dyn Env, rule_id: &str, json: bool) -> Outcome {
    let (found, degraded, code) = ask(env, rule_id);
    let result = verbs::explained(found, degraded);
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if json {
        // Strings, numbers and booleans only: serialising cannot fail.
        stdout = serde_json::to_string(&result).unwrap_or_default();
        stdout.push('\n');
    } else if let Some(explanation) = &result.explanation {
        stdout = describe(&result, explanation);
    } else if let Some(why) = &result.error {
        stderr = format!("error: {}\n", clean(why));
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
