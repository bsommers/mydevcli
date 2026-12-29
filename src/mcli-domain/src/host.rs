//! Run evaluators under a deadline, isolating their failures.
//!
//! Each evaluator call runs on its own thread and holds one of `workers` slots
//! until the thread ends, so a hung evaluator keeps its slot after the request
//! has given up on it. Each evaluator is capped at an equal share of `workers`
//! (at least one), so no set of hung ones can take another's share.
//!
//! Health checks run on their own threads, at most one per evaluator.

use std::collections::{BTreeSet, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use mcli_contracts::{
    Finding as Report, HealthReport, HealthStatus, HookEvalRequest, HookEvalResponse,
    OnUnavailable, Severity, Trigger,
};
use mcli_core::{Clock, Decision, Mode, SystemClock};

use crate::policy::{Finding, PolicySnapshot};

#[derive(Debug)]
pub struct EvalError(pub String);

pub struct EvalContext {
    pub deadline: Instant,
    pub snapshot: Arc<PolicySnapshot>,
}

pub trait Evaluator: Send + Sync {
    fn id(&self) -> &str;
    fn evaluate(&self, req: &HookEvalRequest, ctx: &EvalContext)
        -> Result<Vec<Finding>, EvalError>;
    fn health(&self) -> HealthReport;
}

#[derive(Debug, Clone)]
pub struct HostLimits {
    /// Per request, across all evaluators.
    pub deadline: Duration,
    /// Evaluations running at once, including ones that overran.
    pub workers: usize,
}

/// Unoptimised evaluators are several times slower, and tests run them on busy
/// machines, so debug builds get longer.
const DEADLINE: Duration = Duration::from_millis(if cfg!(debug_assertions) { 250 } else { 50 });

impl Default for HostLimits {
    fn default() -> Self {
        Self {
            deadline: DEADLINE,
            workers: 32,
        }
    }
}

/// How long `health` waits for an evaluator's own report.
const HEALTH_TIMEOUT: Duration = Duration::from_millis(100);

/// The health check in flight for one evaluator, or the last one's result.
#[derive(Default)]
struct Probe {
    state: Mutex<ProbeState>,
    finished: Condvar,
}

#[derive(Default)]
struct ProbeState {
    /// Set while a check runs: when waiting for it stops.
    running: Option<Instant>,
    completed: u64,
    /// `None` if the check panicked.
    last: Option<HealthReport>,
}

impl Probe {
    fn lock(&self) -> MutexGuard<'_, ProbeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finish(&self, report: Option<HealthReport>) {
        let mut state = self.lock();
        state.running = None;
        state.completed += 1;
        state.last = report;
        self.finished.notify_all();
    }

    /// Joins the check in flight, or starts one. Returns what to `wait` for.
    fn start(self: &Arc<Self>, evaluator: &Arc<dyn Evaluator>) -> (u64, Instant) {
        let mut state = self.lock();
        let ticket = state.completed;
        if let Some(until) = state.running {
            return (ticket, until);
        }
        let until = Instant::now() + HEALTH_TIMEOUT;
        state.running = Some(until);
        drop(state);

        let (probe, evaluator) = (Arc::clone(self), Arc::clone(evaluator));
        let spawned = thread::Builder::new()
            .name("mcli-health".into())
            .spawn(move || {
                probe.finish(catch_unwind(AssertUnwindSafe(|| evaluator.health())).ok());
            });
        if spawned.is_err() {
            // Not finished: the waiter reports it as timed out.
            self.lock().running = None;
        }
        (ticket, until)
    }

    /// The report, or why there is none.
    fn wait(&self, (ticket, until): (u64, Instant)) -> Result<HealthReport, &'static str> {
        let left = until.saturating_duration_since(Instant::now());
        let (state, _) = self
            .finished
            .wait_timeout_while(self.lock(), left, |s| s.completed == ticket)
            .unwrap_or_else(PoisonError::into_inner);
        if state.completed == ticket {
            Err("health check timed out")
        } else {
            state.last.clone().ok_or("health check panicked")
        }
    }
}

struct Slot {
    id: String,
    evaluator: Arc<dyn Evaluator>,
    failures: AtomicU64,
    timeouts: AtomicU64,
    probe: Arc<Probe>,
}

#[derive(Default)]
struct Usage {
    total: usize,
    /// Live threads per evaluator.
    running: Vec<usize>,
    /// Live threads per evaluator whose request has given up on them.
    leaked: Vec<usize>,
}

