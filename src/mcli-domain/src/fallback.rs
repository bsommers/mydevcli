//! What a shim does when no rule ran: the agent is down or refused the request.
//! Pure; reading and writing the policy file is an adapter's job.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mcli_contracts::{Finding, HookEvalResponse, Severity};
use mcli_core::{Decision, Mode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailAction {
    Warn,
    FailClosed,
}

/// Which workspaces fail closed. A workspace takes the class of its nearest
/// listed ancestor, else `standard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailPolicy {
    pub classes: BTreeMap<String, FailAction>,
    pub workspaces: BTreeMap<PathBuf, String>,
}

pub const STANDARD: &str = "standard";

impl Default for FailPolicy {
    /// Nothing is signed yet: standard repos warn, ones marked critical do not.
    fn default() -> Self {
        Self {
            classes: [
                (STANDARD.to_string(), FailAction::Warn),
                ("critical".to_string(), FailAction::FailClosed),
            ]
            .into(),
            workspaces: BTreeMap::new(),
        }
    }
}

impl FailPolicy {
    /// Used when the policy exists but cannot be read.
    pub fn closed() -> Self {
        Self {
            classes: BTreeMap::new(),
            workspaces: BTreeMap::new(),
        }
    }

    fn of_class(&self, class: &str) -> FailAction {
        let action = self.classes.get(class).copied();
        action.unwrap_or(FailAction::FailClosed)
    }

    pub fn action(&self, workspace: &Path) -> FailAction {
        let class = workspace
            .ancestors()
            .find_map(|dir| self.workspaces.get(dir))
            .map_or(STANDARD, String::as_str);
        self.of_class(class)
    }

    /// Whether any workspace would be blocked.
    pub fn can_fail_closed(&self) -> bool {
        self.workspaces
            .values()
            .map(String::as_str)
            .chain([STANDARD])
            .any(|class| self.of_class(class) == FailAction::FailClosed)
    }
}

/// The response that stands in when no rule ran. `request_id` is left empty.
pub fn unchecked(action: FailAction, why: &str) -> HookEvalResponse {
    let (decision, severity) = match action {
        FailAction::Warn => (Decision::Allow, Severity::Medium),
        FailAction::FailClosed => (Decision::Deny, Severity::High),
    };
    HookEvalResponse {
        api_version: "v1".into(),
        request_id: String::new(),
        decision,
        mode: Mode::Enforce,
        findings: vec![Finding {
            rule_id: "mcli/fail-policy".into(),
            severity,
            message: format!("no rule was checked: {why}"),
            path: None,
            line: None,
            concepts: Vec::new(),
        }],
        patch: None,
        remediation_pattern: None,
        escalation: None,
        degraded: vec!["agent".into()],
        config_revision: String::new(),
        // No snapshot was consulted.
        ontology_revision: None,
    }
}

/// Add to `response` that part of the action went unchecked; never loosens it.
pub fn also_unchecked(response: &mut HookEvalResponse, action: FailAction, what: &str) {
    let mut missed = unchecked(action, "");
    missed.findings[0].message = format!("not checked: {what}");
    response.decision = response.decision.max(missed.decision);
    response.findings.append(&mut missed.findings);
    if !response.degraded.iter().any(|d| d == "agent") {
        response.degraded.append(&mut missed.degraded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> FailPolicy {
        FailPolicy {
            classes: [
                ("standard".to_string(), FailAction::Warn),
                ("critical".to_string(), FailAction::FailClosed),
            ]
            .into(),
            workspaces: [
                (PathBuf::from("/w/bank"), "critical".to_string()),
                (PathBuf::from("/w/bank/sandbox"), "standard".to_string()),
                (PathBuf::from("/w/odd"), "unheard-of".to_string()),
            ]
            .into(),
        }
    }

    // 04-TC-07
    #[test]
    fn the_nearest_listed_ancestor_sets_the_class() {
        for (path, action) in [
            ("/w/shop", FailAction::Warn),
            ("/w/bank", FailAction::FailClosed),
            ("/w/bank/src", FailAction::FailClosed),
            ("/w/bank/sandbox/x", FailAction::Warn),
            ("/w/banker", FailAction::Warn),
            // A class without an action is not a licence.
            ("/w/odd", FailAction::FailClosed),
        ] {
            assert_eq!(policy().action(Path::new(path)), action, "{path}");
        }
        assert!(policy().can_fail_closed());
        assert!(!FailPolicy::default().can_fail_closed());
    }

    #[test]
    fn the_stand_in_response_says_that_nothing_was_checked() {
        for (action, decision) in [
            (FailAction::Warn, Decision::Allow),
            (FailAction::FailClosed, Decision::Deny),
        ] {
            let r = unchecked(action, "the agent is not reachable");
            assert_eq!(r.decision, decision);
            assert_eq!(r.degraded, ["agent"]);
            assert_eq!(r.findings.len(), 1);
            assert!(r.findings[0].message.contains("the agent is not reachable"));
        }
    }

    #[test]
    fn a_partial_miss_tightens_and_never_loosens() {
        let mut denied = unchecked(FailAction::FailClosed, "x");
        also_unchecked(&mut denied, FailAction::Warn, "link");
        assert_eq!(denied.decision, Decision::Deny);
        assert_eq!(denied.degraded, ["agent"]);
        assert!(denied.findings[1].message.contains("not checked: link"));
        let mut allowed = unchecked(FailAction::Warn, "x");
        also_unchecked(&mut allowed, FailAction::FailClosed, "link");
        assert_eq!(allowed.decision, Decision::Deny);
    }
}
