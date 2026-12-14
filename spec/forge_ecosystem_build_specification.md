# Forge, MCP Forge & TIP Developer Ecosystem — Build Specification

**Version:** 1.0.0  
**Scope:** End-to-End Architecture, Interface Contracts, Semantic Governance, Dynamic Configuration, Observability, and 12-Month Multi-Team Implementation Plan  

---

## Executive Summary & Core Thesis

This specification defines a **zero-friction, centrally managed left-shift security and developer enablement platform**. Developers should not have to remember to run compliance commands, manually update local tooling, or navigate complex enterprise ontologies. 

Instead, a **thin, permanent local shim surface** is installed once on each developer's workstation and backed by a lightweight local daemon (**`forge-agent`**). Behind the scenes, **`forge-agent`** acts as a distributed edge node connected to:
* **Forge:** Multi-repo supply chain for signed design patterns, security controls, and 4-tier ontologies.
* **MCP Forge:** Vetted Model Context Protocol (MCP) tool registry and auth broker.
* **TIP:** Logically centralized AI coordination, orchestration, and semantic mediation plane.
* **Pluggable External Systems:** Such as **LeanIX** (Enterprise Architecture) and early candidate tools (e.g., **document scraping, structural differencing, and lineage tracking**), all isolated behind strict anti-corruption mediation layers so any tool can be included, swapped, or rejected at will.

---

## 1. Unified Multi-Plane System Architecture

The ecosystem is partitioned into **four logical planes** with explicit trust boundaries:

```text
+---------------------------------------------------------------------------------------------------+
|                           PLANE 1: UPSTREAM SUPPLY CHAIN & REGISTRIES                             |
|                                                                                                   |
|  +-------------------------------------------+   +---------------------------------------------+  |
|  |         FORGE (Artifact & Policy)         |   |       MCP FORGE (Tool & Capability)         |  |
|  |                                           |   |                                             |  |
|  |  * Multi-Repo Pack Aggregator & Cosign    |   |  * Vetted Internal/3P MCP Server Registry   |  |
|  |  * 4-Tier Ontology Store                  |   |  * Dynamic Tool Schemas & Auth Broker       |  |
|  |    - Tier 1: BFO (Hidden)                 |   |  * Execution Sandboxes & Rate Limiters      |  |
|  |    - Tier 2: Middle/Security (Hidden)     |   |  * Pluggable EA (LeanIX) & Scraper Tools    |  |
|  |    - Tier 3: Domain (Scoped Exposure)     |   +----------------------+----------------------+  |
|  |    - Tier 4: App Schemas/AST (Primary)    |                          |                         |
|  +---------------------+---------------------+                          |                         |
+------------------------|------------------------------------------------|-------------------------+
                         | Signed Bundles &                               | Vetted MCP Catalog &
                         | Ontology Graphs (HTTPS/OCI)                    | Auth Tokens (gRPC/HTTPS)
                         v                                                v
+---------------------------------------------------------------------------------------------------+
|                    PLANE 2: TIP (AI COORDINATION, ORCHESTRATION & MEDIATION)                      |
|                                                                                                   |
|  +-------------------------+   +-----------------------------+   +-----------------------------+  |
|  | Semantic Mediation Bus  |   | Multi-Agent Orchestrator &  |   | Global Knowledge & Lineage  |  |
|  | * Normalizes tool/hook  |   |   fDS Config Control Plane  |   | * Enterprise Service Graph  |  |
|  |   events via Ontology   |   | * Envoy-style Delta-fDS     |   | * Unified W3C PROV-O Store  |  |
|  | * EA Anti-Corruption    |   | * Consensus State (Raft)    |   | * OTel Metrics & Rule Health|  |
|  |   Layer (LeanIX / ADRs) |   | * Cloud Escalation Router   |   | * Web Console API (IF-10)   |  |
|  +------------+------------+   +--------------+--------------+   +--------------+--------------+  |
+---------------|-------------------------------|---------------------------------|-----------------+
                | Delta-fDS Config &            | Escalated Mediation             ^ Scrubbed OTel +
                | Directives (gRPC/SSE)         | & Patches (gRPC/HTTPS)          | PROV-O JSON-LD
                v                               v                                 | (Async OTLP)
+---------------------------------------------------------------------------------------------------+
|                    PLANE 3: WORKSTATION EDGE RUNTIME (`forge-agent` DAEMON)                       |
|                                                                                                   |
|  +---------------------------------------------------------------------------------------------+  |
|  | Local Control & API Surface: Unix Socket (~/.forge/run/forge.sock, 0600) & Local MCP Server |  |
|  +---------------------------------------------------------------------------------------------+  |
|  |                                                                                             |  |
|  |  +------------------------+  +--------------------------+  +-----------------------------+  |
|  |  | Composition & Pinning  |  | Semantic Compiler & Cache|  | Sandboxed Execution Engines |  |
|  |  | * Multi-repo resolver  |  | * Tier 1-3 -> Tier 4     |  | * Tree-sitter AST Mutator   |  |
|  |  | * forge.lock (pinned)  |  |   projection (SQLite/RDF)|  | * Wasm Hook Evaluator       |  |
|  |  | * Floating Sec Controls|  | * Offline Signed Cache   |  | * PII/Code Telemetry Scrubber|  |
|  |  | * Atomic RCU Hot-Reload|  | * Live Capability Graph  |  | * Local Plumbing API (IF-09)|  |
|  |  +------------------------+  +--------------------------+  +-----------------------------+  |
+---------------|-------------------------------|---------------------------------|-----------------+
                | Sub-10ms Hook                 | Local MCP Multiplexer           | Typed JSON API
                | Decisions & Patches           | (stdio / Local HTTP)            | (REST / gRPC)
                v                               v                                 v
+---------------------------------------------------------------------------------------------------+
|                      PLANE 4: DEVELOPER TOOLING SURFACE (STATIC THIN SHIMS)                       |
|                                                                                                   |
|  +------------------------+  +-----------------------------+  +--------------------------------+  |
|  | Global Git Hooks       |  | AI Coding Assistants        |  | IDEs & Developer CLI           |  |
|  | * core.hooksPath       |  | * Claude Code / Cursor /    |  | * `forge` CLI & VS Code Ext    |  |
|  | * pre-commit/pre-push  |  |   Gemini CLI / Windsurf     |  | * Tier 4 Schema/Pattern UI     |  |
|  | * Zero local logic     |  | * PreToolUse / PostToolUse  |  | * `forge lineage` & `stats`    |  |
|  +------------------------+  +-----------------------------+  +--------------------------------+  |
+---------------------------------------------------------------------------------------------------+
```

