//! Rule engine (plan 06): Tree-sitter and Wasm rules, patches and built-in guards.
//!
//! Every evaluator reads its rules from the request's snapshot and compiles them
//! on first use, keyed by content, so replacing the snapshot needs no rebuild.
//! A rule that cannot run makes its evaluator fail, unless the rule is in
//! `shadow`, where it must not affect anything else.

mod cache;
pub mod golden;
pub mod guard;
pub mod patch;
mod remediate;
mod shell;
mod source;
mod treesitter;
mod wasm;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use mcli_contracts::{HealthReport, HealthStatus};
use mcli_domain::host::Evaluator;
use mcli_domain::policy::PolicySnapshot;

pub use guard::GuardEvaluator;
pub use treesitter::TreeSitterEvaluator;
pub use wasm::{WasmEvaluator, WasmLimits};

/// Files larger than this are not evaluated; the response says `degraded`.
pub const MAX_CONTENT_BYTES: usize = 2 * 1024 * 1024;

/// Every evaluator this crate provides, for `EvaluatorHost::new`.
pub fn evaluators() -> Vec<Arc<dyn Evaluator>> {
    vec![
        Arc::new(TreeSitterEvaluator::default()),
        Arc::new(WasmEvaluator::default()),
        Arc::new(GuardEvaluator),
    ]
}

/// A rule of a snapshot that cannot run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    pub rule_id: String,
    pub message: String,
}

/// Compiles every rule, in rule order. Call before putting a snapshot in force.
pub fn validate(snapshot: &PolicySnapshot) -> Vec<RuleError> {
    let wasm = WasmEvaluator::default();
    snapshot
        .rules
        .iter()
        .filter_map(|(id, rule)| {
            let result = match rule.evaluator.as_str() {
                treesitter::ID => treesitter::check(rule),
                wasm::ID => wasm.check(rule),
                guard::ID => guard::check(id),
                other => Err(format!("there is no evaluator `{other}`")),
            };
            result.err().map(|message| RuleError {
                rule_id: id.clone(),
                message,
            })
        })
        .collect()
}

/// Rules that failed without failing their evaluator (G6).
#[derive(Default)]
struct Skipped(AtomicU64);

impl Skipped {
    fn count(&self, rule_id: &str) {
        self.0.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(rule = rule_id, "shadow rule could not run");
    }

    fn health(&self, evaluator: &str) -> HealthReport {
        let mut report = health(evaluator);
        report
            .counters
            .insert("shadow_rule_errors".into(), self.0.load(Ordering::Relaxed));
        report
    }
}

fn health(evaluator: &str) -> HealthReport {
    HealthReport {
        component_id: format!("evaluator/{evaluator}"),
        interface_id: None,
        status: HealthStatus::Healthy,
        reason: None,
        since: String::new(),
        counters: Default::default(),
        detail: Default::default(),
    }
}
