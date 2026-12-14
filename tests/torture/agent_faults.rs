//! 03-TC-07 and 03-TC-11: faulty evaluators never break the host.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mcli_contracts::{
    Actor, Finding as Report, HealthReport, HealthStatus, HookEvalRequest, HookEvalResponse,
    OnUnavailable, Payload, Severity, Trigger,
};
use mcli_core::{Decision, Mode};
use mcli_domain::host::{EvalContext, EvalError, Evaluator, EvaluatorHost, HostLimits};
use mcli_domain::policy::{Finding, PolicySnapshot, RulePolicy};

const SECRET: &str = "s3cret-content";
const DEADLINE: Duration = Duration::from_millis(300);

/// Held shut while an evaluator should hang.
#[derive(Default)]
struct Gate(Mutex<bool>, Condvar);

impl Gate {
    fn open(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_all();
    }
    fn wait(&self) {
        let guard = self.0.lock().unwrap();
        drop(self.1.wait_while(guard, |open| !*open).unwrap());
    }
}

/// Misbehaves according to the file content, `fault:ids`; `*` faults every evaluator.
struct Faulty {
    id: &'static str,
    gate: Arc<Gate>,
    calls: AtomicUsize,
    /// While set, `health` blocks on the gate.
    stuck_health: AtomicBool,
    health_calls: AtomicUsize,
}

impl Evaluator for Faulty {
    fn id(&self) -> &str {
        self.id
    }

    fn evaluate(
        &self,
        req: &HookEvalRequest,
        _ctx: &EvalContext,
    ) -> Result<Vec<Finding>, EvalError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let Payload::FileWrite { content, .. } = &req.payload else {
            return Ok(Vec::new());
        };
        match content.split_once(':') {
            Some((fault, target))
                if target == "*"
                    || target
                        .split(':')
                        .next()
                        .unwrap_or("")
                        .split(',')
                        .any(|t| t == self.id) =>
            {
                match fault {
                    "panic" => panic!("boom"),
                    "error" => Err(EvalError(content.clone())),
                    "hang" => {
                        self.gate.wait();
                        Ok(Vec::new())
                    }
                    _ => Ok(Vec::new()),
                }
            }
            Some(("find", _)) => Ok(vec![Finding {
                report: Report {
                    rule_id: format!("{}/fail_closed", self.id),
                    severity: Severity::Low,
                    message: "found".into(),
                    path: None,
                    line: None,
                    concepts: Vec::new(),
                },
                verdict: Decision::Deny,
                patch: None,
                escalation: None,
            }]),
            _ => Ok(Vec::new()),
        }
    }

    fn health(&self) -> HealthReport {
        self.health_calls.fetch_add(1, Ordering::SeqCst);
        if self.stuck_health.load(Ordering::SeqCst) {
            self.gate.wait();
        }
        HealthReport {
            component_id: format!("evaluator/{}", self.id),
            interface_id: None,
            status: HealthStatus::Healthy,
            reason: None,
            since: "2026-01-01T00:00:00Z".into(),
            counters: BTreeMap::new(),
            detail: Default::default(),
        }
    }
}

fn evaluator(id: &'static str) -> Arc<Faulty> {
    Arc::new(Faulty {
        id,
        gate: Arc::default(),
        calls: AtomicUsize::new(0),
        stuck_health: AtomicBool::new(false),
        health_calls: AtomicUsize::new(0),
    })
}

fn rule(evaluator: &str, mode: Mode, on_unavailable: OnUnavailable) -> RulePolicy {
    RulePolicy {
        evaluator: evaluator.into(),
        mode,
        on_unavailable,
        remediation_pattern: None,
        concepts: Vec::new(),
        ..RulePolicy::default()
    }
}

fn snapshot(rules: &[(&str, RulePolicy)]) -> Arc<PolicySnapshot> {
    Arc::new(PolicySnapshot {
        ontology_revision: "sha256:test".into(),
        revision: "rev-1".into(),
        rules: rules
            .iter()
            .map(|(id, r)| (id.to_string(), r.clone()))
            .collect(),
        approved_mcp_servers: None,
    })
}

