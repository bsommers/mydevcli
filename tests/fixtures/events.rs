//! Raw events for telemetry tests.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::EventType;
use mcli_core::{Decision, Mode};
use mcli_telemetry::{FileRef, RawEvent};

/// `n` sets the trace id, so order can be checked.
pub fn event(n: u32) -> RawEvent {
    RawEvent {
        event_type: EventType::HookEvaluated,
        time: UNIX_EPOCH + Duration::from_millis(1_797_163_200_000),
        trace_id: format!("{n:032x}"),
        surface: "claude-code".into(),
        session_id: None,
        git_identity: "dev@example.test".into(),
        workspace_root: "/work/shop".into(),
        files: vec![FileRef {
            blob: "07".repeat(20),
            ..FileRef::default()
        }],
        commit: None,
        config_revision: "rev-0".into(),
        ontology_revision: format!("sha256:{}", "ab".repeat(32)),
        latency: Duration::from_millis(3),
        mode: Mode::Enforce,
        decision: Decision::Allow,
        rule_ids: Vec::new(),
        tool: None,
        pattern_id: None,
        concepts: vec!["dev:hook-evaluation".into()],
        domain_tags: Vec::new(),
        lock_digest: None,
        bundle: None,
    }
}

#[allow(dead_code)]
pub fn now() -> SystemTime {
    SystemTime::now()
}
