//! `mcli report`: the local stores behind the port of `mcli_domain::verbs`, and
//! the rendering. Local only: it reads files here and sends nothing.

use std::time::{Duration, SystemTime};

use clap::ValueEnum;
use mcli_agent::lineage as agent_lineage;
use mcli_core::{Env, McliHome};
use mcli_domain::verbs::{self, Evidence, Lineage, ReportInput, ReportKind, Totals};

use crate::adapters::{clean, git};
use crate::{exit, hook, Outcome};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Kind {
    Summary,
    Findings,
    Provenance,
    Architecture,
}

/// `30m`, `24h` or `7d`; nothing longer than ten years.
pub fn age(text: &str) -> Result<u64, String> {
    let bad = || format!("{text:?} is not an age such as 30m, 24h or 7d");
    let unit = text.chars().last().ok_or_else(bad)?;
    let each = match unit {
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return Err(bad()),
    };
    let n: u64 = text[..text.len() - 1].parse().map_err(|_| bad())?;
    let secs = n.checked_mul(each).filter(|s| *s <= 3_650 * 86_400);
    secs.filter(|s| *s > 0).ok_or_else(bad)
}

struct Local<'a> {
    home: &'a McliHome,
    /// The worktree root, if this runs in one.
    root: Option<String>,
}

fn list(
    counters: &std::collections::BTreeMap<String, u64>,
    prefix: &str,
    names: &[&str],
) -> Vec<(String, u64)> {
    names
        .iter()
        .map(|n| {
            (
                n.to_string(),
                counters.get(&format!("{prefix}{n}")).copied().unwrap_or(0),
            )
        })
        .collect()
}

impl Evidence for Local<'_> {
    fn repo_id(&self) -> Result<Option<String>, String> {
        let Some(root) = &self.root else {
            return Ok(None);
        };
        let keys = mcli_telemetry::local_keys(self.home).map_err(|e| e.to_string())?;
        Ok(keys.map(|k| k.repo_id(root)))
    }

    fn totals(&self) -> Result<Option<Totals>, String> {
        let stats = mcli_telemetry::stats(self.home).map_err(|e| e.to_string())?;
        if stats.counters.is_empty() {
            return Ok(None);
        }
        let c = &stats.counters;
        let count = |n: &str| c.get(n).copied().unwrap_or(0);
        Ok(Some(Totals {
            events: count("events_total"),
            hooks: count("hook_evaluations_total"),
            dropped: count("dropped_events_total"),
            rejected: count("rejected_events_total"),
            decisions: list(c, "decision_", &["allow", "patch", "escalate", "deny"]),
            modes: list(c, "mode_", &["shadow", "warn", "enforce"]),
        }))
    }

    fn lineage(&self, since_secs: Option<u64>) -> Result<Option<Lineage>, String> {
        let store = agent_lineage::open_existing(self.home).map_err(|e| e.to_string())?;
        let Some(store) = store else {
            return Ok(None);
        };
        let now = SystemTime::now();
        let since = since_secs.map(|s| now - Duration::from_secs(s));
        let fail = |e: mcli_lineage::LineageError| e.to_string();
        let summary = store.summary(since).map_err(fail)?;
        let pruned = store.last_prune().map_err(fail)?;
        Ok(Some(Lineage {
            activities: summary.activities,
            outcomes: summary.outcomes,
            rules: summary.rules,
            lost: agent_lineage::missed(self.home) + store.gap_count().map_err(fail)?,
            pruned_before_secs: pruned
                .and_then(|p| now.duration_since(p.older_than).ok())
                .map(|d| d.as_secs()),
        }))
    }
}

pub(super) fn run(env: &dyn Env, kind: Kind, since: Option<u64>, json: bool) -> Outcome {
    let done = match McliHome::resolve(env) {
        Ok(home) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let root =
                git::in_worktree(&cwd).then(|| hook::worktree(&cwd).to_string_lossy().into_owned());
            let kind = match kind {
                Kind::Summary => ReportKind::Summary,
                Kind::Findings => ReportKind::Findings,
                Kind::Provenance => ReportKind::Provenance,
                Kind::Architecture => ReportKind::Architecture,
            };
            let input = ReportInput {
                kind,
                since_secs: since,
            };
            verbs::report(&Local { home: &home, root }, &input)
        }
        Err(e) => verbs::report_failed(e.to_string()),
    };
    let result = done.result;
    let code = match result.error {
        Some(_) => exit::FAILED,
        None => exit::OK,
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if json {
        stdout = serde_json::to_string(&result).unwrap_or_default();
        stdout.push('\n');
    } else if let Some(why) = &result.error {
        stderr = format!("error: {}\n", clean(why));
    } else {
        for action in &result.actions {
            stdout.push_str(&format!("{}: {}\n", action.action, clean(&action.detail)));
        }
        for gap in &result.degraded {
            stdout.push_str(&format!("missing or partial: {}\n", clean(gap)));
        }
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