### 1.1 Role Separation

| Layer | Core Responsibility | What Lives Here |
| :--- | :--- | :--- |
| **Forge** | Artifact & Policy Supply Chain | Multi-repo pattern packs, 4-tier ontologies, SAST/AST rules, signed releases, `forge.lock` specs. |
| **MCP Forge** | Tool & Capability Catalog | Vetted MCP servers, tool schemas, auth brokering, rate limits, and execution sandboxes. |
| **TIP** | Coordination, Orchestration & Mediation | Multi-agent routing, semantic mediation, EA Anti-Corruption Layer, Envoy-style `fDS` config control plane, and global W3C PROV-O / OTel aggregation. |
| **`forge-agent`** | Distributed Workstation Edge Runtime | Sub-10ms local hook evaluation, Tree-sitter/Wasm sandboxes, offline SQLite cache, local MCP multiplexer, and Unix socket API. |

### 1.2 Cross-Plane Interface & Transport Matrix

| Interface ID | Source $\rightarrow$ Target | Transport & Protocol | Authentication | Target Latency | Primary Payload & Data Contract |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **IF-01** | Upstream Repos $\rightarrow$ **Forge** | Git Webhooks + HTTPS | CI OIDC / Cosign | Async (~seconds) | Raw pattern packs, Tier 1–4 ontologies, Wasm/Tree-sitter rules; validated and signed into OCI/bundle artifacts. |
| **IF-02** | **Forge** $\rightarrow$ **TIP** & `forge-agent` | HTTPS / OCI Registry | mTLS / Developer OIDC | Background Sync | Signed `forge-sources.yaml` index, delta pattern bundles, and compiled ontological constraint tables. |
| **IF-03** | **MCP Forge** $\rightarrow$ **TIP** & `forge-agent` | Streamable HTTP / gRPC | Short-lived OIDC (OS Keychain) | Background / On-Demand | Vetted MCP server manifests, JSON schemas for approved tools, and brokered session credentials. |
| **IF-04** | **TIP** $\leftrightarrow$ `forge-agent` (Mediation & `fDS`) | Bidirectional gRPC / SSE over mTLS | Device Cert + User OIDC | ~150ms–2s (Escalated) | **Downstream:** `Delta-fDS` config streams & policy directives.<br>**Upstream:** Escalated `MediationRequest` with scrubbed Tier 3/4 context. |
| **IF-05** | `forge-agent` $\rightarrow$ **TIP** (Telemetry & Lineage) | OTLP over HTTPS (Batched WAL) | Device Cert | Async (~30–60s flush) | Scrubbed OpenTelemetry metrics/traces unified with W3C PROV-O JSON-LD provenance graphs. |
| **IF-06** | Git / AI Shims $\leftrightarrow$ `forge-agent` | Unix Domain Socket (`forge.sock`) | OS File Permissions (`0600`) | $<$ 10ms (Synchronous) | `HookEvaluationRequest` (`PreToolUse`, `PostToolUse`, `pre-commit`) $\rightarrow$ `{ decision, unified_diff, tier3_reason }`. |
| **IF-07** | AI Agents / IDEs $\leftrightarrow$ `forge-agent` | MCP (`stdio` / Local HTTP) | Ephemeral Session Token | $<$ 25ms (Local) | Unified Tier 4 schemas, deterministic pattern injection tools, capability discovery, and proxied MCP Forge tools. |
| **IF-08** | **TIP / MCP Forge** $\leftrightarrow$ **EA Providers (LeanIX)** | GraphQL / MCP / gRPC | OAuth2 / Service Token | Cached (1h TTL) | Canonical vendor-neutral EA SPI (`ResolveBoundedContext`, `EvaluateTechChoice`, `GetRequiredPatterns`, `EmitTopologyAttestation`). |
| **IF-09** | All Components (Local & Cloud) | REST / Unix Socket | Local `0600` / mTLS | $<$ 10ms | Standardized `ComponentHealthReport` (`GET /v1/system/plumbing`) for live diagnostics. |
| **IF-10** | **TIP** $\rightarrow$ **Web Console** | REST / GraphQL | Enterprise SSO / RBAC | $<$ 250ms | Fleet health, topology maps, rule health/bypass analytics, and interactive PROV-O lineage queries. |

