//! Rust mirrors of the schemas.

use std::collections::BTreeMap;

use mcli_core::{Decision, Mode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::wire::{codec, decision, mode};

/// Declares an enum, its wire spelling and, optionally, the value an unknown
/// spelling decodes to.
macro_rules! wire_enum {
    ($(#[$doc:meta])* $name:ident as $module:ident { $($variant:ident = $text:literal,)* }
     $(unknown = $safe:ident)?) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant,)* }

        codec!($module, $name, { $($name::$variant = $text,)* } $(, unknown = $name::$safe)?);

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $module::serialize(self, s)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $module::deserialize(d)
            }
        }
    };
}

wire_enum!(Severity as severity {
    Low = "low", Medium = "medium", High = "high", Critical = "critical",
} unknown = Critical);

wire_enum!(Trigger as trigger {
    PreToolUse = "PreToolUse", PostToolUse = "PostToolUse",
    PreCommit = "git:pre-commit", PrePush = "git:pre-push",
});

wire_enum!(FileStatus as file_status {
    Added = "A", Modified = "M", Deleted = "D", Renamed = "R",
});

wire_enum!(Engine as engine { Treesitter = "treesitter", Wasm = "wasm", });

wire_enum!(PackClass as pack_class {
    Security = "security", Platform = "platform", Domain = "domain", Org = "org",
});

wire_enum!(
    /// Whether the daemon has a usable organisation document (ADR 0008). Servers
    /// are approved in `ok` only.
    OrgState as org_state {
        None = "none", Ok = "ok", Strict = "strict",
    } unknown = Strict
);

wire_enum!(
    /// A rule's configured mode; unlike a response, it can be `off`.
    RuleMode as rule_mode {
        Off = "off", Shadow = "shadow", Warn = "warn", Enforce = "enforce",
    } unknown = Enforce
);

wire_enum!(OnUnavailable as on_unavailable {
    Skip = "skip", Warn = "warn", UseCached = "use_cached", FailClosed = "fail_closed",
} unknown = FailClosed);

wire_enum!(OnRejected as on_rejected {
    UnmountSilent = "unmount_silent", WarnWithAlternative = "warn_with_alternative",
    Block = "block",
} unknown = Block);

wire_enum!(Pin as pin { Exact = "exact", Floating = "floating", });

wire_enum!(EventType as event_type {
    HookEvaluated = "hook.evaluated", HookBypassed = "hook.bypassed",
    PatternInjected = "pattern.injected", EscalationTriggered = "escalation.triggered",
    SyncCompleted = "sync.completed", ConfigApplied = "config.applied",
    ConfigRejected = "config.rejected", CapabilityChanged = "capability.changed",
    McpToolInvoked = "mcp.tool_invoked",
        McpToolWithheld = "mcp.tool_withheld",
    VerbRan = "verb.ran", AgentAction = "agent.action",
    PackBuilt = "pack.built", OntologyBuilt = "ontology.built",
});

wire_enum!(CapabilityKind as capability_kind {
    PatternPack = "pattern_pack", SecurityControl = "security_control",
    McpServer = "mcp_server", IngestorDiffer = "ingestor_differ",
    EaAuthority = "ea_authority", Mediator = "mediator", Exporter = "exporter",
    Projector = "projector",
});

wire_enum!(Lifecycle as lifecycle {
    Candidate = "candidate", Shadow = "shadow", Trial = "trial", Active = "active",
    Deprecated = "deprecated", Disabled = "disabled", Rejected = "rejected",
} unknown = Rejected);

wire_enum!(RadarRing as radar_ring {
    Adopt = "adopt", Trial = "trial", Assess = "assess", Hold = "hold", Reject = "reject",
} unknown = Reject);

wire_enum!(Protocol as protocol {
    McpStdio = "mcp_stdio", McpHttp = "mcp_http", WasmSandbox = "wasm_sandbox",
    UnixSocket = "unix_socket", Grpc = "grpc",
});

