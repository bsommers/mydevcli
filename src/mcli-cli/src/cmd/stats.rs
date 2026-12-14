use mcli_core::{Env, McliError, McliHome};
use mcli_telemetry::Config;
use serde_json::json;

/// Read-only: totals kept by the event store.
pub fn run(env: &dyn Env, as_json: bool) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    let stats = mcli_telemetry::stats(&home)?;
    // A bad configuration must not hide the totals.
    let export = Config::load(&home).and_then(|c| c.endpoint());
    let problem = export.as_ref().err().map(ToString::to_string);
    let endpoint = export.ok().flatten();
    let count = |name: &str| stats.counters.get(name).copied().unwrap_or(0);
    let group = |prefix: &str, names: &[&str]| {
        names
            .iter()
            .map(|n| (n.to_string(), count(&format!("{prefix}{n}")).into()))
            .collect::<serde_json::Map<_, _>>()
    };
    let decisions = group("decision_", &["allow", "patch", "escalate", "deny"]);
    let modes = group("mode_", &["shadow", "warn", "enforce"]);
    // Histogram upper bounds; `null` beyond the last one or with no data.
    let latency = |p| stats.latency_ms(p).filter(|ms| ms.is_finite());
    let value = json!({
        "events": count("events_total"),
        "queued": stats.queue_depth,
        "exported": count("exported_total"),
        "dropped": count("dropped_events_total"),
        "rejected": count("rejected_events_total"),
        "export_failures": count("export_failures_total"),
        "hooks": count("hook_evaluations_total"),
        "decisions": decisions,
        "modes": modes,
        "latency_ms": { "p50": latency(50.0), "p95": latency(95.0), "p99": latency(99.0) },
        "endpoint": endpoint,
        "export_error": problem,
    });
    if as_json {
        return Ok(format!("{value}\n"));
    }
    let mut out = String::new();
    for key in [
        "events",
        "queued",
        "exported",
        "dropped",
        "rejected",
        "export_failures",
        "hooks",
    ] {
        out.push_str(&format!("{key:<16} {}\n", value[key]));
    }
    for (title, key) in [
        ("decisions", "decisions"),
        ("modes", "modes"),
        ("latency ms <=", "latency_ms"),
    ] {
        let parts: Vec<String> = value[key]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("{k} {v}"))
            .collect();
        out.push_str(&format!("{title:<16} {}\n", parts.join(", ")));
    }
    let to = problem
        .or(endpoint)
        .unwrap_or_else(|| "off (nothing is sent)".into());
    out.push_str(&format!("{:<16} {to}\n", "export"));
    Ok(out)
}