---

## 2. Workstation Edge Runtime (`forge-agent`) & Developer Tooling Surface

### 2.1 Hexagonal Architecture: One Engine, Four Frontends
`forge-agent` is built as a single, compiled binary (recommended: **Go** or **Rust** for sub-10ms cold start and zero runtime dependencies) using a Ports & Adapters architecture:
1. **Human CLI (`forge`):** Parses flags (`--dry-run`, `--diff`), renders colorized diffs, and manages local diagnostics.
2. **Local Daemon API (`forge-agent`):** Listens on `~/.forge/run/forge.sock` (`0600` permissions, preventing localhost CSRF/DNS rebinding) for Git hooks, AI shims, and IDE extensions.
3. **Local MCP Multiplexer (`forge mcp serve`):** Exposes local pattern injection, capability discovery, and remote MCP Forge tools over a single `stdio` or local HTTP endpoint.
4. **Headless JSON Mode (`--json`):** Every CLI command supports structured `stdin`/`stdout` JSON for CI/CD pipelines.

### 2.2 "Install Once" Static Thin Shims (`forge bootstrap`)
Running `forge bootstrap` wires four permanent integration points containing **zero hardcoded business logic**:
1. **Global Git Hooks:** Sets `git config --global core.hooksPath ~/.forge/hooks` so every existing and newly cloned repo inherits `pre-commit` and `pre-push` shims.
2. **AI Agent Lifecycle Hooks:** Registers managed global hooks for Claude Code, Cursor, Gemini CLI, and Windsurf (`PreToolUse`, `PostToolUse`, `beforeMCPExecution`, `Stop`) pointing to `forge-hook-shim`.
3. **MCP Gateway Proxy:** Points local AI clients to `forge mcp serve` so new MCP Forge tools appear automatically on the next prompt.
4. **Background Policy Sync & Self-Update:** Maintains signed local caches in SQLite/BoltDB and handles signed binary updates via graceful socket handoff.

### 2.3 Three Invisible Left-Shift Intervention Modes
* **Silent Auto-Wiring (Scaffolding & MCP):** AI agents receive hardened internal SDKs and Tier 4 schemas via MCP Forge, writing compliant code on the first pass.
* **Transparent Remediation (`PostToolUse` / `pre-commit`):** Auto-fixable violations (e.g., raw SQL, unredacted PII logging) are patched in place via embedded Tree-sitter AST mutators.
* **Fail-Closed Guardrails (`PreToolUse` / `beforeMCPExecution`):** Blocks reads of `.env`/secrets or connections to unvetted external MCP servers synchronously before execution.

### 2.4 Core CLI Command Surface
* `forge bootstrap` — Installs static shims, initializes `~/.forge/bootstrap.yaml`, and starts `forge-agent`.
* `forge init --stack <type>` — Initializes a repo with baseline `forge.lock` and Tier 3/4 domain tags.
* `forge inject pattern <id> [--dry-run]` — Deterministically scaffolds or injects a secure pattern.
* `forge catalog search <query>` — Queries the federated capability registry (Forge + MCP Forge + EA).
* `forge lineage <file-or-commit>` — Inspects W3C PROV-O provenance in plain Tier 3/4 language.
* `forge stats` / `forge doctor` — Displays live plumbing health (`IF-09`) across all interfaces.
* `forge telemetry tail` — Streams scrubbed JSON telemetry leaving the machine for developer transparency.
* `forge config apply -f <file>` — Pushes declarative config mutations to TIP or applies local overlays.

---

## 3. Multi-Repo Composition, Version Pinning & Capability Discovery

### 3.1 Multi-Repo Composition Engine
Multiple independent upstream repositories (Security, Platform, AppSec, Domain teams) publish declarative `forge-pack.yaml` manifests. `forge-agent` fingerprints the active workspace (`go.mod`, `package.json`, `.forge.yaml`, git tags) and compiles an **Effective Policy & Pattern Graph**:
* **Priority Tiers:** `100: Org Security` $>$ `200: Platform Baseline` $>$ `300: Domain/Team`.
* **Conflict Resolution:** Hooks are additive with strict operator precedence (`deny` $>$ `patch` $>$ `allow`).
* **Portable Sandboxed Runtimes:** Upstream repos ship **Wasm modules**, **Tree-sitter AST transforms**, and **declarative YAML/Rego rules**—eliminating local Python/Node dependency drift.
* **Cryptographic Signing:** All upstream packs are verified via **Cosign/Sigstore** before mounting.

