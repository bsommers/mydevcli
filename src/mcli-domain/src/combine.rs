//! Turn findings into one response. Pure.

use std::cmp::Ordering;

use mcli_contracts::{Finding as Report, HookEvalResponse};
use mcli_core::{Decision, Mode};

use crate::policy::{Finding, PolicySnapshot};

/// `request_id` and `degraded` are left empty for the caller to fill.
///
/// A finding of an unknown rule is enforced. When several findings ask for the
/// final decision, the first in output order that carries its patch or
/// escalation decides.
pub fn combine(findings: &[Finding], snapshot: &PolicySnapshot) -> HookEvalResponse {
    let mode_of = |f: &Finding| {
        snapshot
            .rules
            .get(&f.report.rule_id)
            .map_or(Mode::Enforce, |rule| rule.mode)
    };
    let mut shown: Vec<(Mode, &Finding)> = findings
        .iter()
        .map(|f| (mode_of(f), f))
        .filter(|(mode, _)| *mode >= Mode::Warn)
        .collect();
    shown.sort_by(|a, b| order(a.1, b.1));

    let enforced = || {
        shown
            .iter()
            .filter(|(mode, _)| *mode == Mode::Enforce)
            .map(|(_, f)| *f)
    };
    let decision = enforced()
        // A patch that is not there cannot be applied, so the violation stands.
        .map(|f| match f.verdict {
            Decision::Patch if f.patch.is_none() => Decision::Deny,
            verdict => verdict,
        })
        .max()
        .unwrap_or(Decision::Allow);
    let carries_payload = |f: &&Finding| match decision {
        Decision::Patch => f.patch.is_some(),
        Decision::Escalate => f.escalation.is_some(),
        Decision::Allow | Decision::Deny => true,
    };
    let deciders = || enforced().filter(|f| f.verdict == decision);
    let decider = (decision != Decision::Allow)
        .then(|| {
            deciders()
                .find(carries_payload)
                .or_else(|| deciders().next())
        })
        .flatten();

    // A denial still shows a fix that one of its violations has (06-TC-05).
    let patch = match decision {
        Decision::Patch | Decision::Deny => enforced()
            .filter(|f| f.verdict == Decision::Patch)
            .find_map(|f| f.patch.as_ref()),
        Decision::Allow | Decision::Escalate => None,
    };

    HookEvalResponse {
        api_version: "v1".into(),
        request_id: String::new(),
        decision,
        mode: shown
            .iter()
            .map(|(mode, _)| *mode)
            .max()
            .unwrap_or(Mode::Enforce),
        findings: shown.iter().map(|(_, f)| report(f, snapshot)).collect(),
        patch: patch.cloned(),
        remediation_pattern: decider
            .and_then(|f| snapshot.rules.get(&f.report.rule_id))
            .and_then(|rule| rule.remediation_pattern.clone()),
        escalation: decider
            .filter(|_| decision == Decision::Escalate)
            .and_then(|f| f.escalation.clone()),
        degraded: Vec::new(),
        config_revision: snapshot.revision.clone(),
        ontology_revision: Some(snapshot.ontology_revision.clone()),
    }
}

/// The finding as reported, with its rule's concepts looked up.
fn report(finding: &Finding, snapshot: &PolicySnapshot) -> Report {
    let mut report = finding.report.clone();
    if let Some(rule) = snapshot.rules.get(&report.rule_id) {
        if !rule.concepts.is_empty() {
            report.concepts.clone_from(&rule.concepts);
        }
    }
    report
}

