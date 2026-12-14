//! 05-TC-04 at the hook API: whatever happens to telemetry, hooks are answered.

#[path = "../fixtures/served.rs"]
mod served;

use std::sync::Arc;

use mcli_telemetry::{EventSink, Options, Recorder};
use served::{ask, home, serve};

fn broken(sabotage: fn(&mcli_core::McliHome) -> Options, reason: &str) {
    let dir = served::short_tempdir();
    let home = home(dir.path());
    let recorder = Arc::new(Recorder::start(&home, sabotage(&home)));
    let server = serve(&home, Some(recorder.clone()));
    let mut last = serde_json::Value::Null;
    for _ in 0..100 {
        last = ask(&server.socket, dir.path());
        assert_eq!(last["decision"], "allow", "{last}");
        recorder.flush();
    }
    assert_eq!(last["degraded"], serde_json::json!(["telemetry"]), "{last}");
    let report = recorder.health();
    assert!(
        report.reason.as_ref().unwrap().contains(reason),
        "{report:?}"
    );
    assert!(report.counters["dropped_events_total"] > 0);
    let plumbing = served::plumbing(&server.socket);
    assert!(
        plumbing.contains(r#""component_id":"telemetry""#),
        "{plumbing}"
    );
    assert!(plumbing.contains(r#""status":"degraded""#), "{plumbing}");
}

#[test]
fn a_full_disk() {
    broken(
        |_| Options {
            max_pages: Some(16),
            ..Options::default()
        },
        "cannot be written",
    );
}

#[test]
fn a_store_that_cannot_be_opened() {
    broken(
        |home| {
            std::fs::create_dir(home.wal_db()).unwrap();
            Options::default()
        },
        "cannot be written",
    );
}

#[test]
fn an_unavailable_key() {
    broken(
        |home| {
            std::fs::create_dir(home.wal_db().with_file_name("key")).unwrap();
            Options::default()
        },
        "key is unavailable",
    );
}

#[test]
fn a_corrupt_store_loses_nothing_new() {
    let dir = served::short_tempdir();
    let home = home(dir.path());
    std::fs::write(home.wal_db(), vec![0x5a; 8192]).unwrap();
    let recorder = Arc::new(Recorder::start(&home, Options::default()));
    let server = serve(&home, Some(recorder.clone()));
    let answer = ask(&server.socket, dir.path());
    assert_eq!(answer["decision"], "allow");
    assert_eq!(answer["degraded"], serde_json::json!([]));
    recorder.flush();
    let events = mcli_telemetry::pending(&home, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].actor.surface, "claude-code");
    assert!(recorder.health().reason.unwrap().contains("corrupt"));
}