#### Upstream Pack Contract (`forge-pack.yaml`)
```yaml
apiVersion: forge.internal/v1
kind: PatternPack
metadata:
  name: appsec-core-controls
  version: 2.4.0
  priority: 100
  signature: cosign://forge-ci-signer
targeting:
  matchLanguages: ["typescript", "python", "go"]
  matchTags: ["*"]
exports:
  patterns:
    - id: auth/oauth2-pkce-middleware
      path: ./patterns/oauth2-pkce
      engine: tree-sitter-ast
      provides: ["auth-middleware"]
  controls:
    - id: sec/no-raw-sql
      trigger: ["PreToolUse:Write", "git:pre-commit"]
      mode: enforce # shadow | warn | enforce
      rule: ./controls/no-raw-sql.yaml
      remediationPattern: db/parameterized-query
  mcpBindings:
    - serverId: mcp-forge/threat-model-advisor
      autoAttachWhen: ["api-route-created"]
```

### 3.2 Dual-Layer Version Pinning
* **Application-Level Pinning (`forge.lock` in target repo):** Pins exact versions of **Tier 4** schemas and injected code patterns for reproducible builds across laptops and CI.
* **Workstation/Org Floating Pins (`~/.forge/forge-manifest.lock`):** Allows non-breaking **Tier 2/3** security controls and hooks to stream silently via SemVer constraints (`^2.4.0`).

### 3.3 Federated Capability Registry & Agent MCP Discovery Surface
To ensure AI agents and developers always know what tools and patterns exist—and to allow instant inclusion, exclusion, or rejection of any tool—every capability registers via `capability-manifest.json` (`lifecycle_status: candidate | shadow | trial | active | deprecated | rejected`).

`forge mcp serve` exposes a native discovery namespace to AI coding assistants:
* **Tool `forge_discover_capabilities`:** Searches Forge patterns, MCP Forge tools, and EA reference architectures by intent, language, or Tier 3 domain.
* **Tool `forge_check_ea_alignment`:** Queries the EA mediation layer (`IF-08`) to verify `Adopt` / `Trial` / `Hold` / `Reject` status and approved alternatives.
* **Tool `forge_inspect_capability`:** Returns Tier 4 schemas, dependencies, and PROV-O provenance for a capability.
* **Resource `forge://workspace/capabilities`:** Injects active `forge.lock` pins and recommended domain patterns into the AI session.
* **Resource `forge://ea/radar-constraints`:** Surfaces `Hold`/`Reject` guardrails scoped to the current workspace.

