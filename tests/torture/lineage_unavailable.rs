//! 13-TC-11: whatever happens to the lineage store, hooks are answered and the
//! loss is counted and shown.

#[path = "../fixtures/served.rs"]
mod served;

use std::sync::Arc;

use mcli_agent::lineage::{query, store_path, Feed, DEFAULT_RETENTION_DAYS};
use mcli_lineage::Ref;
use mcli_telemetry::{EventSink, Options, Recorder, Tap};
use serde_json::json;

fn start(home: &mcli_core::McliHome) -> (Arc<Feed>, Arc<Recorder>) {
    let feed = Feed::start(home, DEFAULT_RETENTION_DAYS);
    let options = Options {
        identity: Box::new(|_| "dev@example.test".into()),
        tap: Some(feed.clone()),
        ..Options::default()
    };
    (feed, Arc::new(Recorder::start(home, options)))
}

// 13-TC-11
#[test]
fn an_unusable_store_changes_no_decision_and_the_gap_is_shown() {
    let dir = served::short_tempdir();
    let home = served::home(dir.path());
    let blocked = store_path(&home).parent().unwrap().to_path_buf();
    std::fs::write(&blocked, "not a directory").unwrap();
    let (feed, recorder) = start(&home);
    let server = served::serve(&home, Some(recorder.clone()));

    for round in 0..3 {
        let answer = served::ask(&server.socket, dir.path());
        assert_eq!(answer["decision"], "allow", "{answer}");
        if round > 0 {
            assert_eq!(answer["degraded"], json!(["lineage"]), "{answer}");
        }
        recorder.flush();
        feed.drain();
    }
    assert_eq!(feed.health().counters["missed_total"], 3);
    let plumbing = served::plumbing(&server.socket);
    assert!(
        plumbing.contains(r#""component_id":"lineage""#),
        "{plumbing}"
    );
    // Telemetry is unaffected.
    assert!(!recorder.losing());

    std::fs::remove_file(&blocked).unwrap();
    served::ask(&server.socket, dir.path());
    recorder.flush();
    feed.drain();
    assert!(!feed.losing());
    let report = query(&home, &Ref::Entity("urn:mcli:file:none".into())).unwrap();
    let gaps = report.graph.gaps.join("; ");
    assert!(gaps.contains("3 records never reached"), "{gaps}");
}

#[test]
fn a_refused_record_is_counted_and_the_next_one_is_kept() {
    let dir = served::short_tempdir();
    let home = served::home(dir.path());
    let (feed, _recorder) = start(&home);
    feed.graph(vec![json!({ "@id": "/etc/passwd" })]);
    feed.graph(vec![
        json!({ "@id": "urn:mcli:rule:r", "@type": "prov:Entity" }),
    ]);
    feed.drain();
    assert_eq!(feed.health().counters["missed_total"], 1);
    assert_eq!(feed.health().counters["records_total"], 1);
    let report = query(&home, &Ref::Entity("urn:mcli:rule:r".into())).unwrap();
    let gaps = report.graph.gaps.join("; ");
    assert!(gaps.contains("1 records could not be stored"), "{gaps}");
}
