//! What an evaluator reports and the rules it is judged against.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mcli_contracts::{
    Engine, Escalation, Finding as Report, OnUnavailable, Patch, Registry, Severity, Trigger,
};
use mcli_core::{Decision, Mode};

#[derive(Debug, Clone, PartialEq)]
pub struct RulePolicy {
    /// The evaluator that runs this rule.
    pub evaluator: String,
    pub mode: Mode,
    pub on_unavailable: OnUnavailable,
    pub remediation_pattern: Option<String>,
    /// Explains the rule's findings; never changes a decision (plan 14 part A).
    pub concepts: Vec<String>,
    pub severity: Severity,
    /// Hooks that run this rule; empty means all of them.
    pub triggers: Vec<Trigger>,
    /// Lower wins when two rules patch the same range.
    pub priority: u32,
    pub bypassable: bool,
    pub downgradable: bool,
    /// What the evaluator runs; built-in checks have none.
    pub body: Option<Arc<RuleBody>>,
}

impl RulePolicy {
    pub fn runs_on(&self, trigger: Trigger) -> bool {
        self.triggers.is_empty() || self.triggers.contains(&trigger)
    }
}

/// The strictest settings: enforced, fail closed, no bypass.
impl Default for RulePolicy {
    fn default() -> Self {
        Self {
            evaluator: String::new(),
            mode: Mode::Enforce,
            on_unavailable: OnUnavailable::FailClosed,
            remediation_pattern: None,
            concepts: Vec::new(),
            severity: Severity::High,
            triggers: Vec::new(),
            priority: 100,
            bypassable: false,
            downgradable: false,
            body: None,
        }
    }
}

/// The content of a pack rule, carried with the snapshot so a rule and its
/// policy are always from the same revision.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleBody {
    pub engine: Engine,
    pub language: Option<String>,
    /// A `.scm` query, or a Wasm module.
    pub source: Vec<u8>,
    /// The text of the rule's remediation file.
    pub remediation: Option<String>,
    /// The section of an outside source the rule comes from.
    pub reference: Option<String>,
    /// The pack that supplies it, as `name@version`.
    pub pack: String,
}

/// An immutable set of rules. `BTreeMap` keeps iteration deterministic (G7).
#[derive(Debug, Clone, PartialEq)]
pub struct PolicySnapshot {
    pub revision: String,
    /// The concept registry the rules' concepts come from.
    pub ontology_revision: String,
    pub rules: BTreeMap<String, RulePolicy>,
    /// MCP servers a tool call may reach; `None` when no list is configured.
    pub approved_mcp_servers: Option<BTreeSet<String>>,
}

impl Default for PolicySnapshot {
    fn default() -> Self {
        Self {
            revision: "rev-0".into(),
            ontology_revision: Registry::builtin().revision().into(),
            rules: BTreeMap::new(),
            approved_mcp_servers: None,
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
