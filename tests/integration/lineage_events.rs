//! 13-TC-07 and 13-TC-09: what every event records, and who an assistant's
//! action is for.

#[path = "../fixtures/events.rs"]
mod events;
#[path = "../fixtures/served.rs"]
mod served;

use std::sync::Arc;

use mcli_agent::lineage::{query, Feed, DEFAULT_RETENTION_DAYS};
use mcli_contracts::EventType;
use mcli_lineage::{Local, ProvStore, Ref, Relation};
use mcli_telemetry::{blob_id, local_keys, scrub, Keys, Options, Recorder};
use serde_json::{json, Value};

const EVERY_TYPE: [EventType; 13] = [
    EventType::HookEvaluated,
    EventType::HookBypassed,
    EventType::PatternInjected,
    EventType::EscalationTriggered,
    EventType::SyncCompleted,
    EventType::ConfigApplied,
    EventType::ConfigRejected,
    EventType::CapabilityChanged,
    EventType::McpToolInvoked,
    EventType::VerbRan,
    EventType::AgentAction,
    EventType::PackBuilt,
    EventType::OntologyBuilt,
];

fn node<'a>(graph: &'a [Value], id: &Value) -> &'a Value {
    graph
        .iter()
        .find(|n| n["@id"] == *id)
        .unwrap_or_else(|| panic!("{id} is not declared in {graph:#?}"))
}

// 13-TC-07
#[test]
fn every_event_type_carries_activity_agent_and_used() {
    let dir = tempfile::tempdir().unwrap();
    let keys = Keys::load_or_create(&dir.path().join("key")).unwrap();
    let mut store = ProvStore::open(&dir.path().join("lineage/db")).unwrap();
    for event_type in EVERY_TYPE {
        let mut raw = events::event(1);
        raw.event_type = event_type;
        raw.config_revision = format!("sha256:{}", "cd".repeat(32));
        let config = format!("urn:mcli:config:{}", raw.config_revision);
        let graph = scrub(raw, &keys).provenance.graph;
        let activity = graph
            .iter()
            .find(|n| n["@type"] == "prov:Activity")
            .expect("an activity");
        assert!(activity["prov:startedAtTime"].is_string(), "{activity}");
        assert!(activity["prov:endedAtTime"].is_string(), "{activity}");
        let used = activity["prov:used"].as_array().unwrap();
        assert!(used.iter().any(|u| u["@id"] == *config), "{used:?}");
        for entity in used {
            assert_eq!(node(&graph, &entity["@id"])["@type"], "prov:Entity");
        }
        let agents = activity["prov:wasAssociatedWith"].as_array().unwrap();
        assert!(!agents.is_empty());
        for agent in agents {
            assert_eq!(node(&graph, &agent["@id"])["@type"], "prov:SoftwareAgent");
        }
        let local = Local {
            paths: Vec::new(),
            commit: None,
            recorded_at: std::time::SystemTime::now(),
        };
        store.insert(&graph, &local).unwrap();
    }
}

// 13-TC-09
#[test]
fn an_assistants_write_is_the_sessions_on_behalf_of_the_developer() {
    let dir = served::short_tempdir();
    let home = served::home(dir.path());
    let feed = Feed::start(&home, DEFAULT_RETENTION_DAYS);
    let recorder = Arc::new(Recorder::start(
        &home,
        Options {
            identity: Box::new(|_| "dev@example.test".into()),
            tap: Some(feed.clone()),
            ..Options::default()
        },
    ));
    let server = served::serve(&home, Some(recorder.clone()));
    let mut request = served::request(dir.path());
    request["trigger"] = "PostToolUse".into();
    request["actor"]["session_id"] = "session-one".into();
    let content = request["payload"]["content"].as_str().unwrap().to_owned();
    let answer = served::post(&server.socket, &request.to_string());
    assert_eq!(answer["degraded"], json!([]), "{answer}");
    recorder.flush();
    feed.drain();

    let keys = local_keys(&home).unwrap().unwrap();
    let file = keys.file_iri(&blob_id(content.as_bytes()));
    let report = query(&home, &Ref::Entity(file.clone())).unwrap();
    assert!(report.graph.found, "{:?}", report.graph);
    let find = |id: &str| report.graph.nodes.iter().find(|n| n.id == id).unwrap();
    let targets = |id: &str, relation| -> Vec<String> {
        let edges = find(id).edges.iter().filter(|e| e.relation == relation);
        edges.map(|e| e.target.clone()).collect()
    };
    let activity = targets(&file, Relation::WasGeneratedBy).remove(0);
    let session = targets(&activity, Relation::WasAssociatedWith)
        .into_iter()
        .find(|a| a.starts_with("urn:mcli:agent:session:"))
        .expect("the session, not the product (ADR 0007)");
    assert_eq!(find(&session).types, ["prov:SoftwareAgent"]);
    let person = targets(&session, Relation::ActedOnBehalfOf).remove(0);
    assert!(person.starts_with("urn:mcli:agent:developer:"), "{person}");
    assert_eq!(find(&person).types, ["prov:Person"]);
    // The path is kept on this machine, and nowhere in the export.
    assert!(report.paths[&file][0].ends_with("src/users.ts"));
    let export = report.export().to_string();
    for local in ["users.ts", "session-one", "example.test"] {
        assert!(!export.contains(local), "{export}");
    }
}
