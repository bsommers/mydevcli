//! 05-TC-04 and 05-TC-06, at the store. Hooks under these faults are in
//! `telemetry_hooks`.

#[path = "../fixtures/events.rs"]
mod events;
#[path = "../fixtures/otlp.rs"]
mod otlp;

use std::os::unix::fs::PermissionsExt;

use mcli_contracts::{HealthStatus, TelemetryEnvelope};
use mcli_core::{Env, McliHome};
use mcli_telemetry::{
    Config, EventSink, ExportError, Exporter, Options, OtlpExporter, Recorder, Shipper,
};

struct Vars(std::path::PathBuf);

impl Env for Vars {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn setup() -> (tempfile::TempDir, McliHome) {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&Vars(dir.path().join("h"))).unwrap();
    home.ensure().unwrap();
    (dir, home)
}

fn emit(recorder: &Recorder, n: u32) {
    recorder.emit(events::event(n));
    recorder.flush();
}

fn reason(recorder: &Recorder) -> String {
    let health = recorder.health();
    assert_eq!(health.status, HealthStatus::Degraded);
    health.reason.unwrap()
}

#[test]
fn a_full_disk_drops_and_counts() {
    let (_dir, home) = setup();
    let recorder = Recorder::start(
        &home,
        Options {
            max_pages: Some(16),
            ..Options::default()
        },
    );
    for n in 0..100 {
        emit(&recorder, n);
    }
    assert!(recorder.losing());
    assert!(recorder.health().counters["dropped_events_total"] > 0);
    assert!(reason(&recorder).contains("cannot be written"));
}

#[test]
fn a_corrupt_store_is_replaced_and_reported() {
    let (_dir, home) = setup();
    std::fs::write(home.wal_db(), vec![0x5a; 8192]).unwrap();
    let recorder = Recorder::start(&home, Options::default());
    emit(&recorder, 1);
    assert_eq!(mcli_telemetry::pending(&home, 10).unwrap().len(), 1);
    assert!(reason(&recorder).contains("corrupt"));
    assert!(home.wal_db().with_extension("db.corrupt").exists());
}

#[test]
fn without_a_usable_key_nothing_is_stored() {
    for break_key in [
        |p: &std::path::Path| std::fs::create_dir(p).unwrap(),
        |p: &std::path::Path| std::fs::write(p, b"short").unwrap(),
        |p: &std::path::Path| {
            std::fs::write(p, [1; 32]).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
        },
    ] {
        let (_dir, home) = setup();
        break_key(&home.wal_db().with_file_name("key"));
        let recorder = Recorder::start(&home, Options::default());
        emit(&recorder, 1);
        assert!(recorder.losing());
        assert_eq!(recorder.health().counters["dropped_events_total"], 1);
        assert!(reason(&recorder).contains("key"));
    }
}

#[test]
fn the_key_is_private_and_its_fallback_is_reported() {
    let (_dir, home) = setup();
    let recorder = Recorder::start(&home, Options::default());
    emit(&recorder, 1);
    let key = home.wal_db().with_file_name("key");
    for path in [key, home.wal_db()] {
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(reason(&recorder).contains("keychain"));
    assert!(!recorder.losing());
}

#[test]
fn emit_never_blocks() {
    let (_dir, home) = setup();
    // The writer is stuck resolving the identity of the first event.
    let recorder = Recorder::start(
        &home,
        Options {
            queue: 4,
            identity: Box::new(|_| {
                std::thread::sleep(std::time::Duration::from_millis(300));
                "x".into()
            }),
            ..Options::default()
        },
    );
    let started = std::time::Instant::now();
    for n in 0..100 {
        let mut event = events::event(n);
        event.git_identity = String::new();
        recorder.emit(event);
    }
    assert!(started.elapsed() < std::time::Duration::from_millis(100));
    assert!(recorder.losing());
    assert!(recorder.health().counters["dropped_events_total"] >= 90);
}

/// Delivers, then the process "dies" before the acknowledgement.
struct Crashes(OtlpExporter);

impl Exporter for Crashes {
    fn export(&self, batch: &[TelemetryEnvelope]) -> Result<(), ExportError> {
        self.0.export(batch).unwrap();
        panic!("crash before acknowledge");
    }
}

#[test]
fn a_crash_before_the_acknowledgement_resends_the_same_ids() {
    let (_dir, home) = setup();
    let collector = otlp::Collector::start();
    let config = Config::to(&collector.endpoint);
    Config::write(&home, &config).unwrap();
    let recorder = Recorder::start(&home, Options::default());
    for n in 0..3 {
        emit(&recorder, n);
    }
    let crashing = Crashes(OtlpExporter::new(&config.endpoint().unwrap().unwrap()));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Shipper::new(&home).ship(&crashing)
    }));
    assert!(died.is_err());

    assert_eq!(Shipper::new(&home).tick().unwrap(), 3);
    let sent = collector.envelopes();
    assert_eq!(sent.len(), 6);
    assert_eq!(sent[..3], sent[3..]);
}