fn host(
    evaluators: &[&Arc<Faulty>],
    rules: &[(&str, RulePolicy)],
    workers: usize,
) -> EvaluatorHost {
    EvaluatorHost::new(
        evaluators
            .iter()
            .map(|e| Arc::clone(e) as Arc<dyn Evaluator>)
            .collect(),
        snapshot(rules),
        HostLimits {
            deadline: DEADLINE,
            workers,
        },
    )
}

fn request(content: &str) -> HookEvalRequest {
    HookEvalRequest {
        api_version: "v1".into(),
        request_id: "req-1".into(),
        trace_id: "trace-1".into(),
        trigger: Trigger::PreToolUse,
        workspace_root: "/w".into(),
        actor: Actor {
            surface: "test".into(),
            surface_version: "1".into(),
            session_id: None,
        },
        payload: Payload::FileWrite {
            path: "a.rs".into(),
            content: content.into(),
        },
    }
}

fn listed(response: &HookEvalResponse) -> Vec<&str> {
    response
        .findings
        .iter()
        .map(|f| f.rule_id.as_str())
        .collect()
}

fn counter(host: &EvaluatorHost, component: &str, name: &str) -> u64 {
    host.health()
        .into_iter()
        .find(|r| r.component_id == component)
        .unwrap_or_else(|| panic!("no report for {component}"))
        .counters[name]
}

fn all_policies() -> Vec<(&'static str, RulePolicy)> {
    use OnUnavailable::*;
    vec![
        ("a/fail_closed", rule("a", Mode::Enforce, FailClosed)),
        ("a/use_cached", rule("a", Mode::Enforce, UseCached)),
        ("a/warn", rule("a", Mode::Enforce, Warn)),
        ("a/skip", rule("a", Mode::Enforce, Skip)),
        ("a/off", rule("a", Mode::Off, FailClosed)),
        ("a/shadow", rule("a", Mode::Shadow, FailClosed)),
        ("a/warn_mode", rule("a", Mode::Warn, FailClosed)),
    ]
}

// 03-TC-07
#[test]
fn a_faulty_evaluator_gets_its_fallback_and_the_next_request_is_normal() {
    for fault in ["panic:a", "error:a", "hang:a"] {
        let a = evaluator("a");
        let host = host(&[&a], &all_policies(), 4);
        let content = fault.to_string();

        let started = Instant::now();
        let response = host.evaluate(request(&content));
        assert!(
            started.elapsed() < DEADLINE + Duration::from_secs(2),
            "{fault}"
        );
        assert_eq!(response.request_id, "req-1", "{fault}");
        assert_eq!(response.degraded, ["a"], "{fault}");
        assert_eq!(response.decision, Decision::Deny, "{fault}");
        assert_eq!(
            listed(&response),
            ["a/fail_closed", "a/use_cached", "a/warn", "a/warn_mode"],
            "{fault}"
        );

        a.gate.open();
        let next = host.evaluate(request("clean"));
        assert_eq!(next.decision, Decision::Allow, "{fault}");
        assert!(next.degraded.is_empty(), "{fault}");
        assert!(next.findings.is_empty(), "{fault}");
    }
}

#[test]
fn only_enforced_fail_closed_rules_change_the_decision() {
    use OnUnavailable::*;
    let a = evaluator("a");
    let rules = [
        ("a/warn", rule("a", Mode::Enforce, Warn)),
        ("a/skip", rule("a", Mode::Enforce, Skip)),
        ("a/off", rule("a", Mode::Off, FailClosed)),
        ("a/shadow", rule("a", Mode::Shadow, FailClosed)),
        ("a/warn_mode", rule("a", Mode::Warn, FailClosed)),
    ];
    let response = host(&[&a], &rules, 4).evaluate(request("panic:a"));
    assert_eq!(response.decision, Decision::Allow);
    assert_eq!(listed(&response), ["a/warn", "a/warn_mode"]);
    assert_eq!(response.degraded, ["a"]);
}

