//! 14-TC-11: attaching concepts costs under 1 ms at p95.

use std::time::{Duration, Instant};

use mcli_contracts::{Finding as Report, Severity};
use mcli_core::{Decision, Mode};
use mcli_domain::combine::combine;
use mcli_domain::policy::{Finding, PolicySnapshot, RulePolicy};

fn p95(findings: &[Finding], snapshot: &PolicySnapshot) -> Duration {
    let mut took: Vec<Duration> = (0..200)
        .map(|_| {
            let started = Instant::now();
            std::hint::black_box(combine(findings, snapshot));
            started.elapsed()
        })
        .collect();
    took.sort();
    took[took.len() * 95 / 100]
}

#[test]
fn concept_tables_add_under_a_millisecond() {
    let snapshot = |concepts: &[&str]| PolicySnapshot {
        rules: (0..1000)
            .map(|i| {
                let rule = RulePolicy {
                    evaluator: "e".into(),
                    mode: Mode::Enforce,
                    on_unavailable: mcli_contracts::OnUnavailable::Skip,
                    remediation_pattern: None,
                    concepts: concepts.iter().map(|c| c.to_string()).collect(),
                    ..RulePolicy::default()
                };
                (format!("r{i}"), rule)
            })
            .collect(),
        ..PolicySnapshot::default()
    };
    let findings: Vec<Finding> = (0..100)
        .map(|i| Finding {
            report: Report {
                rule_id: format!("r{i}"),
                severity: Severity::High,
                message: "m".into(),
                path: None,
                line: None,
                concepts: Vec::new(),
            },
            verdict: Decision::Deny,
            patch: None,
            escalation: None,
        })
        .collect();
    let without = p95(&findings, &snapshot(&[]));
    let with = p95(&findings, &snapshot(&["sec:sql-injection"; 4]));
    assert!(
        with.saturating_sub(without) < Duration::from_millis(1),
        "{without:?} -> {with:?}"
    );
}
