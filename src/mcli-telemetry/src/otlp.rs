//! OTLP/HTTP with JSON bodies. One envelope is one log record (plan 21); spans
//! and metrics are derived from the same envelopes and totals.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::TelemetryEnvelope;
use serde_json::{json, Value};
use ureq::http::Uri;
use ureq::Agent;

use crate::wal::{Stats, BOUNDS};
use crate::{ExportError, Exporter};

const TIMEOUT: Duration = Duration::from_secs(10);

pub struct OtlpExporter {
    agent: Agent,
    endpoint: String,
}

/// Nanoseconds for the times [`crate::scrub`] writes.
fn nanos(time: &str) -> u64 {
    let part = |range: std::ops::Range<usize>| {
        time.get(range)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let (year, month, day) = (part(0..4), part(5..7), part(8..10));
    // Howard Hinnant's `days_from_civil`.
    let y = year.saturating_sub(u64::from(month <= 2));
    let (era, yoe) = (y / 400, y % 400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day.saturating_sub(1);
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era * 146_097 + doe).saturating_sub(719_468);
    let secs = days * 86_400 + part(11..13) * 3600 + part(14..16) * 60 + part(17..19);
    secs * 1_000_000_000 + part(20..23) * 1_000_000
}

fn text(key: &str, value: &str) -> Value {
    json!({ "key": key, "value": { "stringValue": value } })
}

fn resource() -> Value {
    json!({ "attributes": [
        text("service.name", "mcli-agent"),
        text("service.version", env!("CARGO_PKG_VERSION")),
    ] })
}

fn record(envelope: &TelemetryEnvelope) -> Value {
    let time = nanos(&envelope.time).to_string();
    json!({
        "timeUnixNano": time,
        "observedTimeUnixNano": time,
        "traceId": envelope.trace_id,
        "spanId": envelope.span_id,
        "body": { "stringValue": serde_json::to_string(envelope).unwrap_or_default() },
    })
}

fn span(envelope: &TelemetryEnvelope) -> Option<Value> {
    let metrics = envelope.metrics.as_ref()?;
    let end = nanos(&envelope.time);
    let start = end.saturating_sub((metrics.latency_ms * 1e6) as u64);
    Some(json!({
        "traceId": envelope.trace_id,
        "spanId": envelope.span_id,
        "name": "mcli.hook",
        "kind": 1,
        "startTimeUnixNano": start.to_string(),
        "endTimeUnixNano": end.to_string(),
    }))
}

fn metrics(stats: &Stats) -> Vec<Value> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        .to_string();
    let point = |key: &str, value: Value, attributes: Vec<Value>| {
        let mut p = json!({ "timeUnixNano": now, "attributes": attributes });
        p[key] = value;
        p
    };
    let int = |n: u64, a: Vec<Value>| point("asInt", n.to_string().into(), a);
    // Cumulative since the store was created.
    let sum = |name: &str, points: Vec<Value>| {
        json!({ "name": name, "sum": {
            "aggregationTemporality": 2, "isMonotonic": true, "dataPoints": points } })
    };
    let gauge = |name: &str, p: Value| json!({ "name": name, "gauge": { "dataPoints": [p] } });

    let decisions = ["allow", "patch", "escalate", "deny"]
        .iter()
        .map(|d| {
            int(
                stats.count(&format!("decision_{d}")),
                vec![text("decision", d)],
            )
        })
        .collect();
    let buckets = stats.buckets();
    let attempts = stats.count("export_attempts_total").max(1);
    let offline = stats.count("export_failures_total") as f64 / attempts as f64;
    vec![
        sum(
            "mcli.hook.evaluations_total",
            vec![int(stats.count("hook_evaluations_total"), vec![])],
        ),
        sum("mcli.hook.decisions_total", decisions),
        json!({ "name": "mcli.hook.duration_ms", "unit": "ms", "histogram": {
            "aggregationTemporality": 2,
            "dataPoints": [{
                "timeUnixNano": now,
                "count": buckets.iter().sum::<u64>().to_string(),
                "sum": stats.count("latency_sum_us") as f64 / 1000.0,
                "bucketCounts": buckets.iter().map(u64::to_string).collect::<Vec<_>>(),
                "explicitBounds": BOUNDS,
            }] } }),
        sum(
            "mcli.agent.active_heartbeats",
            vec![int(stats.count("heartbeats_total"), vec![])],
        ),
        gauge(
            "mcli.agent.version_distribution",
            int(1, vec![text("version", env!("CARGO_PKG_VERSION"))]),
        ),
        gauge(
            "mcli.agent.offline_mode_ratio",
            point("asDouble", offline.into(), vec![]),
        ),
        gauge(
            "mcli.telemetry.wal_queue_depth",
            int(stats.queue_depth, vec![]),
        ),
        sum(
            "mcli.telemetry.export_failures_total",
            vec![int(stats.count("export_failures_total"), vec![])],
        ),
    ]
}

impl OtlpExporter {
    /// `endpoint` is one that [`crate::Config::endpoint`] accepted.
    pub fn new(endpoint: &str) -> Self {
        let mut config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            // Data goes where it was configured to go, or nowhere.
            .max_redirects(0)
            .max_redirects_will_error(false);
        let local = endpoint
            .parse::<Uri>()
            .ok()
            .and_then(|u| u.host().map(crate::config::is_loopback))
            .unwrap_or(false);
        if local {
            config = config.proxy(None);
        }
        Self {
            agent: config.build().into(),
            endpoint: endpoint.into(),
        }
    }

    fn post(&self, path: &str, body: &Value) -> Result<(), ExportError> {
        let response = self
            .agent
            .post(format!("{}{path}", self.endpoint))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| ExportError::Unavailable(e.to_string()))?;
        match response.status().as_u16() {
            200..=299 => Ok(()),
            400 => Err(ExportError::Rejected("HTTP 400".into())),
            status => Err(ExportError::Unavailable(format!("HTTP {status}"))),
        }
    }
}

impl Exporter for OtlpExporter {
    fn export(&self, batch: &[TelemetryEnvelope]) -> Result<(), ExportError> {
        let records: Vec<Value> = batch.iter().map(record).collect();
        self.post(
            "/v1/logs",
            &json!({ "resourceLogs": [{
                "resource": resource(),
                "scopeLogs": [{ "scope": { "name": "mcli" }, "logRecords": records }],
            }] }),
        )?;
        // A receiver that takes only logs must not hold the queue back.
        let spans: Vec<Value> = batch.iter().filter_map(span).collect();
        let traces = json!({ "resourceSpans": [{
            "resource": resource(),
            "scopeSpans": [{ "scope": { "name": "mcli" }, "spans": spans }],
        }] });
        if let Err(e) = self.post("/v1/traces", &traces) {
            tracing::debug!(?e, "spans not sent");
        }
        Ok(())
    }

    fn export_metrics(&self, stats: &Stats) -> Result<(), ExportError> {
        self.post(
            "/v1/metrics",
            &json!({ "resourceMetrics": [{
                "resource": resource(),
                "scopeMetrics": [{ "scope": { "name": "mcli" }, "metrics": metrics(stats) }],
            }] }),
        )
    }
}
