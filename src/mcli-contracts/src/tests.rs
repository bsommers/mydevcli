use super::*;
use serde_json::Value;
use std::collections::BTreeSet;

fn fixtures(dir: &str, kind: Kind) -> Vec<(String, Vec<u8>)> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../contracts/fixtures/");
    let mut out: Vec<_> = std::fs::read_dir(format!("{root}{dir}"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_owned();
            (name.split('.').next() == Some(kind.name()))
                .then(|| (name, std::fs::read(&p).unwrap()))
        })
        .collect();
    out.sort();
    out
}

fn roundtrip(kind: Kind, bytes: &[u8]) -> Value {
    fn go<T: serde::de::DeserializeOwned + serde::Serialize>(kind: Kind, b: &[u8]) -> Value {
        serde_json::to_value(decode::<T>(kind, b).unwrap()).unwrap()
    }
    match kind {
        Kind::HookRequest => go::<HookEvalRequest>(kind, bytes),
        Kind::HookResponse => go::<HookEvalResponse>(kind, bytes),
        Kind::InjectRequest => go::<PatternInjectRequest>(kind, bytes),
        Kind::Error => go::<ErrorBody>(kind, bytes),
        Kind::Pack => go::<Pack>(kind, bytes),
        Kind::Lock => go::<Lock>(kind, bytes),
        Kind::Telemetry => go::<TelemetryEnvelope>(kind, bytes),
        Kind::Manifest => go::<CapabilityManifest>(kind, bytes),
        Kind::Health => go::<HealthReport>(kind, bytes),
        Kind::RegistryIndex | Kind::Catalog | Kind::TokenRequest | Kind::Token => {
            parse(kind, bytes).unwrap()
        }
    }
}

const DOCUMENTS: [Kind; 9] = [
    Kind::HookRequest,
    Kind::HookResponse,
    Kind::InjectRequest,
    Kind::Error,
    Kind::Pack,
    Kind::Lock,
    Kind::Telemetry,
    Kind::Manifest,
    Kind::Health,
];

// 02-TC-01
#[test]
fn valid_fixtures_round_trip_unchanged() {
    for kind in DOCUMENTS {
        let found = fixtures("valid", kind);
        assert!(!found.is_empty(), "no fixture for {}", kind.name());
        for (name, bytes) in found {
            let before: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(roundtrip(kind, &bytes), before, "{name}");
        }
    }
}

// 02-TC-02
#[test]
fn invalid_fixtures_are_rejected_naming_the_field() {
    let mut seen = 0;
    for kind in DOCUMENTS {
        for (name, bytes) in fixtures("invalid", kind) {
            let case: Value = serde_json::from_slice(&bytes).unwrap();
            let expect = case["expect"].as_str().unwrap();
            let doc = serde_json::to_vec(&case["document"]).unwrap();
            let faults = parse(kind, &doc).expect_err(&name);
            let text = format!("{faults:?}");
            assert!(text.contains(expect), "{name}: {text}");
            seen += 1;
        }
    }
    assert!(seen >= 16, "{seen}");
}

/// Every property a schema declares, as a path.
fn declared(schema: &Value, root: &Value, at: &str, out: &mut BTreeSet<String>) {
    if let Some(r) = schema["$ref"].as_str() {
        declared(root.pointer(&r[1..]).unwrap(), root, at, out);
    }
    for key in ["anyOf", "oneOf"] {
        for s in schema[key].as_array().into_iter().flatten() {
            declared(s, root, at, out);
        }
    }
    if let Some(props) = schema["properties"].as_object() {
        for (name, s) in props {
            let path = format!("{at}/{name}");
            out.insert(path.clone());
            declared(s, root, &path, out);
        }
    }
    if schema["items"].is_object() {
        declared(&schema["items"], root, at, out);
    }
}

fn present(v: &Value, at: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(map) => {
            for (name, v) in map {
                let path = format!("{at}/{name}");
                out.insert(path.clone());
                present(v, &path, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| present(v, at, out)),
        _ => {}
    }
}

/// Drift guard: with round-tripping, a schema property the Rust types lack fails here.
#[test]
fn fixtures_cover_every_schema_property() {
    for kind in DOCUMENTS {
        let schema = kind.schema();
        let mut want = BTreeSet::new();
        declared(&schema, &schema, "", &mut want);
        let mut have = BTreeSet::new();
        for (_, bytes) in fixtures("valid", kind) {
            present(&serde_json::from_slice(&bytes).unwrap(), "", &mut have);
        }
        let missing: Vec<_> = want.difference(&have).collect();
        assert!(missing.is_empty(), "{}: {missing:?}", kind.name());
    }
}

// 02-TC-05
#[test]
fn unknown_values_from_a_newer_peer_take_the_safest_meaning() {
    let bytes = &fixtures("valid", Kind::HookResponse)[0].1;
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    v["decision"] = "quarantine".into();
    v["mode"] = "audit".into();
    v["findings"][0]["severity"] = "apocalyptic".into();
    let r: HookEvalResponse = serde_json::from_value(v).unwrap();
    assert_eq!(r.decision, mcli_core::Decision::Deny);
    assert_eq!(r.mode, mcli_core::Mode::Enforce);
    assert_eq!(r.findings[0].severity, Severity::Critical);
}

#[test]
fn unknown_trigger_is_an_error_not_a_guess() {
    assert!(serde_json::from_str::<Trigger>("\"OnSave\"").is_err());
}

#[test]
fn unknown_mediation_verdicts_deny() {
    for wire in [0, 4, -1] {
        assert_eq!(mediation_decision(wire), mcli_core::Decision::Deny);
    }
    assert_eq!(mediation_decision(1), mcli_core::Decision::Allow);
}

#[test]
fn an_mcp_tool_call_is_a_telemetry_event() {
    let e: EventType = serde_json::from_str("\"mcp.tool_invoked\"").unwrap();
    assert_eq!(e, EventType::McpToolInvoked);
    let bytes = &fixtures("valid", Kind::Telemetry)[0].1;
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    v["event_type"] = "mcp.tool_invoked".into();
    v.as_object_mut().unwrap().remove("metrics");
    parse(Kind::Telemetry, &serde_json::to_vec(&v).unwrap()).unwrap();
}
