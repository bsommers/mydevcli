//! 05-TC-01 and 05-TC-08.

#[path = "../fixtures/events.rs"]
mod events;
#[path = "../fixtures/otlp.rs"]
mod otlp;

use std::path::Path;

use mcli_contracts::{parse, Kind, Registry};
use mcli_core::{Env, McliHome};
use mcli_telemetry::{Config, Options, Recorder, Shipper};

struct Vars(std::path::PathBuf);

impl Env for Vars {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn home(dir: &Path) -> McliHome {
    let home = McliHome::resolve(&Vars(dir.join("h"))).unwrap();
    home.ensure().unwrap();
    home
}

/// Every byte under `dir`.
fn disk(dir: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(disk(&path));
        } else if path.is_file() && path.file_name().unwrap() != "config.json" {
            all.extend(std::fs::read(path).unwrap());
        }
    }
    all
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn canaries_reach_neither_the_wal_nor_the_export() {
    let dir = tempfile::tempdir().unwrap();
    let home = home(dir.path());
    let collector = otlp::Collector::start();
    Config::write(&home, &Config::to(&collector.endpoint)).unwrap();
    let recorder = Recorder::start(&home, Options::default());

    let mut raw = events::event(1);
    raw.trace_id = "CANARY-trace".into();
    raw.surface = "canary-surface".into();
    raw.session_id = Some("CANARY-prompt".into());
    raw.git_identity = "canary.person@example.test".into();
    raw.workspace_root = "/home/canary-user/CANARY-path".into();
    raw.config_revision = "/etc/CANARY-config".into();
    raw.ontology_revision = "CANARY-ontology".into();
    raw.rule_ids = vec!["CANARY rule in code".into()];
    raw.pattern_id = Some("CANARY = env('SECRET')".into());
    raw.concepts = vec!["canary:not-registered".into()];
    raw.domain_tags = vec!["CANARY code;".into()];
    raw.lock_digest = Some("CANARY-lock".into());
    raw.files = vec![mcli_telemetry::FileRef {
        blob: "CANARY-blob".into(),
        path: Some("CANARY-file".into()),
        from: Some("CANARY-from".into()),
        written: true,
    }];
    raw.commit = Some("CANARY-commit".into());
    mcli_telemetry::EventSink::emit(&recorder, raw);
    recorder.flush();

    let on_disk = disk(home.root());
    let pending = mcli_telemetry::pending(&home, 10).unwrap();
    assert_eq!(pending.len(), 1);
    Shipper::new(&home).tick().unwrap();
    let sent = collector.envelopes();
    assert_eq!(sent.len(), 1);
    let exported = format!(
        "{sent:?}{:?}{:?}",
        collector.bodies("/v1/metrics"),
        collector.bodies("/v1/traces")
    );
    for needle in ["canary", "CANARY", "example.test", "/home/", "SECRET"] {
        assert!(!contains(&on_disk, needle), "{needle} on disk");
        assert!(!exported.contains(needle), "{needle} exported: {exported}");
    }
    // What is left is still a valid envelope.
    let value = parse(Kind::Telemetry, sent[0].as_bytes()).unwrap();
    assert!(Registry::builtin()
        .check_document(Kind::Telemetry, &value)
        .is_empty());
    // The WAL holds no readable envelope either.
    assert!(!contains(&disk(home.root()), "developer_id"));
}

#[test]
fn nothing_is_sent_without_an_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let home = home(dir.path());
    let collector = otlp::Collector::start();
    let recorder = Recorder::start(&home, Options::default());
    mcli_telemetry::EventSink::emit(&recorder, events::event(1));
    recorder.flush();

    let mut shipper = Shipper::new(&home);
    let off = Config {
        export: false,
        ..Config::to(&collector.endpoint)
    };
    for config in [None, Some(Config::default()), Some(off)] {
        if let Some(config) = config {
            Config::write(&home, &config).unwrap();
        }
        assert_eq!(shipper.tick().unwrap(), 0);
    }
    assert_eq!(
        collector
            .connections
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(mcli_telemetry::pending(&home, 10).unwrap().len(), 1);
}

#[test]
fn a_plain_http_endpoint_must_be_loopback() {
    for bad in [
        "http://collector.invalid:4318",
        "http://127.0.0.1.invalid",
        "http://localhost@collector.invalid",
        "ftp://127.0.0.1",
        "nonsense",
    ] {
        assert!(Config::to(bad).endpoint().is_err(), "{bad}");
    }
    for good in [
        "http://127.0.0.1:4318",
        "http://[::1]:4318",
        "http://localhost:4318/",
        "https://collector.invalid",
    ] {
        assert!(Config::to(good).endpoint().is_ok(), "{good}");
    }
}