#### Capability Registration Schema (`capability-manifest.json`)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ForgeCapabilityManifest",
  "type": "object",
  "required": ["id", "version", "kind", "lifecycle_status", "transport", "tier3_domains", "fallback"],
  "properties": {
    "id": { "type": "string" },
    "version": { "type": "string" },
    "kind": { "type": "string", "enum": ["pattern_pack", "security_control", "mcp_server", "ingestor_differ", "ea_authority", "mediator"] },
    "lifecycle_status": { "type": "string", "enum": ["candidate", "shadow", "trial", "active", "deprecated", "rejected"] },
    "ea_alignment": {
      "type": "object",
      "properties": {
        "adr_refs": { "type": "array", "items": { "type": "string" } },
        "radar_ring": { "type": "string", "enum": ["adopt", "trial", "assess", "hold", "reject"] },
        "superseded_by": { "type": "string" }
      }
    },
    "tier3_domains": { "type": "array", "items": { "type": "string" } },
    "tier4_schemas": { "type": "array", "items": { "type": "string" } },
    "transport": {
      "type": "object",
      "required": ["protocol", "endpoint"],
      "properties": {
        "protocol": { "type": "string", "enum": ["mcp_stdio", "mcp_http", "wasm_sandbox", "unix_socket", "grpc"] },
        "endpoint": { "type": "string" },
        "timeout_ms": { "type": "integer", "default": 500 }
      }
    },
    "fallback": {
      "type": "object",
      "required": ["on_unavailable", "on_rejected"],
      "properties": {
        "on_unavailable": { "type": "string", "enum": ["skip", "warn", "use_cached", "fail_closed"] },
        "on_rejected": { "type": "string", "enum": ["unmount_silent", "warn_with_alternative", "block"] }
      }
    },
    "provenance": {
      "type": "object",
      "properties": {
        "owner_team": { "type": "string" },
        "source_repo": { "type": "string" },
        "prov_entity_uri": { "type": "string" }
      }
    }
  }
}
```

---

## 4. Four-Tier Ontological Abstraction & W3C PROV-O Lineage

### 4.1 Hiding Complexity Through Semantic Projection
`forge-agent` embeds a lightweight semantic compiler (SQLite / Oxigraph) that projects upper-tier ontologies down into concrete developer artifacts:

| Ontology Tier | Scope & Examples | Visibility to Developer | Role in `forge-agent` |
| :--- | :--- | :--- | :--- |
| **Tier 1: Top-Level (BFO)** | Basic Formal Ontology (`Continuant`, `Occurrent`, `InformationContentEntity`). | **100% Hidden.** | Ensures logical consistency across disparate enterprise teams and provenance graphs. |
| **Tier 2: Middle-Tier** | Enterprise & Security Core (`SensitiveDataArtifact`, `ComplianceControl`, `RedactionProcess`). | **Hidden.** | Translates formal security axioms into executable AST/Wasm controls. |
| **Tier 3: Domain Tier** | Line-of-Business Domains (`PaymentTransaction`, `FHIRPatientRecord`, `OAuth2Token`). | **Exposed by Necessity.** | Scopes active packs and surfaces plain-language context in hook messages. |
| **Tier 4: Application / Schema** | OpenAPI specs, Protobuf, SQL migrations, TypeScript/Go interfaces, AST patterns. | **Primary Surface.** | Direct developer/AI interaction surface via CLI, IDE, and MCP. |

### 4.2 Behind-the-Scenes W3C PROV-O Provenance
Every daemon operation emits a verifiable **W3C PROV-O** JSON-LD trace linking:
* **`prov:Entity`:** Input/output file SHA-256 hashes, pinned `forge-pack@version`, ontology tier URIs, Cosign digests, and upstream scraped source documents.
* **`prov:Activity`:** `PatternInjection`, `HookEvaluation`, `ASTAutoRemediation`, `MCPToolInvocation`, `PackSync`.
* **`prov:Agent`:** Human developer (OIDC hash), AI coding assistant (`prov:actedOnBehalfOf` the developer), and `forge-agent` daemon version.

---

## 5. Pluggable Mediation Layer: Enterprise Architecture (LeanIX) & Early Candidate Tooling

### 5.1 Anti-Corruption Layer for LeanIX & Future EA Systems (`IF-08`)
Developer tools and AI agents never speak "LeanIX" directly. **TIP / MCP Forge** exposes a canonical, vendor-neutral `EnterpriseArchitectureProvider` SPI backed by declarative routing (`mediation-routing.yaml`):
* **`ResolveBoundedContext`** $\rightarrow$ Maps LeanIX `Application` & `BusinessCapability` Fact Sheets to canonical Tier 3 domains.
* **`EvaluateTechChoice`** $\rightarrow$ Maps LeanIX `ITComponent` lifecycle (`Active`, `Phase Out`, `End of Life`) and `TechnicalFit` into canonical radar rings (`adopt`, `trial`, `hold`, `reject`).
* **`GetRequiredPatterns`** $\rightarrow$ Maps LeanIX `Interface` / `DataObject` relations to required Tier 4 Forge pattern IDs.
* **`EmitTopologyAttestation`** $\rightarrow$ Pushes verified `forge.lock` dependencies and PROV-O provenance back into LeanIX.

Using `mediation-routing.yaml`, LeanIX can co-exist with Git-based ADR repos, run alongside a replacement EA system in `shadow` mode during migration, or be unplugged cleanly with zero workstation changes.

### 5.2 Integrating the Early Candidate Tool (Document Scraping, Differencing & Lineage)
The existing document scraping, structural differencing, and lineage tracking candidate tool plugs in via three adapters:
1. **Upstream Spec-to-Pattern Ingestion (`IF-01`):** Scrapes external specs (NIST/PCI, internal RFCs, vendor APIs), diffs semantic deltas against cached baselines, and stages Tier 3/4 pattern pack updates.
2. **MCP Tool & Edge Drift Detector (`IF-07` / `IF-06`):** Exposed via `forge mcp serve` for live spec lookup and run locally on `PostToolUse`/`pre-commit` to detect schema drift against `forge.lock`.
3. **PROV-O Lineage Origin (`IF-05`):** Emits `prov:wasDerivedFrom` edges linking generated code patterns all the way back to the exact scraped document URL and section hash.

---

## 6. API-First Dynamic Configuration (`fDS`) & Multi-Node Coherency

Modeled after **Envoy Proxy's xDS architecture**, `forge-agent` requires only a static bootstrap file (`~/.forge/bootstrap.yaml`). All operational configuration streams dynamically over a single multiplexed **Forge Discovery Service (`Delta-fDS`)** gRPC stream:
* **`HDS` (Hook Discovery):** Dynamically mounts/unmounts hooks and flips enforcement modes (`shadow` $\leftrightarrow$ `enforce`).
* **`PDS` (Pattern & Policy Discovery):** Hot-swaps compiled Tier 3/4 rules, Wasm/Tree-sitter evaluators, and EA mediation routing.
* **`MDS` (MCP & Capability Discovery):** Dynamically registers or unmounts MCP Forge servers and candidate plugins.
* **`SDS` (Secret Discovery):** Rotates short-lived OIDC tokens and mTLS certificates into OS keychain/memory.

### 6.1 Multi-Node Management Synchronization
* **Consensus-Backed State Store (Raft / `etcd`):** All mutations from API, CLI (`forge config`), MCP admin tools, or GitOps webhooks commit through a single consensus log assigning a monotonic `system_version_info` revision.
* **Deterministic `SnapshotCache`:** Active-active TIP management nodes watch the consensus log and compile byte-identical, Cosign-signed node snapshots.
* **Envoy-Style `ACK / NACK` Handshake:** `forge-agent` validates incoming deltas, performs an atomic in-memory **RCU (Read-Copy-Update)** pointer swap (0ms downtime), and sends an `ACK`. Invalid configs trigger a `NACK` while preserving the last-known-good revision.

---

## 7. Core Interface Contracts

### 7.1 `IF-04`: TIP Mediation Channel (`proto/forge/tip/v1/mediator.proto`)
```protobuf
syntax = "proto3";
package forge.tip.v1;