struct Pool {
    usage: Mutex<Usage>,
    /// Signalled whenever a worker thread ends.
    freed: Condvar,
}

impl Pool {
    fn lock(&self) -> MutexGuard<'_, Usage> {
        self.usage.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// State of one worker thread; both flags change only under the pool lock.
#[derive(Default)]
struct Job {
    done: AtomicBool,
    abandoned: AtomicBool,
}

/// Holds a worker slot; dropping it frees the slot.
struct Permit {
    pool: Arc<Pool>,
    index: usize,
    job: Arc<Job>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut usage = self.pool.lock();
        usage.total -= 1;
        usage.running[self.index] -= 1;
        if self.job.abandoned.load(Ordering::Relaxed) {
            usage.leaked[self.index] -= 1;
        }
        self.job.done.store(true, Ordering::Relaxed);
        self.pool.freed.notify_all();
    }
}

enum Outcome {
    Findings(Vec<Finding>),
    Failed,
    TimedOut,
}

pub struct EvaluatorHost {
    evaluators: Vec<Slot>,
    snapshot: RwLock<Arc<PolicySnapshot>>,
    limits: HostLimits,
    pool: Arc<Pool>,
    since: String,
}

impl EvaluatorHost {
    pub fn new(
        evaluators: Vec<Arc<dyn Evaluator>>,
        snapshot: Arc<PolicySnapshot>,
        limits: HostLimits,
    ) -> Self {
        let usage = Usage {
            total: 0,
            running: vec![0; evaluators.len()],
            leaked: vec![0; evaluators.len()],
        };
        Self {
            evaluators: evaluators
                .into_iter()
                .map(|evaluator| Slot {
                    id: evaluator.id().to_owned(),
                    evaluator,
                    failures: AtomicU64::new(0),
                    timeouts: AtomicU64::new(0),
                    probe: Arc::default(),
                })
                .collect(),
            snapshot: RwLock::new(snapshot),
            limits,
            pool: Arc::new(Pool {
                usage: Mutex::new(usage),
                freed: Condvar::new(),
            }),
            since: rfc3339(
                SystemClock
                    .now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default(),
            ),
        }
    }