#[test]
fn degraded_is_sorted_names_rule_less_evaluators_and_carries_no_content() {
    let (z, b) = (evaluator("z"), evaluator("b"));
    let response = host(&[&z, &b], &[], 4).evaluate(request("error:*"));
    assert_eq!(response.degraded, ["b", "z"]);
    assert_eq!(response.decision, Decision::Allow);

    let a = evaluator("a");
    let rules = [(
        "a/fail_closed",
        rule("a", Mode::Enforce, OnUnavailable::FailClosed),
    )];
    let response = host(&[&a], &rules, 4).evaluate(request(&format!("error:a:{SECRET}")));
    assert_eq!(response.degraded, ["a"]);
    assert!(!serde_json::to_string(&response).unwrap().contains(SECRET));
}

#[test]
fn a_rule_whose_evaluator_is_not_registered_is_unavailable() {
    let rules = [
        (
            "g/r",
            rule("ghost", Mode::Enforce, OnUnavailable::FailClosed),
        ),
        (
            "o/r",
            rule("off-only", Mode::Off, OnUnavailable::FailClosed),
        ),
    ];
    let response = host(&[], &rules, 4).evaluate(request("clean"));
    assert_eq!(response.decision, Decision::Deny);
    assert_eq!(response.degraded, ["ghost"]);
}

#[test]
fn a_hung_evaluator_does_not_starve_the_others() {
    let (a, b) = (evaluator("a"), evaluator("b"));
    let host = host(&[&a, &b], &all_policies(), 2);
    for _ in 0..3 {
        let response = host.evaluate(request("hang:a"));
        assert_eq!(response.degraded, ["a"]);
    }
    assert_eq!(b.calls.load(Ordering::SeqCst), 3);
    assert_eq!(a.calls.load(Ordering::SeqCst), 1, "a keeps only its share");
    a.gate.open();
}

#[test]
fn several_hung_evaluators_leave_a_healthy_one_its_share() {
    let (a, b, c) = (evaluator("a"), evaluator("b"), evaluator("c"));
    let host = host(&[&a, &b, &c], &[], 6);
    for _ in 0..4 {
        let response = host.evaluate(request("hang:a,b"));
        assert_eq!(response.degraded, ["a", "b"]);
    }
    assert_eq!(c.calls.load(Ordering::SeqCst), 4);
    a.gate.open();
    b.gate.open();
}