service TipMediator {
  rpc Mediate (MediationRequest) returns (MediationResponse);
  rpc StreamDirectives (DirectiveRequest) returns (stream PolicyDirective);
}

message MediationRequest {
  string trace_id = 1;
  string workspace_root = 2;
  string developer_identity = 3;
  string actor_agent = 4;
  string tier3_domain = 5;
  repeated string active_patterns = 6;
  string forge_lock_digest = 7;
  ContextSummary context = 8;
  string prov_activity_id = 9;
}

message ContextSummary {
  string language = 1;
  repeated string touched_ast_nodes = 2;
  repeated string data_flows = 3;
}

message MediationResponse {
  enum Decision {
    DECISION_UNSPECIFIED = 0;
    DECISION_ALLOW = 1;
    DECISION_PATCH = 2;
    DECISION_DENY = 3;
  }
  Decision decision = 1;
  string reason = 2;
  bytes patch_payload = 3;
  string remediation_pattern_id = 4;
}

message DirectiveRequest {
  string device_id = 1;
  string daemon_version = 2;
}

message PolicyDirective {
  string directive_id = 1;
  string rule_id = 2;
  enum Mode {
    MODE_UNSPECIFIED = 0;
    MODE_SHADOW = 1;
    MODE_WARN = 2;
    MODE_ENFORCE = 3;
  }
  Mode target_mode = 3;
  bool force_reconcile = 4;
}
```

### 7.2 `IF-04b`: Dynamic Configuration Stream (`proto/forge/fds/v1/discovery.proto`)
```protobuf
syntax = "proto3";
package forge.fds.v1;

import "google/protobuf/any.proto";
import "google/rpc/status.proto";

service ForgeDiscoveryService {
  rpc StreamAggregatedResources (stream DeltaDiscoveryRequest) returns (stream DeltaDiscoveryResponse);
}

message DeltaDiscoveryRequest {
  string node_id = 1;
  string daemon_version = 2;
  map<string, string> node_metadata = 3;
  string type_url = 4;
  map<string, string> initial_resource_versions = 5;
  string response_nonce = 6;
  google.rpc.Status error_detail = 7;
}

message DeltaDiscoveryResponse {
  string system_version_info = 1;
  string type_url = 2;
  string nonce = 3;
  repeated Resource resources = 4;
  repeated string removed_resources = 5;
}

message Resource {
  string name = 1;
  string version = 2;
  google.protobuf.Any resource = 3;
  bytes cosign_signature = 4;
}
```

### 7.3 `IF-05`: Unified Telemetry & PROV-O Envelope (JSON Schema)
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ForgeTelemetryEnvelope",
  "type": "object",
  "required": ["timestamp", "trace_id", "event_type", "actor", "workstation", "provenance"],
  "properties": {
    "timestamp": { "type": "string", "format": "date-time" },
    "trace_id": { "type": "string", "format": "uuid" },
    "event_type": { "type": "string", "enum": ["hook.evaluated", "pattern.injected", "escalation.triggered"] },
    "actor": {
      "type": "object",
      "required": ["developer_hash", "client_surface", "daemon_version"],
      "properties": {
        "developer_hash": { "type": "string" },
        "client_surface": { "type": "string" },
        "daemon_version": { "type": "string" }
      }
    },
    "workstation": {
      "type": "object",
      "required": ["repo_id", "domain_tags", "lock_digest"],
      "properties": {
        "repo_id": { "type": "string" },
        "domain_tags": { "type": "array", "items": { "type": "string" } },
        "lock_digest": { "type": "string" }
      }
    },
    "provenance": {
      "type": "object",
      "required": ["@context", "@graph"],
      "properties": {
        "@context": {
          "type": "object",
          "properties": {
            "prov": { "type": "string", "const": "http://www.w3.org/ns/prov#" },
            "forge": { "type": "string", "const": "https://forge.internal/ns/ontology#" }
          }
        },
        "@graph": {
          "type": "array",
          "items": { "type": "object", "required": ["@id", "@type"] }
        }
      }
    },
    "metrics": {
      "type": "object",
      "required": ["latency_ms", "mode", "decision"],
      "properties": {
        "latency_ms": { "type": "number" },
        "mode": { "type": "string", "enum": ["shadow", "warn", "enforce"] },
        "decision": { "type": "string", "enum": ["allow", "patch", "deny", "escalate"] },
        "rule_id": { "type": "string" },
        "pattern_id": { "type": "string" }
      }
    }
  }
}
```

