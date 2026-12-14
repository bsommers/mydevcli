//! What a hook evaluation leaves behind (IF-05). Only the facts are collected
//! here; `mcli-telemetry` decides what of them may be kept.

use std::time::{Duration, SystemTime};

use mcli_contracts::{
    BindingKind, EventType, HookEvalRequest, HookEvalResponse, Payload, Registry,
};
use mcli_core::{Decision, Mode};
use mcli_domain::policy::PolicySnapshot;
use mcli_telemetry::{digest, RawEvent};

/// Files of one request recorded as used.
const MAX_FILES: usize = 32;

/// The part taken from the request, before evaluation consumes it. Content is
/// reduced to digests here, so none is queued.
pub(crate) fn seen(request: &HookEvalRequest) -> RawEvent {
    let registry = Registry::builtin();
    let trigger = serde_json::to_value(request.trigger).unwrap_or_default();
    let concepts = registry
        .bound(BindingKind::EventType, "hook.evaluated")
        .iter()
        .chain(registry.bound(BindingKind::Trigger, trigger.as_str().unwrap_or_default()))
        .cloned()
        .collect();
    let content_digests = match &request.payload {
        Payload::FileWrite { content, .. } => vec![digest(content.as_bytes())],
        Payload::Git { staged } => staged
            .iter()
            .take(MAX_FILES)
            .map(|file| digest(file.blob_sha.as_bytes()))
            .collect(),
        Payload::ToolCall { .. } => Vec::new(),
    };
    RawEvent {
        event_type: EventType::HookEvaluated,
        time: SystemTime::now(),
        trace_id: request.trace_id.clone(),
        surface: request.actor.surface.clone(),
        session_id: request.actor.session_id.clone(),
        git_identity: String::new(),
        workspace_root: request.workspace_root.clone(),
        content_digests,
        config_revision: String::new(),
        ontology_revision: String::new(),
        latency: Duration::ZERO,
        mode: Mode::Enforce,
        decision: Decision::Allow,
        rule_ids: Vec::new(),
        pattern_id: None,
        concepts,
        domain_tags: Vec::new(),
        lock_digest: None,
    }
}

/// Add what was decided. Only rules of the loaded policy are named: an
/// evaluator may put anything, request text included, in a finding.
pub(crate) fn concluded(
    mut event: RawEvent,
    response: &HookEvalResponse,
    snapshot: &PolicySnapshot,
    latency: Duration,
) -> RawEvent {
    for finding in &response.findings {
        if snapshot.rules.contains_key(&finding.rule_id) {
            event.rule_ids.push(finding.rule_id.clone());
            event.concepts.extend(finding.concepts.iter().cloned());
        }
    }
    event.time = SystemTime::now();
    event.latency = latency;
    event.mode = response.mode;
    event.decision = response.decision;
    event.config_revision.clone_from(&response.config_revision);
    event.ontology_revision = response.ontology_revision.clone().unwrap_or_default();
    event.pattern_id.clone_from(&response.remediation_pattern);
    event
}
