//! Plan 24, 24-TC-11: `report` with the optional sources absent succeeds and
//! names what is missing.

#[path = "../support/mod.rs"]
mod support;

use mcli_contracts::{parse, Kind};
use serde_json::Value;
use support::{text, Sandbox};

// 24-TC-11
#[test]
fn report_with_no_stores_and_no_providers_succeeds_and_says_so() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");

    for kind in ["summary", "findings", "provenance", "architecture"] {
        let out = sandbox.mcli(&repo, &["report", "--kind", kind, "--json"], b"");
        assert_eq!(out.status.code(), Some(0), "{kind}: {}", text(&out));
        parse(Kind::VerbResult, &out.stdout).unwrap_or_else(|e| panic!("{e:?}"));
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["verb"], "report");
        assert_eq!(result["outcome"], "pass");
        let missing = result["degraded"].to_string();
        let note = result["actions"].to_string();
        assert!(note.contains("not proof of compliance"), "{note}");
        match kind {
            "summary" => {
                for part in ["telemetry", "lineage", "plan 10", "plan 11", "plan 12"] {
                    assert!(missing.contains(part), "{kind}: {part} in {missing}");
                }
            }
            "findings" => assert!(missing.contains("telemetry") && missing.contains("lineage")),
            "provenance" => assert!(missing.contains("lineage")),
            _ => assert!(missing.contains("plan 11"), "{missing}"),
        }
    }

    let out = sandbox.mcli(&repo, &["report"], b"");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("missing or partial: lineage"), "{said}");
}

#[test]
fn a_bad_age_or_kind_is_a_usage_error() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    for args in [
        &["report", "--since", "soon"][..],
        &["report", "--since", "0d"],
        &["report", "--since", "99999999d"],
        &["report", "--kind", "everything"],
    ] {
        let out = sandbox.mcli(&repo, args, b"");
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
    }
    let out = sandbox.mcli(&repo, &["report", "--since", "7d"], b"");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}