/// Total over every field, so findings that compare equal are identical (G7).
fn order(a: &Finding, b: &Finding) -> Ordering {
    fn key(f: &Finding) -> impl Ord + '_ {
        let r = &f.report;
        (
            (&r.rule_id, &r.path, r.line, &r.message, &r.concepts),
            (r.severity as u8, f.verdict),
            f.patch.as_ref().map(|p| (&p.unified_diff, &p.base_sha256)),
            f.escalation
                .as_ref()
                .map(|e| (&e.mediation_id, &e.payload_sha256)),
        )
    }
    key(a).cmp(&key(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::RulePolicy;
    use mcli_contracts::{Escalation, Finding as Report, OnUnavailable, Patch, Severity};
    use mcli_core::{Decision, Mode};

    const MODES: [Mode; 4] = [Mode::Off, Mode::Shadow, Mode::Warn, Mode::Enforce];
    const VERDICTS: [Decision; 4] = [
        Decision::Allow,
        Decision::Patch,
        Decision::Escalate,
        Decision::Deny,
    ];

    fn snapshot(rules: &[(&str, Mode)]) -> PolicySnapshot {
        PolicySnapshot {
            revision: "rev-7".into(),
            rules: rules
                .iter()
                .map(|(id, mode)| {
                    let rule = RulePolicy {
                        evaluator: "e".into(),
                        mode: *mode,
                        on_unavailable: OnUnavailable::Skip,
                        remediation_pattern: Some(format!("pattern/{id}")),
                        concepts: Vec::new(),
                        ..RulePolicy::default()
                    };
                    (id.to_string(), rule)
                })
                .collect(),
            ..PolicySnapshot::default()
        }
    }

    fn patch(tag: &str) -> Patch {
        Patch {
            unified_diff: format!("diff {tag}"),
            base_sha256: format!("sha {tag}"),
        }
    }

    fn escalation(tag: &str) -> Escalation {
        Escalation {
            mediation_id: format!("med {tag}"),
            payload_sha256: format!("sha {tag}"),
        }
    }

    fn finding(rule: &str, verdict: Decision) -> Finding {
        Finding {
            report: Report {
                rule_id: rule.into(),
                severity: Severity::High,
                message: "m".into(),
                path: Some("a.rs".into()),
                line: Some(1),
                concepts: Vec::new(),
            },
            verdict,
            patch: (verdict == Decision::Patch).then(|| patch(rule)),
            escalation: (verdict == Decision::Escalate).then(|| escalation(rule)),
        }
    }

    fn rule_ids(r: &HookEvalResponse) -> Vec<&str> {
        r.findings.iter().map(|f| f.rule_id.as_str()).collect()
    }

    fn permutations(items: &[Finding]) -> Vec<Vec<Finding>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        let mut out = Vec::new();
        for i in 0..items.len() {
            let mut rest = items.to_vec();
            let head = rest.remove(i);
            for mut tail in permutations(&rest) {
                tail.insert(0, head.clone());
                out.push(tail);
            }
        }
        out
    }

    #[test]
    fn no_findings_allows() {
        let r = combine(&[], &snapshot(&[]));
        assert_eq!(r.api_version, "v1");
        assert_eq!(r.request_id, "");
        assert_eq!(r.decision, Decision::Allow);
        assert_eq!(r.mode, Mode::Enforce);
        assert!(r.findings.is_empty() && r.degraded.is_empty());
        assert_eq!(r.patch, None);
        assert_eq!(r.escalation, None);
        assert_eq!(r.remediation_pattern, None);
        assert_eq!(r.config_revision, "rev-7");
    }

    #[test]
    fn every_mode_with_every_verdict() {
        for mode in MODES {
            for verdict in VERDICTS {
                let r = combine(&[finding("r", verdict)], &snapshot(&[("r", mode)]));
                let shown = mode >= Mode::Warn;
                let enforced = mode == Mode::Enforce;
                let ctx = format!("{mode:?} {verdict:?}");
                let expected = if enforced { verdict } else { Decision::Allow };
                assert_eq!(r.decision, expected, "{ctx}");
                assert_eq!(r.findings.len(), usize::from(shown), "{ctx}");
                assert_eq!(r.mode, if shown { mode } else { Mode::Enforce }, "{ctx}");
                assert_eq!(r.patch.is_some(), expected == Decision::Patch, "{ctx}");
                assert_eq!(
                    r.escalation.is_some(),
                    expected == Decision::Escalate,
                    "{ctx}"
                );
                assert_eq!(
                    r.remediation_pattern.is_some(),
                    expected != Decision::Allow,
                    "{ctx}"
                );
            }
        }
    }

    #[test]
    fn unknown_rule_is_enforced_without_pattern() {
        let r = combine(&[finding("x", Decision::Deny)], &snapshot(&[]));
        assert_eq!(r.decision, Decision::Deny);
        assert_eq!(r.mode, Mode::Enforce);
        assert_eq!(rule_ids(&r), ["x"]);
        assert_eq!(r.remediation_pattern, None);
    }

    #[test]
    fn most_severe_enforced_verdict_wins() {
        let snap = snapshot(&[("a", Mode::Enforce), ("b", Mode::Enforce)]);
        for x in VERDICTS {
            for y in VERDICTS {
                let r = combine(&[finding("a", x), finding("b", y)], &snap);
                assert_eq!(r.decision, x.max(y), "{x:?} {y:?}");
                let fixable = x == Decision::Patch || y == Decision::Patch;
                let shows = matches!(x.max(y), Decision::Patch | Decision::Deny);
                assert_eq!(r.patch.is_some(), fixable && shows, "{x:?} {y:?}");
                assert_eq!(r.escalation.is_some(), x.max(y) == Decision::Escalate);
                let decider = if y > x { "b" } else { "a" };
                let pattern = (x.max(y) != Decision::Allow).then(|| format!("pattern/{decider}"));
                assert_eq!(r.remediation_pattern, pattern, "{x:?} {y:?}");
            }
        }
    }

    #[test]
    fn mixed_modes() {
        let snap = snapshot(&[
            ("off", Mode::Off),
            ("shadow", Mode::Shadow),
            ("warn", Mode::Warn),
            ("enforce", Mode::Enforce),
        ]);
        let r = combine(
            &[
                finding("warn", Decision::Deny),
                finding("shadow", Decision::Deny),
                finding("off", Decision::Deny),
                finding("enforce", Decision::Patch),
            ],
            &snap,
        );
        assert_eq!(rule_ids(&r), ["enforce", "warn"]);
        assert_eq!(r.decision, Decision::Patch);
        assert_eq!(r.mode, Mode::Enforce);
        assert_eq!(r.patch, Some(patch("enforce")));
        assert_eq!(r.remediation_pattern.as_deref(), Some("pattern/enforce"));

        let r = combine(
            &[
                finding("shadow", Decision::Deny),
                finding("warn", Decision::Deny),
            ],
            &snap,
        );
        assert_eq!(r.decision, Decision::Allow);
        assert_eq!(r.mode, Mode::Warn);
        assert_eq!(rule_ids(&r), ["warn"]);
    }

    #[test]
    fn findings_sort_by_rule_path_line_message() {
        let at = |rule: &str, path: Option<&str>, line, message: &str| {
            let mut f = finding(rule, Decision::Deny);
            f.report.path = path.map(Into::into);
            f.report.line = line;
            f.report.message = message.into();
            f
        };
        let sorted = [
            at("a", None, None, "z"),
            at("a", Some("a"), Some(2), "z"),
            at("a", Some("a"), Some(10), "a"),
            at("a", Some("a"), Some(10), "b"),
            at("a", Some("b"), Some(1), "a"),
            at("b", None, None, "a"),
        ];
        let mut input = sorted.to_vec();
        input.reverse();
        let r = combine(&input, &snapshot(&[]));
        let expected: Vec<_> = sorted.iter().map(|f| f.report.clone()).collect();
        assert_eq!(r.findings, expected);
    }

    // 03-TC-11
    #[test]
    fn output_is_independent_of_input_order() {
        let base = finding("r", Decision::Patch);
        // Each differs from `base` only in one field outside the primary sort key.
        let mut severity = base.clone();
        severity.report.severity = Severity::Low;
        let mut diff = base.clone();
        diff.patch = Some(patch("other"));
        let mut sha = base.clone();
        sha.patch = Some(Patch {
            base_sha256: "0".into(),
            ..patch("r")
        });
        let mut bare = base.clone();
        bare.patch = None;
        let esc = finding("r", Decision::Escalate);
        let mut esc_other = esc.clone();
        esc_other.escalation = Some(escalation("other"));
        let mut esc_sha = esc.clone();
        esc_sha.escalation = Some(Escalation {
            payload_sha256: "0".into(),
            ..escalation("r")
        });
        let snap = snapshot(&[("r", Mode::Enforce)]);
        for set in [
            vec![base.clone(), severity, diff, sha, bare],
            vec![esc, esc_other, esc_sha, base],
        ] {
            let first = serde_json::to_string(&combine(&set, &snap)).unwrap();
            for p in permutations(&set) {
                assert_eq!(serde_json::to_string(&combine(&p, &snap)).unwrap(), first);
            }
        }
    }

    #[test]
    fn decider_prefers_a_finding_that_carries_the_payload() {
        let mut bare = finding("a", Decision::Escalate);
        bare.escalation = None;
        let r = combine(
            &[bare, finding("b", Decision::Escalate)],
            &snapshot(&[("b", Mode::Enforce)]),
        );
        assert_eq!(r.decision, Decision::Escalate);
        assert!(r.escalation.is_some());
        assert_eq!(r.remediation_pattern.as_deref(), Some("pattern/b"));
    }

    // One fixable violation does not excuse an unfixable one.
    #[test]
    fn one_missing_patch_among_several_denies() {
        let mut bare = finding("a", Decision::Patch);
        bare.patch = None;
        let r = combine(&[bare, finding("b", Decision::Patch)], &snapshot(&[]));
        assert_eq!(r.decision, Decision::Deny);
        assert_eq!(r.patch, Some(patch("b")));
    }

    #[test]
    fn reproduces_the_golden_response() {
        let mut golden: HookEvalResponse = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/golden/response.json"
        ))
        .unwrap();
        golden.request_id.clear();
        let input = Finding {
            report: golden.findings[0].clone(),
            verdict: Decision::Patch,
            patch: golden.patch.clone(),
            escalation: None,
        };
        let mut snap = snapshot(&[("sec/no-raw-sql", Mode::Enforce)]);
        snap.revision = "rev-0".into();
        snap.rules
            .get_mut("sec/no-raw-sql")
            .unwrap()
            .remediation_pattern = None;
        assert_eq!(combine(&[input], &snap), golden);
    }

    // 14-TC-09: concepts explain a finding and change nothing else.
    #[test]
    fn findings_take_their_rules_concepts_without_changing_the_decision() {
        let mut snap = snapshot(&[("a", Mode::Enforce)]);
        let found = [finding("a", Decision::Deny), finding("x", Decision::Deny)];
        let plain = combine(&found, &snap);
        snap.rules.get_mut("a").unwrap().concepts = vec!["sec:sql-injection".into()];
        let mut tagged = combine(&found, &snap);
        assert_eq!(tagged.findings[0].concepts, ["sec:sql-injection"]);
        assert!(tagged.findings[1].concepts.is_empty());
        assert_eq!(
            tagged.ontology_revision.as_deref(),
            Some(mcli_contracts::Registry::builtin().revision())
        );
        tagged.findings[0].concepts.clear();
        assert_eq!(tagged, plain);
    }

    // A violation must not pass because its fix is missing.
    #[test]
    fn a_patch_verdict_without_a_patch_denies() {
        let snap = snapshot(&[("a", Mode::Enforce)]);
        let found = Finding {
            report: Report {
                rule_id: "a".into(),
                severity: Severity::High,
                message: "m".into(),
                path: None,
                line: None,
                concepts: Vec::new(),
            },
            verdict: Decision::Patch,
            patch: None,
            escalation: None,
        };
        let out = combine(&[found], &snap);
        assert_eq!(out.decision, Decision::Deny);
        assert!(out.patch.is_none());
    }
}
