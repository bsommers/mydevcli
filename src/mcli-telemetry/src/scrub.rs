//! The only way from what happened to what is stored or sent. An allow-list:
//! the envelope is built field by field, and each value is a keyed hash, a
//! member of a known set or a string of a checked shape.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::{
    base_iri, EventType, Metrics, Provenance, Registry, TelemetryActor, TelemetryEnvelope,
    TelemetryWorkspace,
};
use mcli_core::{Decision, Env, Mode};
use serde_json::{json, Value};

use crate::keys::{random_hex, Keys};

/// An action as the agent saw it. Holds raw identity and paths, so it is never
/// stored or sent; only [`scrub`] reads it.
#[derive(Debug, Clone)]
pub struct RawEvent {
    pub event_type: EventType,
    pub time: SystemTime,
    pub trace_id: String,
    pub surface: String,
    /// The assistant's session, if it named one.
    pub session_id: Option<String>,
    /// Empty: the recorder looks it up.
    pub git_identity: String,
    pub workspace_root: String,
    /// SHA-256 of each file version used.
    pub content_digests: Vec<[u8; 32]>,
    pub config_revision: String,
    pub ontology_revision: String,
    pub latency: Duration,
    pub mode: Mode,
    pub decision: Decision,
    /// Rules of the loaded policy only.
    pub rule_ids: Vec<String>,
    pub pattern_id: Option<String>,
    pub concepts: Vec<String>,
    pub domain_tags: Vec<String>,
    pub lock_digest: Option<String>,
}

/// Surfaces that may be named; anything else is `other`.
const SURFACES: [&str; 14] = [
    "agy",
    "claude-code",
    "cli",
    "codex",
    "copilot",
    "cursor",
    "gemini",
    "git",
    "jetbrains",
    "junie",
    "opencode",
    "pi",
    "vscode",
    "windsurf",
];
/// Of the empty input: no lock is in force.
const NO_LOCK: &str = "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const MAX_LIST: usize = 32;

/// `[a-z0-9][a-z0-9_.-]{0,63}`, as the schema asks of names.
fn is_name(s: &str) -> bool {
    let first = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    s.len() <= 64
        && s.bytes().next().is_some_and(first)
        && s.bytes().all(|b| first(b) || b"_.-".contains(&b))
}