### 7.4 `IF-06`: Local Unix Socket Hook API (OpenAPI 3.1)
```yaml
openapi: 3.1.0
info:
  title: Forge Agent Local API
  version: 1.0.0
paths:
  /v1/hooks/evaluate:
    post:
      summary: Synchronous hook evaluation for Git and AI lifecycle hooks (<10ms).
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/HookEvalRequest'
      responses:
        '200':
          description: Evaluation complete.
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/HookEvalResponse'
  /v1/patterns/inject:
    post:
      summary: Deterministic pattern scaffolding or AST auto-remediation.
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/PatternInjectRequest'
      responses:
        '200':
          description: Pattern injected.
components:
  schemas:
    HookEvalRequest:
      type: object
      required: ["trigger_type", "workspace_root", "payload"]
      properties:
        trigger_type: { type: string, enum: ["PreToolUse", "PostToolUse", "git:pre-commit", "git:pre-push"] }
        workspace_root: { type: string }
        payload: { type: object }
    HookEvalResponse:
      type: object
      required: ["decision"]
      properties:
        decision: { type: string, enum: ["allow", "patch", "deny", "escalate"] }
        reason: { type: string }
        patch: { type: string }
        escalation_context: { type: object }
    PatternInjectRequest:
      type: object
      required: ["pattern_id", "target_dir"]
      properties:
        pattern_id: { type: string }
        target_dir: { type: string }
        dry_run: { type: boolean, default: false }
```

---

## 8. Observability, Telemetry & Web Console Plumbing (`IF-09` & `IF-10`)

Every subsystem is instrumented with a standardized **OpenTelemetry semantic convention (`forge.*`)** and a local/service health endpoint (`GET /v1/system/plumbing`) reporting canonical states: `healthy`, `degraded`, `shadow_only`, `unhealthy`, or `rejected`.

### 8.1 Mandatory Instrumentation Matrix
* **Workstation Fleet:** `forge.agent.active_heartbeats`, `forge.agent.version_distribution`, `forge.agent.offline_mode_ratio`
* **Hook Surface (`IF-06`):** `forge.hook.evaluations_total`, `forge.hook.duration_ms`, `forge.hook.decisions_total`
* **Composition & Pinning:** `forge.pack.sync_duration_ms`, `forge.pack.signature_failures_total`, `forge.lock.drift_repos_total`
* **Ontology Compiler:** `forge.ontology.compile_duration_ms`, `forge.ontology.projected_rules_count`, `forge.ontology.resolution_errors_total`
* **MCP Forge (`IF-03`/`IF-07`):** `forge.mcp.tool_calls_total`, `forge.mcp.upstream_errors_total`, `forge.mcp.unapproved_blocks_total`
* **TIP Mediation (`IF-04`):** `forge.tip.escalations_total`, `forge.tip.mediation_duration_ms`, `forge.tip.directives_pushed_total`
* **EA Mediation (`IF-08` / LeanIX):** `forge.ea.queries_total`, `forge.ea.cache_hit_ratio`, `forge.ea.radar_violations_total`
* **Scraper / Differencer:** `forge.ingest.docs_scraped_total`, `forge.ingest.semantic_diffs_detected`, `forge.ingest.prov_edges_emitted`
* **Telemetry WAL (`IF-05`):** `forge.telemetry.wal_queue_depth`, `forge.telemetry.export_failures_total`, `forge.prov.graph_ingest_lag_ms`

### 8.2 Web Console Aggregation API (`IF-10`)
* `GET /v1/console/topology` — Live directed graph of all planes, upstream repos, MCP servers, LeanIX/EA providers, and workstation clusters with live status and error rates.
* `GET /v1/console/fleet/summary` — Daemon versions, `forge.lock` compliance, and capability adoption.
* `GET /v1/console/rules/{rule_id}/health` — Trigger rate, auto-remediation acceptance, bypass rate (`FORGE_BYPASS_REASON`), p95 latency, and one-click **TIP Policy Directive** controls.
* `GET /v1/console/lineage/{entity_or_commit_sha}` — Interactive W3C PROV-O lineage graph traversal.

