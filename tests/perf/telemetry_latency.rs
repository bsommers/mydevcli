//! 05-TC-07: telemetry adds under 1 ms to a hook at p95. With `--nocapture`
//! this also prints the figures recorded in `docs/benchmarks.md`.

#[path = "../fixtures/served.rs"]
mod served;

use std::sync::Arc;
use std::time::{Duration, Instant};

use mcli_telemetry::{Options, Recorder};
use served::{home, post, request, serve};

const ROUNDS: usize = 1000;

fn percentile(took: &[Duration], p: usize) -> Duration {
    took[(took.len() * p / 100).min(took.len() - 1)]
}

#[test]
fn telemetry_adds_under_a_millisecond() {
    for size in [1024, 200 * 1024] {
        let (plain, observed) = (served::short_tempdir(), served::short_tempdir());
        let (plain_home, observed_home) = (home(plain.path()), home(observed.path()));
        let recorder = Arc::new(Recorder::start(&observed_home, Options::default()));
        let without = serve(&plain_home, None);
        let with = serve(&observed_home, Some(recorder.clone()));
        let mut body = request(plain.path());
        body["payload"] = serde_json::json!({
            "kind": "file_write", "path": "a.ts", "content": "x".repeat(size),
        });
        let body = body.to_string();

        let time = |socket: &std::path::Path| {
            let started = Instant::now();
            assert_eq!(post(socket, &body)["decision"], "allow");
            started.elapsed()
        };
        // Alternated, so that other load on the machine falls on both alike.
        let (mut off, mut on): (Vec<_>, Vec<_>) = (0..ROUNDS)
            .map(|_| (time(&without.socket), time(&with.socket)))
            .unzip();
        off.sort();
        on.sort();
        for (name, took) in [("off", &off), ("on", &on)] {
            println!(
                "{:>6} bytes telemetry {name}: p50 {:?} p95 {:?} p99 {:?}",
                size,
                percentile(took, 50),
                percentile(took, 95),
                percentile(took, 99),
            );
        }
        recorder.flush();
        assert_eq!(
            mcli_telemetry::stats(&observed_home).unwrap().counters["events_total"],
            ROUNDS as u64
        );
        let added = percentile(&on, 95).saturating_sub(percentile(&off, 95));
        assert!(
            added < Duration::from_millis(1),
            "{added:?} at {size} bytes"
        );
    }
}
