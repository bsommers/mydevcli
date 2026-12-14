//! Run a golden set against a snapshot and time it: the latency gate.

use std::sync::Arc;
use std::time::{Duration, Instant};

use mcli_contracts::HookEvalRequest;
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::PolicySnapshot;

pub struct Case {
    pub name: String,
    pub request: HookEvalRequest,
    /// Ids of the rules expected to report (in `warn` or `enforce`), sorted.
    pub expect: Vec<String>,
}

#[derive(Debug)]
pub struct Report {
    /// Timed evaluations.
    pub samples: usize,
    pub p50: Duration,
    pub p95: Duration,
    pub max: Duration,
    /// Cases that reported the wrong rules or were degraded.
    pub failures: Vec<String>,
}

impl Report {
    pub fn passes(&self, p95_budget: Duration) -> bool {
        self.failures.is_empty() && self.samples > 0 && self.p95 < p95_budget
    }
}

/// Evaluates every case `iterations` times, after one untimed pass in which the
/// rules compile.
pub fn run(snapshot: Arc<PolicySnapshot>, cases: &[Case], iterations: usize) -> Report {
    let limits = HostLimits {
        // Long enough to compile everything on the untimed pass.
        deadline: Duration::from_secs(5),
        ..HostLimits::default()
    };
    let host = EvaluatorHost::new(crate::evaluators(), snapshot, limits);
    let mut failures = Vec::new();
    for case in cases {
        let response = host.evaluate(case.request.clone());
        let mut found: Vec<&str> = response
            .findings
            .iter()
            .map(|f| f.rule_id.as_str())
            .collect();
        found.sort_unstable();
        found.dedup();
        if !response.degraded.is_empty() {
            failures.push(format!("{}: degraded {:?}", case.name, response.degraded));
        } else if found != case.expect {
            failures.push(format!("{}: reported {found:?}", case.name));
        }
    }
    let mut times = Vec::with_capacity(cases.len() * iterations);
    for _ in 0..iterations {
        for case in cases {
            let request = case.request.clone();
            let started = Instant::now();
            host.evaluate(request);
            times.push(started.elapsed());
        }
    }
    times.sort_unstable();
    let at = |percent: usize| {
        let rank = (times.len() * percent).div_ceil(100);
        times
            .get(rank.saturating_sub(1))
            .copied()
            .unwrap_or_default()
    };
    Report {
        samples: times.len(),
        p50: at(50),
        p95: at(95),
        max: at(100),
        failures,
    }
}
