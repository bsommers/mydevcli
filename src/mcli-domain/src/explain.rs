//! Why a rule applies, and where it comes from (plan 24, `explain`).

use std::collections::BTreeMap;

use mcli_contracts::{ExplainedConcept, Explanation, Registry, RuleMode};
use mcli_core::Mode;

use crate::policy::RulePolicy;

/// `set_by` names the layer behind each field of `rule` that a layer set.
pub fn explain(
    rule_id: &str,
    rule: &RulePolicy,
    set_by: BTreeMap<String, String>,
    registry: &Registry,
) -> Explanation {
    let body = rule.body.as_deref();
    let concept = |id: &String| {
        let known = registry.get(id);
        ExplainedConcept {
            id: id.clone(),
            label: known.map_or_else(|| id.clone(), |c| c.label.clone()),
            source: known.and_then(|c| c.source.url.clone()),
        }
    };
    Explanation {
        rule_id: rule_id.to_owned(),
        severity: rule.severity,
        mode: match rule.mode {
            Mode::Off => RuleMode::Off,
            Mode::Shadow => RuleMode::Shadow,
            Mode::Warn => RuleMode::Warn,
            Mode::Enforce => RuleMode::Enforce,
        },
        on_unavailable: rule.on_unavailable,
        bypassable: rule.bypassable,
        downgradable: rule.downgradable,
        triggers: rule.triggers.clone(),
        set_by,
        pack: body.map(|b| b.pack.clone()),
        reference: body.and_then(|b| b.reference.clone()),
        concepts: rule.concepts.iter().map(concept).collect(),
        remediation: body.and_then(|b| b.remediation.clone()),
        remediation_pattern: rule.remediation_pattern.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concepts_are_worded_and_unknown_ones_kept() {
        let registry = Registry::builtin();
        let known = registry
            .concepts()
            .next()
            .expect("the registry has concepts");
        let rule = RulePolicy {
            concepts: vec![known.id.clone(), "x:unknown".into()],
            ..RulePolicy::default()
        };
        let said = explain("r", &rule, BTreeMap::new(), registry);
        assert_eq!(said.concepts[0].label, known.label);
        assert_eq!(said.concepts[1].label, "x:unknown");
        assert_eq!(said.pack, None);
    }
}