### 8.3 Privacy, Trust & Automated Circuit Breaker
* **Local PII & Code Scrubber:** Strips raw source code, prompts, secrets, and absolute local paths before events enter the encrypted local Write-Ahead Log (`~/.forge/telemetry/wal.db`, capped at 50MB).
* **Automatic Rule Health Circuit Breaker:** If a rule's bypass/revert rate exceeds 15% or p95 latency exceeds 50ms, TIP automatically broadcasts a `Delta-fDS` directive downgrading it to `shadow` mode.

---

## 9. Multi-Team Implementation Plan (10 Teams, 12 Months)

### 9.1 Contract-First Monorepo (`org/forge-contracts`)
All 10 teams depend **only** on `org/forge-contracts` (never directly on each other's repos), which houses:
* `proto/` & `openapi/` & `schemas/` (`IF-01` through `IF-10`, `forge-pack`, `forge.lock`, `capability-manifest`)
* `mocks/` (`mock-tip`, `mock-forge`, `mock-mcp-forge`, `mock-ea-leanix`)
* `conformance/` (`forge-conformance` CLI validating $<$ 10ms hook latency, telemetry instrumentation, Tier 3/4 tagging, and Cosign signatures)
* `golden-path/` (1 scraped spec $\rightarrow$ 1 Tier 3 rule $\rightarrow$ 1 AST auto-fix $\rightarrow$ 1 PROV-O trace)

### 9.2 10-Team Workstream Breakdown & Autonomy
1. **Core Edge Team:** `forge-agent` daemon, `forge.sock` API, `forge bootstrap` shims, RCU hot-reload (`IF-06`, `IF-07`).
2. **Supply Chain & Pinning Team:** Multi-repo composition, priority resolver, Cosign verification, `forge.lock` (`IF-01`, `IF-02`).
3. **AST & Security Controls Team:** Tree-sitter auto-remediation, Wasm sandbox, baseline security packs.
4. **MCP Forge Team:** MCP gateway, vetted tool catalog, auth brokering, local MCP multiplexer (`IF-03`, `IF-07`).
5. **Semantic & Ontology Team:** 4-tier ontology store and BFO $\rightarrow$ Tier 4 projection compiler *(optional/additive)*.
6. **Scraper & Drift Team:** Adapter wrapping the early document scraping, differencing, and lineage tool (`IF-01`, `IF-05`, `IF-07`).
7. **TIP Mediation & `fDS` Team:** Multi-node consensus config plane, `Delta-fDS`, EA Anti-Corruption Layer (LeanIX), cloud escalation (`IF-04`, `IF-08`).
8. **Provenance & Telemetry Team:** Local scrubber, WAL, OTLP collector, W3C PROV-O graph store (`IF-05`).
9. **Domain Pattern Teams (1–2 Teams):** Declarative Tier 3/4 domain packs (`team/payments-pack`, `team/infra-pack`).
10. **DevEx, CLI & Web Console Team:** `forge` CLI UX, IDE extensions, Web Console UI (`IF-09`, `IF-10`).

### 9.3 12-Month Phased Roadmap
* **Phase 1 (Months 1–3) — Foundation, Contracts & Thin-Shim MVP:** Freeze `forge-contracts` and `mocks/`; ship `forge-agent` v0.1 + `forge bootstrap` in `shadow` mode; wrap the early scraper/differencer tool as an MCP tool and upstream spec-differ; ship baseline OTLP telemetry (`IF-05`) and `forge stats` (`IF-09`).
* **Phase 2 (Months 4–6) — Multi-Repo Composition, Pinning & MCP Forge:** Enable multi-repo packs with Cosign verification and `forge.lock`; activate Tree-sitter AST auto-remediation; connect MCP Forge (`IF-03`) and the LeanIX EA adapter (`IF-08`) behind the mediation layer.
* **Phase 3 (Months 7–9) — Semantic Projection & Full PROV-O Lineage:** Deploy the BFO $\rightarrow$ Tier 4 semantic compiler; upgrade telemetry to full W3C PROV-O JSON-LD graphs; launch `forge lineage`, Web Console (`IF-10`), and the automated Rule Health Circuit Breaker.
* **Phase 4 (Months 10–12) — TIP Mediation, `Delta-fDS` & Enterprise Scale:** Activate multi-node `Delta-fDS` hot-reloading and TIP cloud escalation (`IF-04`); complete enterprise-wide rollout and self-service onboarding for new pattern teams.

### 9.4 Failure Modes & Resilience Guarantees
* **Cloud Offline (TIP/Forge/LeanIX Unreachable):** `forge-agent` runs seamlessly from its Cosign-verified local SQLite cache and `forge.lock`; telemetry buffers in the encrypted WAL.
* **TIP Escalation Timeout:** Bounded wait (max ~2s) falling back to `warn_and_log` (standard repos) or `fail_closed` (`tier:critical` repos).
* **Daemon Crashed / Stopped:** Thin hook shims auto-start `forge-agent` in $<$ 200ms and retry `forge.sock`.
* **Bad Config Rollout:** `Delta-fDS` `NACK` rejects invalid payloads atomically while continuing to serve the last-known-good revision.