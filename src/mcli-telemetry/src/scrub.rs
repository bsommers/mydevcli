//! The only way from what happened to what is stored or sent. An allow-list:
//! the envelope is built field by field, and each value is a keyed hash, a
//! member of a known set or a string of a checked shape.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::{
    base_iri, EventType, Metrics, Provenance, Registry, TelemetryActor, TelemetryBundle,
    TelemetryEnvelope, TelemetryWorkspace,
};
use mcli_core::{Decision, Env, Mode};
use serde_json::{json, Value};

use crate::keys::{random_hex, Keys};
use crate::LocalFacts;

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
    /// The file versions the action touched.
    pub files: Vec<FileRef>,
    /// The commit that holds `files`. Local only.
    pub commit: Option<String>,
    pub config_revision: String,
    pub ontology_revision: String,
    pub latency: Duration,
    pub mode: Mode,
    pub decision: Decision,
    /// Rules of the loaded policy only.
    pub rule_ids: Vec<String>,
    pub pattern_id: Option<String>,
    /// The approved MCP server and tool of a proxied call. Never its arguments.
    pub tool: Option<(String, String)>,
    pub concepts: Vec<String>,
    pub domain_tags: Vec<String>,
    pub lock_digest: Option<String>,
    /// The organisation bundle of a `config.*` event.
    pub bundle: Option<TelemetryBundle>,
}

/// One version of a file, as the agent saw it.
#[derive(Debug, Clone, Default)]
pub struct FileRef {
    /// Git blob id.
    pub blob: String,
    /// Relative to the workspace. Local only.
    pub path: Option<String>,
    /// The blob it replaced, when git says so.
    pub from: Option<String>,
    /// The action wrote it, rather than only reading it.
    pub written: bool,
}

/// Blob ids of the empty file, in either object format: every empty file is
/// this one, so it identifies nothing.
const EMPTY_BLOBS: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

fn is_blob(s: &str) -> bool {
    (is_hex(s, 40) || is_hex(s, 64)) && !EMPTY_BLOBS.contains(&s) && s.bytes().any(|b| b != b'0')
}

/// What the lineage store keeps beside the envelope. None of it is sent.
pub(crate) fn local_facts(raw: &RawEvent, keys: &Keys) -> LocalFacts {
    let mut local = LocalFacts::default();
    for file in raw.files.iter().filter(|f| is_blob(&f.blob)) {
        let entity = keys.file_iri(&file.blob);
        if let Some(path) = &file.path {
            let path = Path::new(&raw.workspace_root).join(path);
            local
                .paths
                .push((entity.clone(), path.to_string_lossy().into_owned()));
        }
        if let Some(commit) = &raw.commit {
            local.commits.push((entity, commit.clone()));
        }
    }
    local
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

/// A publisher's identity with anything unusual percent-encoded.
fn identity(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"@_.+:/-".contains(&b);
    text.bytes()
        .take(200)
        .map(|b| match plain(b) {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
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
        files,
        commit: _,
        config_revision,
        ontology_revision,
        latency,
        mode,
        decision,
        rule_ids,
        pattern_id,
        tool,
        concepts,
        domain_tags,
        lock_digest,
        bundle,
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
    if is_name(&config_revision.to_ascii_lowercase()) || is_digest(&config_revision) {
        used.push(format!("urn:mcli:config:{config_revision}"));
    }
    if let Some(revision) = &ontology_revision {
        used.push(format!("urn:mcli:ontology:{revision}"));
    }
    used.extend(rule_ids.iter().map(|r| format!("urn:mcli:rule:{r}")));
    let injected = pattern_id
        .as_deref()
        .filter(|p| event_type == EventType::PatternInjected && is_rule_id(p));
    used.extend(injected.map(|p| format!("urn:mcli:pattern:{p}")));
    let proxied = tool.filter(|(server, tool)| {
        let name = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        matches!(
            event_type,
            EventType::McpToolInvoked | EventType::McpToolWithheld
        ) && is_rule_id(server)
            && (1..=64).contains(&tool.len())
            && tool.bytes().all(name)
    });
    if let Some((server, tool)) = proxied {
        used.push(format!("urn:mcli:mcp-server:{server}"));
        used.push(format!("urn:mcli:mcp-tool:{server}/{tool}"));
    }
    let activity = format!("urn:mcli:activity:{event_id}");
    let mut versions = Vec::new();
    for file in files.iter().filter(|f| is_blob(&f.blob)).take(MAX_LIST) {
        let mut node = entity(&keys.file_iri(&file.blob));
        let from = file.from.as_ref();
        if let Some(from) = from.filter(|from| is_blob(from) && **from != file.blob) {
            let from = keys.file_iri(from);
            node["prov:wasDerivedFrom"] = id(from.clone());
            versions.push(entity(&from));
            used.push(from);
        }
        if file.written {
            node["prov:wasGeneratedBy"] = id(activity.clone());
        } else {
            used.push(keys.file_iri(&file.blob));
        }
        versions.push(node);
    }
    let ended = rfc3339(time);
    let started = rfc3339(time.checked_sub(latency).unwrap_or(time));
    // A version that was only used is declared by its own node.
    let mut graph: Vec<Value> = used
        .iter()
        .filter(|iri| !iri.starts_with("urn:mcli:file:"))
        .map(|iri| entity(iri))
        .collect();
    graph.append(&mut versions);
    let mut run = json!({
        "@id": activity,
        "@type": "prov:Activity",
        "prov:startedAtTime": started,
        "prov:endedAtTime": ended,
        "prov:used": used.into_iter().map(id).collect::<Vec<_>>(),
        "prov:wasAssociatedWith": [id(session.clone()), id(daemon.clone())],
        "mcli:concept": concepts,
    });
    let hook = matches!(
        event_type,
        EventType::HookEvaluated | EventType::HookBypassed
    );
    if hook {
        // A denied action is recorded with its outcome.
        run["mcli:outcome"] = json!(match decision {
            Decision::Allow => "allow",
            Decision::Patch => "patch",
            Decision::Escalate => "escalate",
            Decision::Deny => "deny",
        });
    }
    graph.push(run);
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

    let config = matches!(
        event_type,
        EventType::ConfigApplied | EventType::ConfigRejected
    );
    let bundle = bundle
        .filter(|b| config && is_digest(&b.digest) && !b.signer.is_empty())
        .map(|b| TelemetryBundle {
            signer: identity(&b.signer),
            ..b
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
        bundle,
    }
}