#[test]
fn a_hung_health_check_is_unhealthy_and_not_repeated() {
    let (a, b) = (evaluator("a"), evaluator("b"));
    a.stuck_health.store(true, Ordering::SeqCst);
    let host = Arc::new(host(&[&a, &b], &[], 4));
    for _ in 0..3 {
        let (sender, reports) = mpsc::channel();
        let asked = Arc::clone(&host);
        thread::spawn(move || sender.send(asked.health()));
        let reports = reports
            .recv_timeout(Duration::from_secs(3))
            .expect("health() blocked");
        assert_eq!(reports[0].component_id, "evaluator/a");
        assert_eq!(reports[0].status, HealthStatus::Unhealthy);
        assert_eq!(reports[0].reason.as_deref(), Some("health check timed out"));
        assert_eq!(reports[1].status, HealthStatus::Healthy);
    }
    assert_eq!(a.health_calls.load(Ordering::SeqCst), 1, "one in flight");

    a.stuck_health.store(false, Ordering::SeqCst);
    a.gate.open();
    let started = Instant::now();
    while host.health()[0].status != HealthStatus::Healthy {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_past_deadline_falls_back_without_running_anything() {
    let a = evaluator("a");
    let host = host(&[&a], &all_policies(), 4);
    let past = Instant::now() - Duration::from_millis(1);
    let response = host.evaluate_by(request("clean"), past);
    assert_eq!(response.decision, Decision::Deny);
    assert_eq!(response.degraded, ["a"]);
    assert_eq!(counter(&host, "evaluator-host", "running"), 0);
    assert_eq!(counter(&host, "evaluator-host", "leaked_workers"), 0);
    assert_eq!(a.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn exhausted_workers_count_as_overrun_and_recover() {
    let a = evaluator("a");
    let host = host(&[&a], &all_policies(), 2);
    for _ in 0..2 {
        host.evaluate(request("hang:a"));
    }
    assert_eq!(counter(&host, "evaluator-host", "leaked_workers"), 2);

    let response = host.evaluate(request("clean"));
    assert_eq!(response.degraded, ["a"]);
    assert_eq!(response.decision, Decision::Deny);
    assert_eq!(a.calls.load(Ordering::SeqCst), 2, "no third thread");
    assert_eq!(counter(&host, "evaluator/a", "timeouts"), 3);
    assert_eq!(host.health()[1].status, HealthStatus::Unhealthy);

    a.gate.open();
    let started = Instant::now();
    while counter(&host, "evaluator-host", "leaked_workers") > 0 {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(host.evaluate(request("clean")).degraded.is_empty());
}

#[test]
fn concurrent_requests_share_a_small_pool() {
    let (a, b, c) = (evaluator("a"), evaluator("b"), evaluator("c"));
    let host = EvaluatorHost::new(
        vec![a, b, c],
        snapshot(&[]),
        HostLimits {
            deadline: Duration::from_secs(10),
            workers: 2,
        },
    );
    thread::scope(|scope| {
        for _ in 0..50 {
            scope.spawn(|| assert!(host.evaluate(request("clean")).degraded.is_empty()));
        }
    });
}

#[test]
fn health_reports_match_the_schema() {
    let (a, odd) = (evaluator("a"), evaluator("not ok!"));
    let host = host(&[&a, &odd], &[], 4);
    host.evaluate(request("panic:a"));
    let reports = host.health();
    assert_eq!(reports.len(), 3);
    assert_eq!(counter(&host, "evaluator/a", "failures"), 1);
    assert_eq!(counter(&host, "evaluator-host", "failures"), 1);

    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../contracts/schemas/component-health.json"
    ))
    .unwrap();
    for report in reports {
        let value = serde_json::to_value(&report).unwrap();
        let object = value.as_object().unwrap();
        for required in schema["required"].as_array().unwrap() {
            assert!(object.contains_key(required.as_str().unwrap()));
        }
        for key in object.keys() {
            assert!(schema["properties"].get(key).is_some(), "{key}");
        }
        let id = &report.component_id;
        assert!(
            id.split('/').all(|part| {
                part.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
            }),
            "{id}"
        );
        assert!(!report.since.is_empty());
    }
}

// 03-TC-11
#[test]
fn the_same_request_twice_gives_identical_bytes() {
    let (a, b) = (evaluator("a"), evaluator("b"));
    let mut rules = all_policies();
    rules.push((
        "b/fail_closed",
        rule("b", Mode::Enforce, OnUnavailable::FailClosed),
    ));
    let host = host(&[&a, &b], &rules, 4);
    for content in ["find:", "panic:a", "error:*"] {
        let once = serde_json::to_vec(&host.evaluate(request(content))).unwrap();
        let twice = serde_json::to_vec(&host.evaluate(request(content))).unwrap();
        assert_eq!(once, twice, "{content}");
    }
}

// Plan 06: a rule that does not run on a hook cannot fail it.
#[test]
fn an_unavailable_rule_only_counts_on_its_triggers() {
    let pre_push = RulePolicy {
        triggers: vec![mcli_contracts::Trigger::PrePush],
        ..rule("absent", Mode::Enforce, OnUnavailable::FailClosed)
    };
    let host = EvaluatorHost::new(
        Vec::new(),
        snapshot(&[("r", pre_push)]),
        HostLimits::default(),
    );
    let mut req = request("x");
    req.trigger = mcli_contracts::Trigger::PreToolUse;
    let response = host.evaluate(req);
    assert_eq!(response.decision, Decision::Allow);
    assert!(response.degraded.is_empty());

    let mut req = request("x");
    req.trigger = mcli_contracts::Trigger::PrePush;
    assert_eq!(host.evaluate(req).decision, Decision::Deny);
}
