//! 06-TC-06 (hostile file content) and 06-TC-08 (deadline).

#[path = "../support/engine/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use mcli_core::Decision;
use mcli_domain::host::{EvalContext, Evaluator};
use mcli_engine::TreeSitterEvaluator;
use support::*;

fn rules() -> std::sync::Arc<mcli_domain::policy::PolicySnapshot> {
    snapshot([("r", rule("typescript", GOLDEN_QUERY, Some(PARAMETERIZE)))])
}

#[test]
fn broken_and_odd_content_does_not_crash() {
    let host = host(rules());
    for content in [
        "",
        "\u{feff}",
        "}}}}((((",
        "db.query(\"a = \" + id); }}}} class {",
        "\0\0\u{1}\u{7f}binary\0db.query(\"a\" + b)",
        "\u{feff}db.query(\"a = \" + id);\r\n",
        "db.query(\"a = \" + id);\rf();\r",
        "const a = \"unterminated",
    ] {
        let r = host.evaluate(write("a.ts", content));
        assert!(r.degraded.is_empty(), "{content:?}");
    }
    let deep = format!("{}1{}", "(".repeat(20_000), ")".repeat(20_000));
    let _ = host.evaluate(write("a.ts", &deep));
}

#[test]
fn an_oversized_file_is_reported_as_degraded() {
    let content = "var a=1;".repeat(10 * 1024 * 1024 / 8);
    let host = host(rules());
    let r = host.evaluate(write("a.ts", &content));
    assert_eq!(r.degraded, ["treesitter"]);
    assert_eq!(r.decision, Decision::Deny);
    // A file no rule applies to is not degraded.
    assert!(host.evaluate(write("a.bin", &content)).degraded.is_empty());
}

const CATASTROPHIC: &str = "(program (_)* @a (_)* @b (_)* @c (_)* @violation)";

#[test]
fn a_catastrophic_query_stops_at_the_deadline() {
    let content = "f(a);\n".repeat(20_000);
    let host = host_within(
        snapshot([("slow", rule("typescript", CATASTROPHIC, None))]),
        Duration::from_millis(50),
    );
    let started = Instant::now();
    let r = host.evaluate(write("a.ts", &content));
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(r.degraded, ["treesitter"]);
    assert_eq!(r.decision, Decision::Deny);
    // The thread gives up too, rather than running on in the daemon.
    std::thread::sleep(Duration::from_millis(500));
    let health = host.health();
    assert!(
        health
            .iter()
            .all(|h| h.counters.get("leaked_workers") == Some(&0)),
        "{health:?}"
    );
}

#[test]
fn a_passed_deadline_is_an_error_not_a_clean_result() {
    let ctx = EvalContext {
        deadline: Instant::now(),
        snapshot: rules(),
    };
    let found = TreeSitterEvaluator::default().evaluate(&write("a.ts", "f();\n"), &ctx);
    assert!(found.is_err());
}