wire_enum!(HealthStatus as health_status {
    Healthy = "healthy", Degraded = "degraded", ShadowOnly = "shadow_only",
    Unhealthy = "unhealthy", Disconnected = "disconnected", Unmounted = "unmounted",
    Rejected = "rejected",
} unknown = Unhealthy);

// IF-06

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookEvalRequest {
    pub api_version: String,
    pub request_id: String,
    pub trace_id: String,
    pub trigger: Trigger,
    pub workspace_root: String,
    pub actor: Actor,
    pub payload: Payload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Actor {
    pub surface: String,
    pub surface_version: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Payload {
    FileWrite {
        path: String,
        content: String,
    },
    ToolCall {
        tool_name: String,
        arguments: Map<String, Value>,
    },
    Git {
        staged: Vec<StagedFile>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagedFile {
    pub path: String,
    pub status: FileStatus,
    pub blob_sha: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookEvalResponse {
    pub api_version: String,
    pub request_id: String,
    #[serde(with = "decision")]
    pub decision: Decision,
    #[serde(with = "mode")]
    pub mode: Mode,
    pub findings: Vec<Finding>,
    pub patch: Option<Patch>,
    pub remediation_pattern: Option<String>,
    pub escalation: Option<Escalation>,
    pub degraded: Vec<String>,
    pub config_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concepts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Patch {
    pub unified_diff: String,
    pub base_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Escalation {
    pub mediation_id: String,
    pub payload_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternInjectRequest {
    pub pattern_id: String,
    pub target_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_run: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

// IF-01 and the lock

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pack {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub version: String,
    pub class: PackClass,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<Pattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targeting: Option<Targeting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_bindings: Vec<McpBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology_revision: Option<String>,
}

/// Which workspaces a pack applies to; an empty list does not restrict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Targeting {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpBinding {
    pub server_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_attach_when: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub engine: Engine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    pub severity: Severity,
    pub default_mode: RuleMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bypassable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downgradable: Option<bool>,
    pub on_unavailable: OnUnavailable,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalate: Option<bool>,
    /// Hooks that run this rule; empty means all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<Trigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_pattern: Option<String>,
    /// The section of an outside source the rule comes from: `https://…#…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concepts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub id: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<String>,
    pub files: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concepts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    pub lock_version: u32,
    pub packs: Vec<LockedPack>,
    pub injected: Vec<Injected>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology_revision: Option<String>,
}

impl Lock {
    /// Sorted keys, no whitespace, trailing newline: equal locks are equal bytes.
    pub fn canonical_json(&self) -> serde_json::Result<String> {
        // `Value` keeps object keys sorted.
        Ok(format!("{}\n", serde_json::to_value(self)?))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LockedPack {
    pub name: String,
    pub version: String,
    pub source: String,
    pub digest: String,
    pub signer: String,
    pub constraint: String,
    pub pin: Pin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Injected {
    pub pattern_id: String,
    pub version: String,
    pub files: Vec<InjectedFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InjectedFile {
    pub path: String,
    pub sha256: String,
}

// IF-05

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryEnvelope {
    pub api_version: String,
    pub event_id: String,
    pub time: String,
    pub trace_id: String,
    pub span_id: String,
    pub event_type: EventType,
    pub actor: TelemetryActor,
    pub workspace: TelemetryWorkspace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concepts: Vec<String>,
    /// The organisation bundle a `config.*` event is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<TelemetryBundle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryBundle {
    pub digest: String,
    /// Absent when the document could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    pub signer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryActor {
    pub developer_id: String,
    pub surface: String,
    pub agent_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryWorkspace {
    pub repo_id: String,
    pub domain_tags: Vec<String>,
    pub lock_digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub latency_ms: f64,
    #[serde(with = "mode")]
    pub mode: Mode,
    #[serde(with = "decision")]
    pub decision: Decision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    #[serde(rename = "@context")]
    pub context: BTreeMap<String, String>,
    #[serde(rename = "@graph")]
    pub graph: Vec<Value>,
}

// Capability manifest and IF-09

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityManifest {
    pub id: String,
    pub version: String,
    pub kind: CapabilityKind,
    pub lifecycle_status: Lifecycle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ea_alignment: Option<EaAlignment>,
    pub tier3_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tier4_schemas: Vec<String>,
    pub transport: Transport,
    pub fallback: Fallback,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Ownership>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concepts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ontology_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EaAlignment {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adr_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radar_ring: Option<RadarRing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transport {
    pub protocol: Protocol,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fallback {
    pub on_unavailable: OnUnavailable,
    pub on_rejected: OnRejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ownership {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prov_entity_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthReport {
    pub component_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_id: Option<String>,
    pub status: HealthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub since: String,
    pub counters: BTreeMap<String, u64>,
    pub detail: Map<String, Value>,
}

// ADR 0008: the organisation document, and the approvals the daemon serves

/// `timeout_ms` of a server that names none.
pub const DEFAULT_MCP_TIMEOUT_MS: u64 = 10_000;
/// `max_output_bytes` of a server that names none.
pub const DEFAULT_MCP_MAX_OUTPUT_BYTES: u64 = 1_048_576;

/// `org-config.yaml`. The shape only: an untrusted file is read by
/// `mcli_config`, with bounded visitors and never through [`crate::decode`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgConfig {
    #[serde(rename = "apiVersion")]
    pub api_version: String,
    pub kind: String,
    /// Strictly increasing, set by the publisher.
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, OrgRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub require_packs: Vec<RequiredPack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<OrgMcp>,
}

/// The fields of a local override; here they may loosen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<RuleMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_unavailable: Option<OnUnavailable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bypassable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downgradable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequiredPack {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgMcp {
    pub servers: Vec<OrgMcpServer>,
}

/// One approved upstream server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgMcpServer {
    pub id: String,
    pub transport: ServerTransport,
    /// The allow-list. A tool not named here does not exist.
    pub tools: Vec<OrgMcpTool>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: u64,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_MCP_TIMEOUT_MS
}

fn default_max_output_bytes() -> u64 {
    DEFAULT_MCP_MAX_OUTPUT_BYTES
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerTransport {
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        /// `sha256:<hex>` of the command file. There is no unpinned server.
        sha256: String,
    },
    Http {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgMcpTool {
    pub name: String,
    pub digest: String,
}

/// The answer to `GET /v1/org/mcp`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgMcpResponse {
    pub state: OrgState,
    pub servers: Vec<OrgMcpServer>,
}

impl OrgMcpResponse {
    /// The servers a reader may use: none unless the state is `ok`.
    pub fn approved(&self) -> &[OrgMcpServer] {
        match self.state {
            OrgState::Ok => &self.servers,
            OrgState::None | OrgState::Strict => &[],
        }
    }
}

wire_enum!(VerbOutcome as verb_outcome {
    Pass = "pass", Blocked = "blocked", Error = "error",
});

/// `schema` of every [`VerbResult`].
pub const VERB_SCHEMA: &str = "mcli.verb.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerbAction {
    pub action: String,
    pub detail: String,
}

/// What a lifecycle verb prints with `--json` (plan 24).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerbResult {
    pub schema: String,
    pub verb: String,
    pub outcome: VerbOutcome,
    pub dry_run: bool,
    pub findings: Vec<Finding>,
    pub actions: Vec<VerbAction>,
    pub degraded: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What `explain` found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<Explanation>,
}

/// A concept of a rule, in words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplainedConcept {
    pub id: String,
    /// The id again when the registry does not know it.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// A rule in force, and where it comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Explanation {
    pub rule_id: String,
    pub severity: Severity,
    pub mode: RuleMode,
    pub on_unavailable: OnUnavailable,
    pub bypassable: bool,
    pub downgradable: bool,
    /// Hooks that run the rule; empty means all of them.
    pub triggers: Vec<Trigger>,
    /// Which configuration layer set each value a layer set.
    pub set_by: BTreeMap<String, String>,
    /// The pack as `name@version`; `None` for a rule built into mcli.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub concepts: Vec<ExplainedConcept>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_pattern: Option<String>,
}
