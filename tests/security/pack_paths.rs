//! 02-TC-03
use mcli_contracts::{decode, Kind, Pack};
use serde_json::json;

fn pack(source: &str, second_id: &str) -> Vec<u8> {
    let rule = |id: &str, source: &str| {
        json!({"id":id,"engine":"wasm","source":source,"severity":"low",
               "default_mode":"shadow","on_unavailable":"skip"})
    };
    serde_json::to_vec(&json!({"apiVersion":"mcli/v1","kind":"Pack","name":"org/p",
        "version":"1.0.0","class":"domain",
        "rules":[rule("a/one", source), rule(second_id, "rules/two.wasm")]}))
    .unwrap()
}

#[test]
fn good_pack_is_accepted() {
    decode::<Pack>(Kind::Pack, &pack("rules/one.wasm", "a/two")).unwrap();
}

#[test]
fn duplicate_ids_and_escaping_paths_are_rejected() {
    for (source, id, expect) in [
        ("rules/one.wasm", "a/one", "duplicate"),
        ("../one.wasm", "a/two", "source"),
        ("rules/../../one.wasm", "a/two", "source"),
        ("/etc/passwd", "a/two", "source"),
        ("C:\\one.wasm", "a/two", "source"),
        ("rules\\..\\one.wasm", "a/two", "source"),
        ("a\u{0}b", "a/two", "source"),
    ] {
        let faults = decode::<Pack>(Kind::Pack, &pack(source, id)).expect_err(source);
        assert!(
            format!("{faults:?}").contains(expect),
            "{source:?}: {faults:?}"
        );
    }
}
