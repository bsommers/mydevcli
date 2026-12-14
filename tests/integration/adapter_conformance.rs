//! Plan 04, TC-11: every registered adapter runs the same cases, from fixtures.
//! A new adapter adds fixtures and a registry entry, nothing here.

#[path = "../support/mod.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;

use mcli_contracts::{HookEvalRequest, Kind};
use serde_json::Value;
use support::{text, write, Sandbox};

const REQUIRED: [&str; 8] = [
    "allow",
    "deny",
    "patch",
    "mcp_call",
    "malformed",
    "daemon_down",
    "daemon_down_closed",
    "refused_closed",
];

#[test]
fn every_registered_adapter_passes_the_shared_cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/fixtures/harness");
    assert!(!mcli_cli::adapters::REGISTRY.is_empty());
    for adapter in mcli_cli::adapters::REGISTRY {
        let dir = root.join(adapter.name);
        for case in REQUIRED {
            let file = dir.join(format!("{case}.json"));
            assert!(file.is_file(), "{} has no {case} fixture", adapter.name);
        }
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            run(adapter.name, &path);
        }
    }
}

fn run(harness: &str, fixture: &Path) {
    let sandbox = Sandbox::new();
    let ws = sandbox.repo("ws");
    let raw = std::fs::read_to_string(fixture)
        .unwrap()
        .replace("${WS}", ws.to_str().unwrap());
    let case: Value = serde_json::from_str(&raw).unwrap();
    let name = format!(
        "{harness}/{}",
        fixture.file_name().unwrap().to_string_lossy()
    );

    for (path, contents) in case["files"].as_object().into_iter().flatten() {
        write(&ws.join(path), contents.as_str().unwrap());
    }
    if case["class"] == "critical" {
        sandbox.critical(&ws);
    }
    let seen = if case["daemon"].is_null() {
        sandbox.keep_daemon_down();
        None
    } else {
        let daemon = case["daemon"].clone();
        Some(sandbox.fake_daemon(Arc::new(move |_| {
            (
                daemon["status"].as_u64().unwrap() as u16,
                daemon["body"].clone(),
            )
        })))
    };

    let input = match case["input_raw"].as_str() {
        Some(raw) => raw.to_string(),
        None => case["input"].to_string(),
    };
    let expect = &case["expect"];
    let phase = if case["input"]["hook_event_name"] == "PostToolUse" {
        "post"
    } else {
        "pre"
    };
    let home = sandbox.mcli_home();
    let event = format!("ai:{harness}:{phase}");
    let out = sandbox.mcli(
        &ws,
        &["hook", "--home", home.to_str().unwrap(), &event],
        input.as_bytes(),
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        expect["exit"].as_i64().map(|c| c as i32),
        "{name}: {}",
        text(&out)
    );
    if let Some(exact) = expect["stdout"].as_str() {
        assert_eq!(stdout, exact, "{name}");
    }
    for needle in expect["stderr"].as_array().into_iter().flatten() {
        assert!(
            stderr.contains(needle.as_str().unwrap()),
            "{name}: {stderr}"
        );
    }
    if let Some([field, needle]) = expect["stdout_json"].as_array().map(Vec::as_slice) {
        let json: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{name}: {e}"));
        let shown = json[field.as_str().unwrap()].as_str().unwrap_or_default();
        assert!(shown.contains(needle.as_str().unwrap()), "{name}: {stdout}");
        // An allow must never skip the harness's own permission prompt.
        assert!(!stdout.contains("permissionDecision"), "{name}: {stdout}");
    }

    let Some(seen) = seen else { return };
    let seen = seen.lock().unwrap();
    if expect["no_request"] == true {
        assert!(seen.is_empty(), "{name}: {seen:?}");
        return;
    }
    assert_eq!(seen.len(), 1, "{name}: {}", text(&out));
    let bytes = seen[0].to_string();
    let request: HookEvalRequest = mcli_contracts::decode(Kind::HookRequest, bytes.as_bytes())
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    assert_eq!(request.workspace_root, ws.to_str().unwrap(), "{name}");
    assert_eq!(request.actor.surface, harness, "{name}");
    if !expect["payload"].is_null() {
        assert_eq!(seen[0]["payload"], expect["payload"], "{name}");
        assert_eq!(seen[0]["trigger"], expect["trigger"], "{name}");
    }
}
