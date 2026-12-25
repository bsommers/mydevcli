//! Forged injection reports: `InjectionRecord::parse` must refuse anything
//! outside the shape the daemon itself produces, or the store would keep a
//! lie as provenance.

use mcli_agent::lineage::InjectionRecord;
use serde_json::{json, Value};

const HEX40: &str = "0123456789abcdef0123456789abcdef01234567";

fn digest() -> String {
    format!("sha256:{}", "0123456789abcdef".repeat(4))
}

fn base() -> Value {
    json!({
        "workspace_root": "/home/user/project",
        "surface": "cli",
        "pattern_id": "logging.setup",
        "concepts": ["lang:rust"],
        "lock_digest": digest(),
        "files": [{ "path": "src/lib.rs", "blob": HEX40, "from": null }],
    })
}

fn with(mutate: impl FnOnce(&mut Value)) -> Value {
    let mut v = base();
    mutate(&mut v);
    v
}

fn accepts(v: &Value) -> bool {
    InjectionRecord::parse(&serde_json::to_vec(v).unwrap()).is_some()
}

fn file_with_path(path: &str) -> Value {
    with(|v| v["files"][0]["path"] = json!(path))
}

#[test]
fn the_well_formed_record_is_accepted() {
    assert!(accepts(&base()));
}

#[test]
fn absolute_paths_are_refused() {
    assert!(!accepts(&file_with_path("/etc/passwd")));
    assert!(!accepts(&file_with_path("/")));
}

#[test]
fn empty_paths_are_refused() {
    assert!(!accepts(&file_with_path("")));
    assert!(!accepts(&file_with_path("a//b")));
    assert!(!accepts(&file_with_path("src/")));
}

#[test]
fn dot_dot_and_dot_components_are_refused() {
    for path in ["..", "../x", "a/../b", "a/..", "./x", "a/./b", "a/.", "."] {
        assert!(!accepts(&file_with_path(path)), "accepted {path:?}");
    }
}

#[test]
fn nul_bytes_in_paths_are_refused() {
    assert!(!accepts(&file_with_path("src/a\u{0}b.rs")));
}

#[test]
fn ordinary_relative_paths_are_accepted() {
    for path in ["src/lib.rs", ".gitignore", "a..b/c.rs", "docs/.hidden/x"] {
        assert!(accepts(&file_with_path(path)), "refused {path:?}");
    }
}

#[test]
fn surface_is_capped_at_64_bytes() {
    assert!(accepts(&with(|v| v["surface"] = json!("s".repeat(64)))));
    assert!(!accepts(&with(|v| v["surface"] = json!("s".repeat(65)))));
}

#[test]
fn lock_digest_must_be_sha256_lowercase_hex() {
    let bad = [
        String::new(),
        "sha256:".into(),
        "0123456789abcdef".repeat(4),
        format!("md5:{}", "0".repeat(32)),
        format!("sha256:{}", "0".repeat(63)),
        format!("sha256:{}", "0".repeat(65)),
        format!("sha256:{}", "A".repeat(64)),
        format!("sha256:{}", "g".repeat(64)),
    ];
    for d in bad {
        assert!(
            !accepts(&with(|v| v["lock_digest"] = json!(d))),
            "accepted {d:?}"
        );
    }
    assert!(accepts(&base()));
}

#[test]
fn concepts_must_match_the_pack_schema_pattern() {
    let bad = [
        "lang",
        "lang:",
        "Lang:rust",
        "lang:Rust",
        "lang: rust",
        "lang:rust:x",
        "1lang:rust",
        "lang:-rust",
        ":rust",
        "lang:rust/x",
    ];
    for c in bad {
        assert!(
            !accepts(&with(|v| v["concepts"] = json!([c]))),
            "accepted {c:?}"
        );
    }
    for c in ["lang:rust", "framework.web:axum-0.8", "a:b_c"] {
        assert!(
            accepts(&with(|v| v["concepts"] = json!([c]))),
            "refused {c:?}"
        );
    }
}

#[test]
fn concept_length_is_capped_at_96() {
    let long = format!("a:{}", "b".repeat(94));
    assert_eq!(long.len(), 96);
    assert!(accepts(&with(|v| v["concepts"] = json!([long]))));
    let longer = format!("a:{}", "b".repeat(95));
    assert!(!accepts(&with(|v| v["concepts"] = json!([longer]))));
}

#[test]
fn concepts_are_capped_at_32_and_unique() {
    let many: Vec<String> = (0..33).map(|i| format!("lang:c{i}")).collect();
    assert!(!accepts(&with(|v| v["concepts"] = json!(many))));
    let most: Vec<String> = (0..32).map(|i| format!("lang:c{i}")).collect();
    assert!(accepts(&with(|v| v["concepts"] = json!(most))));
    assert!(!accepts(&with(
        |v| v["concepts"] = json!(["lang:rust", "lang:rust"])
    )));
}

#[test]
fn files_are_capped() {
    let entry = json!({ "path": "src/lib.rs", "blob": HEX40, "from": null });
    let over: Vec<Value> = vec![entry.clone(); 1025];
    assert!(!accepts(&with(|v| v["files"] = json!(over))));
    let at_cap: Vec<Value> = vec![entry; 1024];
    assert!(accepts(&with(|v| v["files"] = json!(at_cap))));
}
