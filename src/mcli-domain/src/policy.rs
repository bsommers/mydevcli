//! What an evaluator reports and the rules it is judged against.

use std::collections::BTreeMap;

use mcli_contracts::{Escalation, Finding as Report, OnUnavailable, Patch};
use mcli_core::{Decision, Mode};

#[derive(Debug, Clone, PartialEq)]
pub struct RulePolicy {
    /// The evaluator that runs this rule.
    pub evaluator: String,
    pub mode: Mode,
    pub on_unavailable: OnUnavailable,
    pub remediation_pattern: Option<String>,
}

/// An immutable set of rules. `BTreeMap` keeps iteration deterministic (G7).
#[derive(Debug, Clone, PartialEq)]
pub struct PolicySnapshot {
    pub revision: String,
    pub rules: BTreeMap<String, RulePolicy>,
}

impl Default for PolicySnapshot {
    fn default() -> Self {
        Self {
            revision: "rev-0".into(),
            rules: BTreeMap::new(),
        }
    }
}

/// One violation, with the decision its rule asks for when enforced.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub report: Report,
    pub verdict: Decision,
    pub patch: Option<Patch>,
    pub escalation: Option<Escalation>,
}
