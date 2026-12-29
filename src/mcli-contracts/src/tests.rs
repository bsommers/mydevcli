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
        Kind::Registry => go::<RegistryDocument>(kind, bytes),
        Kind::OrgConfig => go::<OrgConfig>(kind, bytes),
        Kind::OrgMcp => go::<OrgMcpResponse>(kind, bytes),
        Kind::VerbResult => go::<VerbResult>(kind, bytes),
        Kind::RegistryIndex | Kind::Catalog | Kind::TokenRequest | Kind::Token => {
            parse(kind, bytes).unwrap()
        }
    }
}

const DOCUMENTS: [Kind; 13] = [
    Kind::VerbResult,
    Kind::OrgConfig,
    Kind::OrgMcp,
    Kind::HookRequest,
    Kind::HookResponse,
    Kind::InjectRequest,
    Kind::Error,
    Kind::Pack,
    Kind::Lock,
    Kind::Telemetry,
    Kind::Manifest,
    Kind::Health,
    Kind::Registry,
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

// 14-TC-07
#[test]
fn a_broken_registry_is_rejected_naming_the_concept() {
    let bytes = &fixtures("valid", Kind::Registry)[0].1;
    let good: Value = serde_json::from_slice(bytes).unwrap();
    Registry::parse(bytes).unwrap();
    type Change = fn(&mut Value);
    let cases: [(Change, &str); 8] = [
        (
            |v| v["concepts"][1]["id"] = v["concepts"][0]["id"].clone(),
            "duplicate id",
        ),
        (
            |v| v["concepts"][1]["iri"] = v["concepts"][0]["iri"].clone(),
            "duplicate IRI",
        ),
        (
            |v| v["concepts"][1]["parents"] = serde_json::json!(["x:missing"]),
            "x:missing",
        ),
        (
            |v| v["concepts"][0]["parents"] = serde_json::json!(["dev:commit"]),
            "tier inversion",
        ),
        (
            |v| v["concepts"][2]["parents"] = serde_json::json!(["dev:commit"]),
            "cycle",
        ),
        (
            |v| v["concepts"][2]["replaced_by"] = "x:gone".into(),
            "x:gone",
        ),
        (
            |v| v["bindings"][0]["concepts"] = serde_json::json!(["x:unbound"]),
            "x:unbound",
        ),
        (
            |v| {
                let again = v["bindings"][0].clone();
                v["bindings"].as_array_mut().unwrap().push(again);
            },
            "duplicate binding",
        ),
    ];
    for (change, expect) in cases {
        let mut v = good.clone();
        change(&mut v);
        let faults = Registry::parse(&serde_json::to_vec(&v).unwrap()).unwrap_err();
        let text = format!("{faults:?}");
        assert!(text.contains(expect), "{expect}: {text}");
    }
}

#[test]
fn providers_never_reference_each_other_and_prov_stays_consistent() {
    let mut v = serde_json::to_value(Registry::builtin().document()).unwrap();
    let concepts = v["concepts"].as_array_mut().unwrap();
    for c in concepts.iter_mut() {
        if c["id"] == "cloud.aws:identity" {
            c["links"] = serde_json::json!([{"rel": "like", "id": "cloud.gcp:identity"}]);
        }
        if c["id"] == "dev:commit" {
            c["parents"] = serde_json::json!(["prov:activity", "prov:entity"]);
        }
    }
    let faults = Registry::parse(&serde_json::to_vec(&v).unwrap()).unwrap_err();
    let text = format!("{faults:?}");
    assert!(text.contains("another provider"), "{text}");
    assert!(text.contains("activity and an entity"), "{text}");
}

#[test]
fn removed_and_redefined_ids_are_breaking() {
    let old = Registry::builtin();
    let changed = |change: fn(&mut RegistryDocument)| {
        let mut document = old.document().clone();
        change(&mut document);
        let new = Registry::parse(&serde_json::to_vec(&document).unwrap()).unwrap();
        registry_breaking_changes(old, &new)
    };
    assert!(changed(|_| {}).is_empty());
    let found = changed(|d| d.concepts.retain(|c| c.id != "payments:payment"));
    assert_eq!(found, ["payments:payment removed"]);
    let found = changed(|d| {
        let c = d.concepts.iter_mut().find(|c| c.id == "payments:payment");
        c.unwrap().iri = "payments#Other".into();
    });
    assert_eq!(found, ["payments:payment redefined"]);
}

#[test]
fn the_revision_ignores_order_and_follows_content() {
    let old = Registry::builtin();
    let reload = |d: &RegistryDocument| Registry::parse(&serde_json::to_vec(d).unwrap()).unwrap();
    let mut document = old.document().clone();
    document.concepts.reverse();
    document.bindings.reverse();
    assert_eq!(reload(&document).revision(), old.revision());
    document.concepts[0].label.push('!');
    assert_ne!(reload(&document).revision(), old.revision());
    assert!(old.revision().starts_with("sha256:") && old.revision().len() == 71);
}

#[test]
fn the_base_iri_is_configuration() {
    struct Vars(Option<&'static str>);
    impl mcli_core::Env for Vars {
        fn var(&self, key: &str) -> Option<std::ffi::OsString> {
            assert_eq!(key, BASE_IRI_VAR);
            self.0.map(Into::into)
        }
    }
    let registry = Registry::builtin();
    let configured = base_iri(&Vars(None)).unwrap();
    assert!(configured.ends_with('/'));
    let other = base_iri(&Vars(Some("https://example.org/onto/"))).unwrap();
    assert_eq!(
        registry.iri("sec:sql-injection", &other).unwrap(),
        "https://example.org/onto/sec#SqlInjection"
    );
    assert_eq!(
        registry.iri("prov:activity", &other).unwrap(),
        "http://www.w3.org/ns/prov#Activity"
    );
    assert_eq!(registry.iri("x:none", &other), None);
    for bad in ["", "example.org/", "https://example.org", "https://a b/"] {
        assert!(base_iri(&Vars(Some(bad))).is_err(), "{bad:?}");
    }
    // Our own terms are written relative to the base, never with it.
    for c in registry.concepts().filter(|c| c.tier >= 3) {
        assert!(!c.iri.contains("://"), "{}", c.iri);
    }
}

#[test]
fn contract_concepts_are_bounded_unique_ids() {
    let bytes = &fixtures("valid", Kind::HookResponse)[0].1;
    let good: Value = serde_json::from_slice(bytes).unwrap();
    let many: Vec<String> = (0..33).map(|i| format!("sec:c{i}")).collect();
    for bad in [
        serde_json::json!(["Not An Id"]),
        serde_json::json!(["sec:a", "sec:a"]),
        serde_json::json!(many),
    ] {
        let mut v = good.clone();
        v["findings"][0]["concepts"] = bad.clone();
        assert!(
            parse(Kind::HookResponse, &serde_json::to_vec(&v).unwrap()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn documents_without_concepts_still_parse() {
    let pack = br#"{"apiVersion":"mcli/v1","kind":"Pack","name":"a","version":"1.0.0",
        "class":"security","rules":[{"id":"r","engine":"wasm","source":"r.wasm",
        "severity":"low","default_mode":"warn","on_unavailable":"skip"}]}"#;
    let pack: Pack = decode(Kind::Pack, pack).unwrap();
    assert!(pack.rules[0].concepts.is_empty() && pack.ontology_revision.is_none());
}

#[test]
fn new_event_types_carry_no_hook_metrics() {
    let bytes = &fixtures("valid", Kind::Telemetry)[0].1;
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    v.as_object_mut().unwrap().remove("metrics");
    for name in ["verb.ran", "agent.action", "pack.built", "ontology.built"] {
        v["event_type"] = name.into();
        let e: TelemetryEnvelope =
            decode(Kind::Telemetry, &serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(serde_json::to_value(e.event_type).unwrap(), name);
    }
}

#[test]
fn mediation_requests_carry_concepts() {
    let request = pb::mcli::mediation::v1::MediationRequest {
        concepts: vec!["sec:sql-injection".into()],
        ontology_revision: Registry::builtin().revision().into(),
        ..Default::default()
    };
    assert_eq!(request.concepts.len(), 1);
}

// ADR 0008
#[test]
fn an_unknown_pack_class_is_an_error_never_org() {
    assert_eq!(
        serde_json::from_str::<PackClass>("\"org\"").unwrap(),
        PackClass::Org
    );
    for other in ["Org", "organisation", ""] {
        assert!(serde_json::from_value::<PackClass>(other.into()).is_err());
    }
}

#[test]
fn an_org_pack_carries_no_rules_or_patterns() {
    let pack = |body: &str| {
        format!(
            r#"{{"apiVersion":"mcli/v1","kind":"Pack","name":"a","version":"1.0.0",
               "class":"org"{body}}}"#
        )
    };
    parse(Kind::Pack, pack("").as_bytes()).unwrap();
    for (body, field) in [
        (
            r#","rules":[{"id":"r","engine":"wasm","source":"r.wasm","severity":"low",
                "default_mode":"warn","on_unavailable":"skip"}]"#,
            "/rules",
        ),
        (
            r#","patterns":[{"id":"p","version":"1.0.0","files":"t/"}]"#,
            "/patterns",
        ),
    ] {
        let faults = parse(Kind::Pack, pack(body).as_bytes()).unwrap_err();
        assert!(faults.iter().any(|f| f.field == field), "{faults:?}");
    }
}

#[test]
fn org_servers_are_usable_only_in_state_ok() {
    let bytes = &fixtures("valid", Kind::OrgMcp)[0].1;
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    let read = |v: &Value| serde_json::from_value::<OrgMcpResponse>(v.clone()).unwrap();
    assert_eq!(read(&v).approved().len(), 2);
    for state in ["none", "strict", "a-newer-state"] {
        v["state"] = state.into();
        assert!(read(&v).approved().is_empty(), "{state}");
    }
    assert_eq!(read(&v).state, OrgState::Strict);
}

#[test]
fn a_server_without_limits_gets_the_defaults() {
    let bytes = &fixtures("valid", Kind::OrgConfig)[0].1;
    let mut v: Value = serde_json::from_slice(bytes).unwrap();
    let server = v["mcp"]["servers"][0].as_object_mut().unwrap();
    server.remove("timeout_ms");
    server.remove("max_output_bytes");
    let doc: OrgConfig = decode(Kind::OrgConfig, &serde_json::to_vec(&v).unwrap()).unwrap();
    let server = &doc.mcp.unwrap().servers[0];
    assert_eq!(server.timeout_ms, DEFAULT_MCP_TIMEOUT_MS);
    assert_eq!(server.max_output_bytes, DEFAULT_MCP_MAX_OUTPUT_BYTES);
}

/// The daemon serves what the document holds; the two schemas must agree.
#[test]
fn the_served_server_shape_is_the_documents() {
    let document = Kind::OrgConfig.schema();
    let served = Kind::OrgMcp.schema();
    let a = &document["properties"]["mcp"]["properties"]["servers"]["items"]["properties"];
    let b = &served["components"]["schemas"]["OrgMcpResponse"]["properties"]["servers"]["items"]
        ["properties"];
    assert!(a.is_object());
    assert_eq!(a, b);
}