    /// The rules in force.
    pub fn snapshot(&self) -> Arc<PolicySnapshot> {
        Arc::clone(&self.snapshot.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Swaps in new rules. A request already running keeps the ones it started with.
    pub fn replace_snapshot(&self, snapshot: Arc<PolicySnapshot>) {
        *self
            .snapshot
            .write()
            .unwrap_or_else(PoisonError::into_inner) = snapshot;
    }

    /// Blocks for at most the deadline; async callers use a blocking thread.
    pub fn evaluate(&self, req: HookEvalRequest) -> HookEvalResponse {
        let deadline = Instant::now() + self.limits.deadline;
        self.evaluate_by(req, deadline)
    }

    /// As `evaluate`, against a deadline the caller started earlier.
    pub fn evaluate_by(&self, req: HookEvalRequest, deadline: Instant) -> HookEvalResponse {
        self.evaluate_on(req, self.snapshot(), deadline)
    }

    /// As `evaluate_by`, against rules made for this one request.
    pub fn evaluate_on(
        &self,
        req: HookEvalRequest,
        snapshot: Arc<PolicySnapshot>,
        deadline: Instant,
    ) -> HookEvalResponse {
        let request_id = req.request_id.clone();
        let trigger = req.trigger;
        let outcomes = self.run(Arc::new(req), &snapshot, deadline);

        let mut findings = Vec::new();
        let mut degraded = BTreeSet::new();
        for (slot, outcome) in self.evaluators.iter().zip(outcomes) {
            let counter = match outcome {
                Outcome::Findings(found) => {
                    findings.extend(found);
                    continue;
                }
                Outcome::Failed => &slot.failures,
                Outcome::TimedOut => &slot.timeouts,
            };
            counter.fetch_add(1, Ordering::Relaxed);
            // The error text may quote the request, so only the id is logged.
            tracing::warn!(evaluator = %slot.id, "evaluator unavailable");
            fall_back(&snapshot, trigger, &slot.id, &mut findings);
            degraded.insert(slot.id.clone());
        }

        // A rule whose evaluator was never registered is unavailable too (G6).
        let known: HashSet<&str> = self.evaluators.iter().map(|s| s.id.as_str()).collect();
        let missing: BTreeSet<&str> = snapshot
            .rules
            .values()
            .filter(|r| r.mode != Mode::Off && r.runs_on(trigger))
            .filter(|r| !known.contains(r.evaluator.as_str()))
            .map(|r| r.evaluator.as_str())
            .collect();
        for id in missing {
            fall_back(&snapshot, trigger, id, &mut findings);
            degraded.insert(id.to_owned());
        }

        let mut response = crate::combine::combine(&findings, &snapshot);
        response.request_id = request_id;
        response.degraded = degraded.into_iter().collect();
        response
    }

    /// One outcome per evaluator, in registration order.
    fn run(
        &self,
        req: Arc<HookEvalRequest>,
        snapshot: &Arc<PolicySnapshot>,
        deadline: Instant,
    ) -> Vec<Outcome> {
        let count = self.evaluators.len();
        let cap = (self.limits.workers / count.max(1)).max(1);
        let (sender, results) = mpsc::channel();
        let mut outcomes: Vec<Option<Outcome>> = (0..count).map(|_| None).collect();
        let mut jobs: Vec<Option<Arc<Job>>> = vec![None; count];

        let mut usage = self.pool.lock();
        loop {
            // Workers send before freeing their slot, which needs this lock, so
            // no result can slip in between draining and waiting.
            for (index, at, result) in results.try_iter() {
                let at: Instant = at;
                outcomes[index] = Some(if at > deadline {
                    Outcome::TimedOut
                } else {
                    result
                });
            }
            if outcomes.iter().all(Option::is_some) || Instant::now() >= deadline {
                break;
            }

            let mut starting = Vec::new();
            for index in 0..count {
                if outcomes[index].is_none()
                    && jobs[index].is_none()
                    && usage.total < self.limits.workers
                    && usage.running[index] < cap
                {
                    usage.total += 1;
                    usage.running[index] += 1;
                    let job = Arc::new(Job::default());
                    jobs[index] = Some(Arc::clone(&job));
                    starting.push(Permit {
                        pool: Arc::clone(&self.pool),
                        index,
                        job,
                    });
                }
            }
            if !starting.is_empty() {
                // A failed spawn drops the permit, which takes the lock.
                drop(usage);
                for permit in starting {
                    let index = permit.index;
                    if !self.spawn(permit, &req, snapshot, deadline, sender.clone()) {
                        outcomes[index] = Some(Outcome::Failed);
                    }
                }
                usage = self.pool.lock();
                continue;
            }

            let left = deadline.saturating_duration_since(Instant::now());
            usage = self
                .pool
                .freed
                .wait_timeout(usage, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }

        for (index, job) in jobs.iter().enumerate() {
            if let (None, Some(job)) = (&outcomes[index], job) {
                if !job.done.load(Ordering::Relaxed) {
                    job.abandoned.store(true, Ordering::Relaxed);
                    usage.leaked[index] += 1;
                }
            }
        }
        drop(usage);

        outcomes
            .into_iter()
            .map(|o| o.unwrap_or(Outcome::TimedOut))
            .collect()
    }

    fn spawn(
        &self,
        permit: Permit,
        req: &Arc<HookEvalRequest>,
        snapshot: &Arc<PolicySnapshot>,
        deadline: Instant,
        sender: mpsc::Sender<(usize, Instant, Outcome)>,
    ) -> bool {
        let evaluator = Arc::clone(&self.evaluators[permit.index].evaluator);
        let req = Arc::clone(req);
        let ctx = EvalContext {
            deadline,
            snapshot: Arc::clone(snapshot),
        };
        thread::Builder::new()
            .name("mcli-eval".into())
            .spawn(move || {
                let outcome =
                    match catch_unwind(AssertUnwindSafe(|| evaluator.evaluate(&req, &ctx))) {
                        Ok(Ok(found)) => Outcome::Findings(found),
                        Ok(Err(_)) | Err(_) => Outcome::Failed,
                    };
                // Nobody is listening once the request has given up.
                let _ = sender.send((permit.index, Instant::now(), outcome));
                drop(permit);
            })
            .is_ok()
    }

    /// One report per evaluator, then one for the host itself.
    pub fn health(&self) -> Vec<HealthReport> {
        let (total, leaked) = {
            let usage = self.pool.lock();
            (usage.total, usage.leaked.clone())
        };
        // Every check starts before any is waited for, so the waits overlap.
        let checks: Vec<(u64, Instant)> = self
            .evaluators
            .iter()
            .map(|slot| slot.probe.start(&slot.evaluator))
            .collect();
        let (mut failures, mut timeouts) = (0, 0);
        let mut reports: Vec<HealthReport> = self
            .evaluators
            .iter()
            .zip(&leaked)
            .zip(checks)
            .map(|((slot, &stuck), check)| {
                let failed = slot.failures.load(Ordering::Relaxed);
                let timed_out = slot.timeouts.load(Ordering::Relaxed);
                failures += failed;
                timeouts += timed_out;
                let mut report = self.evaluator_report(slot, check);
                report.counters.extend(counters(failed, timed_out, stuck));
                if stuck > 0 && report.status == HealthStatus::Healthy {
                    report.status = HealthStatus::Degraded;
                    report.reason =
                        Some("evaluations are still running past their deadline".into());
                }
                report
            })
            .collect();

        let stuck: usize = leaked.iter().sum();
        let (status, reason) = if stuck == 0 {
            (HealthStatus::Healthy, None)
        } else if stuck >= self.limits.workers {
            (HealthStatus::Unhealthy, Some("every worker is stuck"))
        } else {
            (HealthStatus::Degraded, Some("some workers are stuck"))
        };
        let mut host = self.report("evaluator-host", status, reason);
        host.counters.extend(counters(failures, timeouts, stuck));
        host.counters.insert("running".into(), total as u64);
        host.counters
            .insert("workers".into(), self.limits.workers as u64);
        reports.push(host);
        reports
    }

    /// The evaluator's own report, made to fit `component-health.json`.
    fn evaluator_report(&self, slot: &Slot, check: (u64, Instant)) -> HealthReport {
        let name = format!("evaluator/{}", component_name(&slot.id));
        let mut report = match slot.probe.wait(check) {
            Ok(report) => report,
            Err(why) => return self.report(&name, HealthStatus::Unhealthy, Some(why)),
        };
        let id = &report.component_id;
        if id.len() > 200 || !id.split('/').all(|part| component_name(part) == part) {
            report.component_id = name;
        }
        if report.interface_id.as_deref().is_some_and(|i| {
            !matches!(i.as_bytes(), [b'I', b'F', b'-', a, b] if a.is_ascii_digit() && b.is_ascii_digit())
        }) {
            report.interface_id = None;
        }
        if report.since.is_empty() {
            report.since.clone_from(&self.since);
        }
        report
    }

    fn report(&self, id: &str, status: HealthStatus, reason: Option<&str>) -> HealthReport {
        HealthReport {
            component_id: id.to_owned(),
            interface_id: None,
            status,
            reason: reason.map(str::to_owned),
            since: self.since.clone(),
            counters: Default::default(),
            detail: Default::default(),
        }
    }
}

/// The findings that stand in for an evaluator that gave no answer.
fn fall_back(
    snapshot: &PolicySnapshot,
    trigger: Trigger,
    evaluator: &str,
    findings: &mut Vec<Finding>,
) {
    for (rule_id, rule) in &snapshot.rules {
        if rule.evaluator != evaluator || rule.mode == Mode::Off || !rule.runs_on(trigger) {
            continue;
        }
        let (verdict, severity, what) = match rule.on_unavailable {
            OnUnavailable::Skip => continue,
            OnUnavailable::Warn => (Decision::Allow, Severity::Medium, "was not checked"),
            // No cache exists yet, so there is nothing cached to use.
            OnUnavailable::UseCached | OnUnavailable::FailClosed => {
                (Decision::Deny, Severity::High, "could not be checked")
            }
        };
        findings.push(Finding {
            report: Report {
                rule_id: rule_id.clone(),
                severity,
                message: format!("rule {what}: evaluator `{evaluator}` is unavailable"),
                path: None,
                line: None,
                concepts: Vec::new(),
            },
            verdict,
            patch: None,
            escalation: None,
        });
    }
}

fn counters(failures: u64, timeouts: u64, leaked: usize) -> [(String, u64); 3] {
    [
        ("failures".into(), failures),
        ("timeouts".into(), timeouts),
        ("leaked_workers".into(), leaked as u64),
    ]
}

/// `text` as one segment of a `component_id`.
fn component_name(text: &str) -> String {
    let mut name: String = text
        .chars()
        .take(100)
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '.' | '-' => c,
            _ => '-',
        })
        .collect();
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        name.insert(0, 'x');
    }
    name
}

/// UTC timestamp for a time since the Unix epoch.
fn rfc3339(since_epoch: Duration) -> String {
    let secs = since_epoch.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's `civil_from_days`, for non-negative days.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        let at = |s| rfc3339(Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(at(1_798_761_599), "2026-12-31T23:59:59Z");
    }
}
