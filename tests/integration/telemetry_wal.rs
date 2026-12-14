//! 05-TC-03 and 05-TC-05.

#[path = "../fixtures/events.rs"]
mod events;
#[path = "../fixtures/otlp.rs"]
mod otlp;

use std::sync::atomic::Ordering;
use std::time::Duration;

use mcli_core::{Env, McliHome};
use mcli_telemetry::{Config, EventSink, Options, Recorder, Shipper};

struct Vars(std::path::PathBuf);

impl Env for Vars {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn setup(options: Options) -> (tempfile::TempDir, McliHome, Recorder) {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&Vars(dir.path().join("h"))).unwrap();
    home.ensure().unwrap();
    let recorder = Recorder::start(&home, options);
    (dir, home, recorder)
}

fn record(recorder: &Recorder, range: std::ops::Range<u32>) {
    for n in range {
        recorder.emit(events::event(n));
        if n % 100 == 0 {
            recorder.flush();
        }
    }
    recorder.flush();
}

fn trace_of(envelope: &str) -> u32 {
    let v: serde_json::Value = serde_json::from_str(envelope).unwrap();
    u32::from_str_radix(v["trace_id"].as_str().unwrap(), 16).unwrap()
}

#[test]
fn at_the_cap_the_oldest_are_dropped_and_counted() {
    let cap = 64 * 1024;
    let (_dir, home, recorder) = setup(Options {
        cap_bytes: cap,
        ..Options::default()
    });
    record(&recorder, 0..200);

    let kept = mcli_telemetry::pending(&home, 1000).unwrap();
    let stats = mcli_telemetry::stats(&home).unwrap();
    assert!(kept.len() < 200 && kept.len() > 5, "{}", kept.len());
    assert_eq!(kept.last().unwrap().trace_id, format!("{:032x}", 199));
    assert_eq!(
        stats.counters["dropped_events_total"],
        200 - kept.len() as u64
    );
    assert_eq!(stats.queue_depth, kept.len() as u64);
    let bytes: usize = kept
        .iter()
        .map(|e| serde_json::to_vec(e).unwrap().len())
        .sum();
    assert!(bytes as u64 <= cap);
    assert_eq!(
        recorder.health().counters["dropped_events_total"],
        200 - kept.len() as u64
    );
    // Rotation is not a fault of the hook being answered.
    assert!(!recorder.losing());
}

#[test]
fn a_collector_that_comes_back_gets_everything_in_order() {
    let (_dir, home, recorder) = setup(Options::default());
    let collector = otlp::Collector::start();
    collector.status.store(503, Ordering::SeqCst);
    Config::write(&home, &Config::to(&collector.endpoint)).unwrap();
    record(&recorder, 0..600);

    let mut shipper = Shipper::new(&home);
    let mut delays = vec![shipper.next_delay()];
    for _ in 0..12 {
        assert!(shipper.tick().is_err());
        delays.push(shipper.next_delay());
    }
    let (first, last) = (delays[0], *delays.last().unwrap());
    assert!(
        first >= Duration::from_secs(30) && first <= Duration::from_secs(60),
        "{first:?}"
    );
    assert!(
        delays[2] > delays[1] && delays[4] > delays[3] * 3 / 2,
        "{delays:?}"
    );
    assert!(
        last >= Duration::from_secs(300) && last <= Duration::from_secs(600),
        "{last:?}"
    );
    assert_eq!(mcli_telemetry::pending(&home, 1000).unwrap().len(), 600);
    assert_eq!(
        mcli_telemetry::stats(&home).unwrap().counters["export_failures_total"],
        12
    );

    collector.status.store(200, Ordering::SeqCst);
    assert_eq!(shipper.tick().unwrap(), 600);
    let sent: Vec<u32> = collector.envelopes().iter().map(|e| trace_of(e)).collect();
    assert_eq!(sent, (0..600).collect::<Vec<_>>());
    assert!(mcli_telemetry::pending(&home, 10).unwrap().is_empty());
    assert!(shipper.next_delay() <= Duration::from_secs(60));
    // Totals survive the queue being emptied.
    let stats = mcli_telemetry::stats(&home).unwrap();
    assert_eq!(
        (
            stats.counters["events_total"],
            stats.counters["exported_total"]
        ),
        (600, 600)
    );
}

#[test]
fn metrics_and_spans_use_the_planned_names_and_bounded_labels() {
    let (_dir, home, recorder) = setup(Options::default());
    let collector = otlp::Collector::start();
    Config::write(&home, &Config::to(&collector.endpoint)).unwrap();
    record(&recorder, 1..4);
    Shipper::new(&home).tick().unwrap();

    let metrics = collector.bodies("/v1/metrics");
    let text = serde_json::to_string(&metrics).unwrap();
    for name in [
        "mcli.hook.evaluations_total",
        "mcli.hook.duration_ms",
        "mcli.hook.decisions_total",
        "mcli.agent.active_heartbeats",
        "mcli.agent.version_distribution",
        "mcli.agent.offline_mode_ratio",
        "mcli.telemetry.wal_queue_depth",
        "mcli.telemetry.export_failures_total",
    ] {
        assert!(text.contains(name), "{name}: {text}");
    }
    assert!(!text.contains("trace"), "{text}");
    let traces = collector.bodies("/v1/traces");
    let spans = &traces[0]["resourceSpans"][0]["scopeSpans"][0]["spans"];
    assert_eq!(spans.as_array().unwrap().len(), 3);
    assert_eq!(spans[0]["traceId"], format!("{:032x}", 1));
    let (start, end) = (&spans[0]["startTimeUnixNano"], &spans[0]["endTimeUnixNano"]);
    assert_eq!(end, "1797163200000000000");
    assert_eq!(start, "1797163199997000000");
}

#[test]
fn a_batch_the_collector_calls_invalid_is_dropped_and_counted() {
    let (_dir, home, recorder) = setup(Options::default());
    let collector = otlp::Collector::start();
    collector.status.store(400, Ordering::SeqCst);
    Config::write(&home, &Config::to(&collector.endpoint)).unwrap();
    record(&recorder, 0..3);
    Shipper::new(&home).tick().unwrap();
    assert!(mcli_telemetry::pending(&home, 10).unwrap().is_empty());
    assert_eq!(
        mcli_telemetry::stats(&home).unwrap().counters["rejected_events_total"],
        3
    );
}

#[test]
fn developer_and_repo_ids_are_stable_and_keyed() {
    let ids = |home: &McliHome| {
        let e = mcli_telemetry::pending(home, 10).unwrap();
        assert_eq!(e[0].actor.developer_id, e[1].actor.developer_id);
        assert_eq!(e[0].workspace.repo_id, e[1].workspace.repo_id);
        assert_ne!(e[0].event_id, e[1].event_id);
        (
            e[0].actor.developer_id.clone(),
            e[0].workspace.repo_id.clone(),
        )
    };
    let (_a, one, first) = setup(Options::default());
    let (_b, two, second) = setup(Options::default());
    record(&first, 0..2);
    record(&second, 0..2);
    let (a, b) = (ids(&one), ids(&two));
    assert_ne!(a.0, b.0, "different keys, different ids");
    assert_ne!(a.1, b.1);
}
