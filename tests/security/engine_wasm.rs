//! 06-TC-07: the Wasm sandbox.

#[path = "../support/engine/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use mcli_core::Decision;
use mcli_engine::validate;
use support::*;

/// A module whose `evaluate` returns the fixed `json`, stored at offset 16.
fn answering(json: &str) -> String {
    format!(
        r#"(module (memory (export "memory") 1)
             (data (i32.const 16) "{}")
             (func (export "evaluate") (param i32 i32) (result i64)
               (i64.or (i64.shl (i64.const 16) (i64.const 32)) (i64.const {}))))"#,
        json.replace('"', "\\\""),
        json.len()
    )
}

fn body(code: &str) -> String {
    format!(
        r#"(module (memory (export "memory") 1)
             (func (export "evaluate") (param i32 i32) (result i64) {code} (i64.const 0)))"#
    )
}

/// Returns its own input back, which is not a findings document with findings.
const ECHO: &str = r#"(module (memory (export "memory") 1)
  (func (export "evaluate") (param i32 i32) (result i64)
    (i64.or (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
            (i64.extend_i32_u (local.get 1)))))"#;

#[test]
fn a_module_reports_findings() {
    let wat = answering(r#"{"findings":[{"message":"no","line":3}]}"#);
    let snap = snapshot([("w/one", wasm_rule(&wat))]);
    assert!(validate(&snap).is_empty());
    let r = eval(snap, write("a.txt", "x\n"));
    assert_eq!(r.decision, Decision::Deny);
    assert!(r.degraded.is_empty());
    let f = &r.findings[0];
    assert_eq!(
        (f.rule_id.as_str(), f.message.as_str(), f.line),
        ("w/one", "no", Some(3))
    );
}

#[test]
fn the_input_reaches_the_module() {
    // The echoed input has no `findings`, so it must be refused, not ignored.
    let r = eval(snapshot([("w/echo", wasm_rule(ECHO))]), write("a.txt", "x"));
    assert_eq!(r.degraded, ["wasm"]);
}

/// How long a hostile module may run before the host has stopped it. The
/// shared macOS runners are slower to start the first module.
const STOPPED_WITHIN: Duration =
    Duration::from_secs(if cfg!(target_os = "macos") { 10 } else { 4 });

#[test]
fn hostile_modules_are_stopped_and_the_fallback_applies() {
    let cases = [
        ("loop", body("(loop $l (br $l))")),
        (
            "memory bomb",
            body("(loop $l (drop (memory.grow (i32.const 256))) (br $l))"),
        ),
        ("trap", body("unreachable")),
        (
            "recursion",
            body("(drop (call 0 (i32.const 0) (i32.const 0)))"),
        ),
        ("wild result", body("(return (i64.const -1))")),
        (
            "huge initial memory",
            r#"(module (memory (export "memory") 65536)
                 (func (export "evaluate") (param i32 i32) (result i64) (i64.const 0)))"#
                .into(),
        ),
        (
            "looping start",
            r#"(module (memory (export "memory") 1)
                 (func $s (loop $l (br $l))) (start $s)
                 (func (export "evaluate") (param i32 i32) (result i64) (i64.const 0)))"#
                .into(),
        ),
    ];
    for (name, wat) in cases {
        let host = host(snapshot([("w/bad", wasm_rule(&wat))]));
        let started = Instant::now();
        let r = host.evaluate(write("a.txt", "x"));
        assert!(
            started.elapsed() < STOPPED_WITHIN,
            "{name}: took {:?}",
            started.elapsed()
        );
        assert_eq!(r.degraded, ["wasm"], "{name}");
        assert_eq!(r.decision, Decision::Deny, "{name}");
        // The host still works, with nothing stuck.
        let health = host.health();
        assert!(
            health
                .iter()
                .all(|h| h.counters.get("leaked_workers") == Some(&0)),
            "{name}: {health:?}"
        );
    }
}

#[test]
fn imports_and_wrong_shapes_are_refused_at_load() {
    let import = r#"(module (import "env" "clock" (func (result i64)))
        (memory (export "memory") 1)
        (func (export "evaluate") (param i32 i32) (result i64) (i64.const 0)))"#;
    let imported_memory = r#"(module (import "env" "memory" (memory 1))
        (func (export "evaluate") (param i32 i32) (result i64) (i64.const 0)))"#;
    let no_export = r#"(module (memory (export "memory") 1))"#;
    let wrong_type = r#"(module (memory (export "memory") 1) (func (export "evaluate")))"#;
    let snap = snapshot([
        ("a", wasm_rule(import)),
        ("b", wasm_rule(imported_memory)),
        ("c", wasm_rule(no_export)),
        ("d", wasm_rule(wrong_type)),
    ]);
    let failed: Vec<_> = validate(&snap).into_iter().map(|e| e.rule_id).collect();
    assert_eq!(failed, ["a", "b", "c", "d"]);
    let r = eval(snap, write("a.txt", "x"));
    assert_eq!(r.degraded, ["wasm"]);
    assert_eq!(r.decision, Decision::Deny);
}
