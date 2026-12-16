//! What a hook evaluation leaves behind (IF-05). Only the facts are collected
//! here; `mcli-telemetry` decides what of them may be kept.

use std::time::{Duration, SystemTime};

use mcli_contracts::{
    BindingKind, EventType, HookEvalRequest, HookEvalResponse, Payload, Registry, Trigger,
};
use mcli_core::{Decision, Mode};
use mcli_domain::policy::PolicySnapshot;
use mcli_telemetry::{blob_id, FileRef, RawEvent};

use crate::lineage::{CommitFile, CommitRecord, InjectionRecord, McpEvent, McpRecord};

/// Files of one event; a longer list is cut by the scrubber.
const MAX_FILES: usize = 32;

/// An event of `event_type` with nothing decided.
fn blank(event_type: EventType, surface: &str, root: &str, concepts: Vec<String>) -> RawEvent {
    RawEvent {
        event_type,
        time: SystemTime::now(),
        trace_id: String::new(),
        surface: surface.into(),
        session_id: None,
        git_identity: String::new(),
        workspace_root: root.into(),
        files: Vec::new(),
        commit: None,
        config_revision: String::new(),
        ontology_revision: String::new(),
        latency: Duration::ZERO,
        mode: Mode::Enforce,
        decision: Decision::Allow,
        rule_ids: Vec::new(),
        pattern_id: None,
        tool: None,
        concepts,
        domain_tags: Vec::new(),
        lock_digest: None,
        bundle: None,
    }
}

/// The part taken from the request, before evaluation consumes it. Content is
/// reduced to blob ids here, so none is queued.
pub(crate) fn seen(request: &HookEvalRequest) -> RawEvent {
    let registry = Registry::builtin();
    let trigger = serde_json::to_value(request.trigger).unwrap_or_default();
    let concepts = registry
        .bound(BindingKind::EventType, "hook.evaluated")
        .iter()
        .chain(registry.bound(BindingKind::Trigger, trigger.as_str().unwrap_or_default()))
        .cloned()
        .collect();
    let mut event = blank(
        EventType::HookEvaluated,
        &request.actor.surface,
        &request.workspace_root,
        concepts,
    );
    event.trace_id.clone_from(&request.trace_id);
    event.session_id.clone_from(&request.actor.session_id);
    // After a tool has run, the content it names is what it wrote.
    let written = request.trigger == Trigger::PostToolUse;
    event.files = match &request.payload {
        Payload::FileWrite { path, content } => vec![FileRef {
            blob: blob_id(content.as_bytes()),
            path: Some(path.clone()),
            from: None,
            written,
        }],
        Payload::Git { staged } => staged
            .iter()
            .take(MAX_FILES)
            .map(|file| FileRef {
                blob: file.blob_sha.clone(),
                path: Some(file.path.clone()),
                from: None,
                written: false,
            })
            .collect(),
        Payload::ToolCall { .. } => Vec::new(),
    };
    event
}

/// The local configuration was taken up, or could not be.
pub(crate) fn configured(applied: bool, snapshot: &PolicySnapshot) -> RawEvent {
    let (event_type, name) = match applied {
        true => (EventType::ConfigApplied, "config.applied"),
        false => (EventType::ConfigRejected, "config.rejected"),
    };
    let concepts = Registry::builtin()
        .bound(BindingKind::EventType, name)
        .to_vec();
    let mut event = blank(event_type, "mcli-agent", "", concepts);
    event.config_revision.clone_from(&snapshot.revision);
    event
        .ontology_revision
        .clone_from(&snapshot.ontology_revision);
    event
}

/// A git hook run with a bypass, naming the rules that only recorded.
pub(crate) fn bypassed(evaluated: &RawEvent, rules: Vec<String>) -> RawEvent {
    let mut event = evaluated.clone();
    event.event_type = EventType::HookBypassed;
    event.concepts = Registry::builtin()
        .bound(BindingKind::EventType, "hook.bypassed")
        .to_vec();
    event.rule_ids = rules;
    event
}

/// A commit, as one event for every [`MAX_FILES`] files.
pub(crate) fn committed(record: &CommitRecord, snapshot: &PolicySnapshot) -> Vec<RawEvent> {
    let concepts = Registry::builtin()
        .bound(BindingKind::EventType, "verb.ran")
        .to_vec();
    let event = |files: &[crate::lineage::CommitFile]| {
        let mut event = blank(
            EventType::VerbRan,
            "git",
            &record.workspace_root,
            concepts.clone(),
        );
        event.commit = Some(record.commit.clone());
        event.config_revision.clone_from(&snapshot.revision);
        event
            .ontology_revision
            .clone_from(&snapshot.ontology_revision);
        event.files = files
            .iter()
            .map(|file| FileRef {
                blob: file.blob.clone(),
                path: Some(file.path.clone()),
                from: file.from.clone(),
                written: false,
            })
            .collect();
        event
    };
    record.files.chunks(MAX_FILES).map(event).collect()
}

/// A pattern written into a workspace, as one event for every [`MAX_FILES`].
pub(crate) fn injected(record: &InjectionRecord, snapshot: &PolicySnapshot) -> Vec<RawEvent> {
    let mut concepts = Registry::builtin()
        .bound(BindingKind::EventType, "pattern.injected")
        .to_vec();
    concepts.extend(record.concepts.iter().cloned());
    let event = |files: &[CommitFile]| {
        let mut event = blank(
            EventType::PatternInjected,
            &record.surface,
            &record.workspace_root,
            concepts.clone(),
        );
        event.pattern_id = Some(record.pattern_id.clone());
        event.lock_digest = Some(record.lock_digest.clone());
        event.config_revision.clone_from(&snapshot.revision);
        event
            .ontology_revision
            .clone_from(&snapshot.ontology_revision);
        event.files = files
            .iter()
            .map(|file| FileRef {
                blob: file.blob.clone(),
                path: Some(file.path.clone()),
                from: file.from.clone(),
                written: true,
            })
            .collect();
        event
    };
    // An injection that only wrote the lock is still recorded.
    match record.files.is_empty() {
        true => vec![event(&[])],
        false => record.files.chunks(MAX_FILES).map(event).collect(),
    }
}

/// A proxied MCP tool that was called, or withheld.
pub(crate) fn proxied(record: &McpRecord, snapshot: &PolicySnapshot) -> RawEvent {
    let (event_type, name) = match record.event {
        McpEvent::Invoked => (EventType::McpToolInvoked, "mcp.tool_invoked"),
        McpEvent::Withheld => (EventType::McpToolWithheld, "mcp.tool_withheld"),
    };
    let concepts = Registry::builtin()
        .bound(BindingKind::EventType, name)
        .to_vec();
    let mut event = blank(
        event_type,
        &record.surface,
        &record.workspace_root,
        concepts,
    );
    event.tool = Some((record.server.clone(), record.tool.clone()));
    event.config_revision.clone_from(&snapshot.revision);
    event
        .ontology_revision
        .clone_from(&snapshot.ontology_revision);
    event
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
