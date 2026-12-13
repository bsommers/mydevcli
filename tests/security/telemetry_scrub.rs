//! 02-TC-06
use mcli_contracts::{parse, Kind};
use serde_json::{json, Value};

const FULL: &str = include_str!("../../contracts/fixtures/valid/telemetry.full.json");

#[test]
fn source_and_path_fields_are_rejected() {
    let cases: [(&str, &str, Value); 8] = [
        ("", "source_code", json!("const k = 1")),
        ("/workspace", "path", json!("src/a.ts")),
        ("/metrics", "diff", json!("@@ -1 +1 @@")),
        ("/actor", "email", json!("a@b.example")),
        ("/workspace", "repo_id", json!("/home/a/repo")),
        ("/metrics", "rule_id", json!("/home/a/repo/x.ts")),
        ("/workspace", "domain_tags", json!(["const k = 1;"])),
        ("/actor", "developer_id", json!("a@b.example")),
    ];
    for (parent, key, value) in cases {
        let mut v: Value = serde_json::from_str(FULL).unwrap();
        v.pointer_mut(parent).unwrap()[key] = value;
        let bytes = serde_json::to_vec(&v).unwrap();
        assert!(parse(Kind::Telemetry, &bytes).is_err(), "{parent}/{key}");
    }
}