fn is_rule_id(s: &str) -> bool {
    s.len() <= 200
        && s.split('/').all(|part| {
            part.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:").is_some_and(|h| is_hex(h, 64))
}

/// RFC 3339 in UTC to the millisecond.
pub(crate) fn rfc3339(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60,
        since.subsec_millis()
    )
}

/// Nothing is read from the environment: the configured base only.
struct NoEnv;

impl Env for NoEnv {
    fn var(&self, _: &str) -> Option<std::ffi::OsString> {
        None
    }
}

pub fn scrub(raw: RawEvent, keys: &Keys) -> TelemetryEnvelope {
    // No `..`: a new field does not compile until someone decides what of it,
    // if anything, leaves this function.
    let RawEvent {
        event_type,
        time,
        trace_id,
        surface,
        session_id,
        git_identity,
        workspace_root,
        content_digests,
        config_revision,
        ontology_revision,
        latency,
        mode,
        decision,
        rule_ids,
        pattern_id,
        concepts,
        domain_tags,
        lock_digest,
    } = raw;

    let event_id = random_hex(16);
    let version = env!("CARGO_PKG_VERSION");
    let developer_id = keys.hash("developer", git_identity.as_bytes());
    let surface = SURFACES
        .iter()
        .find(|s| **s == surface)
        .map_or("other", |s| s)
        .to_string();
    let registry = Registry::builtin();
    let concepts: Vec<String> = concepts
        .into_iter()
        .filter(|id| registry.get(id).is_some_and(|c| c.tier >= 3))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(MAX_LIST)
        .collect();
    let ontology_revision = Some(ontology_revision).filter(|r| is_digest(r));
    let rule_ids: Vec<String> = rule_ids
        .into_iter()
        .filter(|r| is_rule_id(r))
        .take(MAX_LIST)
        .collect();
    let latency_ms = latency.as_micros() as f64 / 1000.0;

    // PROV-O (G15): what was used and generated, by which agent, for whom.
    let id = |iri: String| json!({ "@id": iri });
    let entity = |iri: &str| json!({ "@id": iri, "@type": "prov:Entity" });
    let person = format!("urn:mcli:agent:developer:{developer_id}");
    let session = match session_id {
        Some(s) => format!(
            "urn:mcli:agent:session:{}",
            keys.hash("session", s.as_bytes())
        ),
        None => format!("urn:mcli:agent:{surface}"),
    };
    let daemon = format!("urn:mcli:agent:mcli-agent@{version}");
    let mut used: Vec<String> = Vec::new();
    if is_name(&config_revision.to_ascii_lowercase()) {
        used.push(format!("urn:mcli:config:{config_revision}"));
    }
    if let Some(revision) = &ontology_revision {
        used.push(format!("urn:mcli:ontology:{revision}"));
    }
    used.extend(rule_ids.iter().map(|r| format!("urn:mcli:rule:{r}")));
    used.extend(
        content_digests
            .iter()
            .take(MAX_LIST)
            .map(|d| format!("urn:mcli:file:{}", keys.hash("file", d))),
    );
    let activity = format!("urn:mcli:activity:{event_id}");
    let ended = rfc3339(time);
    let started = rfc3339(time.checked_sub(latency).unwrap_or(time));
    let mut graph: Vec<Value> = used.iter().map(|iri| entity(iri)).collect();
    graph.push(json!({
        "@id": activity,
        "@type": "prov:Activity",
        "prov:startedAtTime": started,
        "prov:endedAtTime": ended,
        "prov:used": used.into_iter().map(id).collect::<Vec<_>>(),
        "prov:wasAssociatedWith": [id(session.clone()), id(daemon.clone())],
        "mcli:concept": concepts,
    }));
    graph.push(json!({
        "@id": format!("urn:mcli:decision:{event_id}"),
        "@type": "prov:Entity",
        "prov:wasGeneratedBy": id(activity),
    }));
    graph.push(json!({ "@id": person, "@type": "prov:Person" }));
    graph.push(json!({
        "@id": session,
        "@type": "prov:SoftwareAgent",
        "prov:actedOnBehalfOf": id(person),
    }));
    graph.push(json!({ "@id": daemon, "@type": "prov:SoftwareAgent" }));
    let base = base_iri(&NoEnv).expect("the configured base IRI is usable");
    let context = BTreeMap::from([
        ("prov".into(), "http://www.w3.org/ns/prov#".into()),
        ("mcli".into(), format!("{base}ns#")),
    ]);

    let hook = matches!(
        event_type,
        EventType::HookEvaluated | EventType::HookBypassed
    );
    let metrics = hook.then(|| Metrics {
        latency_ms,
        // A response never says `off`.
        mode: match mode {
            Mode::Off => Mode::Enforce,
            mode => mode,
        },
        decision,
        rule_id: rule_ids.first().cloned(),
        pattern_id: pattern_id.filter(|p| is_rule_id(p)),
    });

    TelemetryEnvelope {
        api_version: "v1".into(),
        event_id,
        time: ended,
        trace_id: if is_hex(&trace_id, 32) {
            trace_id
        } else {
            random_hex(16)
        },
        span_id: random_hex(8),
        event_type,
        actor: TelemetryActor {
            developer_id,
            surface,
            agent_version: version.into(),
        },
        workspace: TelemetryWorkspace {
            repo_id: keys.hash("repo", workspace_root.as_bytes()),
            domain_tags: domain_tags
                .into_iter()
                .filter(|t| is_name(t))
                .take(MAX_LIST)
                .collect(),
            lock_digest: lock_digest
                .filter(|d| is_digest(d))
                .unwrap_or_else(|| NO_LOCK.into()),
        },
        metrics,
        provenance: Provenance { context, graph },
        concepts,
        ontology_revision,
    }
}
