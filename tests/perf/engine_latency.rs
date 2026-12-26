//! 06-TC-11: the latency gate over a golden set with 150 rules loaded.

#[path = "../support/engine/mod.rs"]
mod support;

use std::time::Duration;

use mcli_engine::golden::{run, Case};
use support::*;

#[test]
fn p95_is_under_ten_milliseconds_with_150_rules() {
    let shapes = [
        ("typescript", TS_SQL),
        ("typescript", TS_PII),
        ("python", PY_SQL),
        ("python", PY_PII),
        ("go", GO_SQL),
        ("go", GO_PII),
    ];
    let rules = (0..150).map(|i| {
        let (language, query) = shapes[i % shapes.len()];
        // Distinct text, so each rule is compiled on its own.
        let query = format!("{query}\n; rule {i}");
        (format!("r/{i:03}"), rule(language, &query, None))
    });
    let expect = |prefix: usize| {
        let mut ids: Vec<String> = (0..150)
            .filter(|i| i % shapes.len() == prefix)
            .map(|i| format!("r/{i:03}"))
            .collect();
        ids.sort();
        ids
    };
    let clean = "export function f(a: number) {\n  return a + 1;\n}\n".repeat(60);
    let cases = [
        Case {
            name: "raw sql".into(),
            request: write("a.ts", "db.query(\"a = \" + id);\n"),
            expect: expect(0),
        },
        Case {
            name: "clean typescript".into(),
            request: write("b.ts", &clean),
            expect: Vec::new(),
        },
        Case {
            name: "pii python".into(),
            request: write("c.py", "logger.info(ssn)\n"),
            expect: expect(3),
        },
        Case {
            name: "clean go".into(),
            request: write("d.go", "package d\nfunc f() {}\n"),
            expect: Vec::new(),
        },
    ];
    let report = run(snapshot(rules), &cases, 50);
    println!("{report:?}");
    assert_eq!(report.samples, 200);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    // G2's figure is for the shipped, optimized build (`--release`). Unoptimized
    // builds measure several times slower and only guard against gross regressions.
    let budget = if cfg!(debug_assertions) { 200 } else { 10 };
    assert!(report.passes(Duration::from_millis(budget)), "{report:?}");
}
