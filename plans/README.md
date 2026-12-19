# Build plan: mcli / mcli-agent

Refined from `spec/forge_ecosystem_build_specification.md` (version 1.0.0), which consolidates the
earlier export `spec/mcli.md`; the build specification wins between the two. Where a plan and a
spec disagree, the plan wins; the differences are listed under **Spec corrections**. The
specification's "TIP" is what the plans call AICL.

## Founding principles

Set by the product owner, 2026-12-13. A plan that conflicts with one of these is wrong.

1. `mcli` is installed on developers' and engineers' workstations.
2. It works with AI coding agents and harnesses (Cursor, Claude Code, agy, pi, opencode and
   others) and with IDEs (VS Code; JetBrains: IntelliJ, PyCharm and others).
3. Its verbs follow the lifecycles of developers, engineers, architects, enterprise architects
   and security engineers: `bootstrap`, `check`, `scan`, `remediate`, `test`, `commit`, `push`,
   `report` and more (plan 24).
4. All functionality is aligned with domain ontologies in a four-tier, BFO-informed
   architecture (`docs/adr/0007-ontology-grounding.md`).
5. PROV-O is the provenance model for all of it.
6. `mcli` is the front door, the primary user interface, to software factories (dim, dark or
   other) at any autonomy level from 1 to 5.

## Goal

Ship a local-first workstation tool (`mcli` CLI and `mcli-agent` daemon) that checks and
remediates git and AI-assistant actions against signed packs, works offline, and accepts
optional upstream services (registries, EA, mediation, fleet console) without being rebuilt.

**Motivation (measured):** none yet. The spec gives targets, not observations. Plan 05
produces the first baseline; until then every latency figure here is a target.

## Phases

| Plan | Delivers | Depends on | Class | Spec quarter | Status |
|---|---|---|---|---|---|
| [01-base](01-base.md) | workspace, errors, paths, CLI frame, gate | - | core | Q1 | built |
| [02-contracts](02-contracts.md) | schemas, protos, mocks, conformance | 01 | core | Q1 | built |
| [03-agent-hook-api](03-agent-hook-api.md) | daemon, socket, IF-06, health | 02 | core | Q1 | built |
| [04-shims-bootstrap](04-shims-bootstrap.md) | git and AI shims, `bootstrap`, `doctor` | 03 | core | Q1 | built: git, Claude Code; other adapters not |
| [05-observability](05-observability.md) | events, scrubber, WAL, OTLP, stats | 03 | core | Q1 | built, gaps in plan |
| [06-rule-engine](06-rule-engine.md) | Tree-sitter and Wasm rules, patches, modes | 03, 05 | core | Q1-Q2 | built, gaps in plan |
| [07-packs-and-lock](07-packs-and-lock.md) | signed packs, composition, `mcli.lock` | 06 | core | Q2 | built, gaps in plan |
| [08-config-hot-reload](08-config-hot-reload.md) | layered config, live reload, `mcli config` | 04, 07 | core | Q2 | built, gaps in plan |
| [09-mcp](09-mcp.md) | `mcli mcp serve`, injection, MCP proxy | 07, 08 | core | Q2 | built, gaps in plan |
| [10-capability-registry](10-capability-registry.md) | manifests, lifecycle, discovery | 09 | core | Q2 | planned |
| [11-ea-mediation](11-ea-mediation.md) | EA provider interface, Git ADR, LeanIX | 10 | optional | Q2-Q3 | planned |
| [12-ingest-drift](12-ingest-drift.md) | scraper/differ adapter, drift hook | 10 | optional | Q1-Q3 | planned |
| [13-lineage](13-lineage.md) | PROV-O graph, `mcli lineage`; records from the first event | 05, 07, 09, 14A | core | Q1-Q3 | built, gaps in plan |
| [14-ontology-projection](14-ontology-projection.md) | concept registry, then compiled tiers | A: 02; B: 07 | core | A: Q1; B: Q3 | part A built, gaps in plan |
| [15-aicl-mediation](15-aicl-mediation.md) | escalation over IF-04 | 05, 06 | optional | Q4 | planned |
| [16-control-plane](16-control-plane.md) | discovery stream, multi-node coherency | 08 | optional | Q4 | planned |
| [17-console-rollout](17-console-rollout.md) | console API, rule health, release | 05, 16 | optional | Q4 | planned |
| [18-registry-service](18-registry-service.md) | Forge pack registry (Go) | 02, 07 | server | Q2 | planned |
| [19-mcp-forge-gateway](19-mcp-forge-gateway.md) | MCP Forge catalog and token broker (Go) | 02, 09 | server | Q2 | planned |
| [20-mediator-service](20-mediator-service.md) | AICL mediator (Go) | 02, 15 | server | Q4 | planned |
| [21-telemetry-collector](21-telemetry-collector.md) | OTel collector, event and lineage store (Go) | 02, 05, 13 | server | Q1-Q3 | planned |
| [22-console-web-ui](22-console-web-ui.md) | web console UI (React) | 17 or its mock | optional | Q3-Q4 | planned |
| [23-ide-extensions](23-ide-extensions.md) | VS Code and JetBrains extensions | 06, 09 | optional | Q3-Q4 | planned |
| [24-lifecycle-verbs](24-lifecycle-verbs.md) | role verbs: `check`, `scan`, `commit`, `report` and more | 04, 05, 06, 07 | core | Q2 | part built: `check`, `explain`, `remediate`, `commit`, `push`, `scan`, `test`, `report` |
| [25-policy-as-code](25-policy-as-code.md) | dependency and vulnerability scanning, waivers | 06, 07, 14A, 24 | core | - | planned |
| [26-ontology-sources-viewers](26-ontology-sources-viewers.md) | pluggable ontology sources and viewers | 14A | core | - | built, gaps in plan |

**Critical path:** 01 → 02 → 03 → (04 and 05 in parallel) → 06 → 07 → 08 → 09. After 02, the
server side of 11, 12, 15 and 16 can be built in parallel against the mocks.

**Core** plans make a usable product with no network service. An **optional** plan can be
dropped without editing any core plan. **Server** plans are the upstream services; the
workstation runs without them. Numbers are identifiers in dependency order, not a calendar:
18 and 19 can run as soon as their dependencies are done.

## Languages

Rust for everything on the workstation (CLI, daemon, hook path, engine, local socket API,
conformance). Go for server APIs (18, 19, 20, 21, the server parts of 11, 16 and 17).
TypeScript for the web console, the VS Code extension and the thin opencode and pi plugins,
Kotlin for the JetBrains plugin. Protos and JSON
schemas in `contracts/` are the only shared source. See `docs/adr/0001-languages.md`.

## Interfaces

| ID | Between | Form | Defined in | Built in |
|---|---|---|---|---|---|
| IF-01 | pattern repos → registry | `mcli-pack.yaml`, signed bundle | 02 | 07, 12 |
| IF-02 | registry → agent | OCI or HTTPS bundle fetch | 02 | 07 |
| IF-03 | MCP Forge → agent | MCP over streamable HTTP | 02 | 09 |
| IF-04 | agent ↔ mediator | gRPC `mcli.mediation.v1` | 02 | 15 |
| IF-05 | agent → collector | OTLP and PROV-O JSON-LD | 02 | 05, 13, 21 |
| IF-06 | shims ↔ agent | HTTP/1.1 and JSON on a Unix socket | 02 | 03 |
| IF-07 | assistants/IDEs ↔ agent | MCP, stdio or loopback HTTP | 02 | 09 |
| IF-08 | agent/mediator ↔ EA system | `mcli.ea.v1` provider | 11 | 11 |
| IF-09 | anyone → component health | `ComponentHealthReport` | 02 | 03, 05 |
| IF-10 | console → fleet backend | REST | 22 | 17, 21, 22 |
| IF-11 | management node → agent | gRPC delta discovery `mcli.fds.v1` | 02 | 16 |

## Global constraints

Every task in every plan must keep these.

- **G1 Offline first.** No hook decision waits on the network, except an explicit escalation
  (plan 15), which has a deadline and a configured fallback.
- **G2 Latency.** Warm `allow` from shim start to exit: p95 under 10 ms for a file up to
  200 KiB. Hard deadline 50 ms per local evaluation, then the fail policy applies.
- **G3 Tighten only.** A repo file, local override, environment variable or agent-reachable
  API can never loosen a signed org rule. A manual override that the signed policy itself
  allows (plan 25) is part of the rule, not a loosening of it.
- **G4 Verify before load.** Unsigned or badly signed packs and config are never applied;
  the last known good revision stays active.
- **G5 No source leaves the machine** in telemetry, lineage or escalation: no code, prompts,
  diffs, absolute paths or raw identities.
- **G6 Never silent.** A skipped check, fallback or dropped event is visible in the response
  `degraded` list and in a counter.
- **G7 Deterministic.** The same inputs, packs and config revision give byte-identical
  decisions and patches.
- **G8 Git safety.** Shims and hooks never modify the index or commit on their own. A person
  or an AI assistant may run any verb, including `mcli commit` and `mcli push` (plan 24); those
  run the repo's hooks and never use `--no-verify` or force. Keep hooks the repo already had.
- **G9 Optional stays optional.** Core crates do not depend on an optional plan's crate.
- **G10 Versioned contracts.** Additive change within `v1`; anything else is a new version.
- **G11 Instrumented.** Each component ships its health report and `mcli.*` metrics in the
  same task that adds it. Health from plan 03 on; metrics from plan 05 on.

- **G12 Scriptable.** Every `mcli` command that prints results accepts `--json`.
- **G13 Ports and adapters.** Decision logic lives in `mcli-domain` and depends on no
  transport, runtime or store; frontends and providers are adapters around it
  (`docs/adr/0005-hexagonal-architecture.md`).

- **G14 Grounded.** Every verb, rule, pattern, finding and capability names the ontology
  concepts it serves. Developers see plain domain words; upper-tier terms stay internal.
- **G15 Provenance.** Every action that reads policy, decides or changes something records
  PROV-O: what was used, what was produced, and which agent acted, on whose behalf.

## Shared definitions

- **Decision severity:** `deny` > `escalate` > `patch` > `allow`. The most severe wins.
- **Mode:** `off` < `shadow` < `warn` < `enforce`. `shadow` records and returns `allow`;
  `warn` returns `allow` with findings; `enforce` returns the computed decision. `warn` is a
  mode, never a decision.
- **Priority:** lower number wins. Security 100, platform 200, domain 300.
- **Lifecycle:** `candidate`, `shadow`, `trial`, `active`, `deprecated`, `disabled`, `rejected`.
- **Health:** `healthy`, `degraded`, `shadow_only`, `unhealthy`, `disconnected`, `unmounted`,
  `rejected`.

## Spec corrections

| # | Spec problem | Plan resolution |
|---|---|---|
| D1 | Architecture response appears twice, with different certainty | Use the second, hedged version |
| D2 | `forge.tip`, `TipMediator`, `escalate_to_tip`, `meditation_endpoint` | `mcli.mediation.v1.Mediator`, `escalate`, `mediation_endpoint`; "AICL" is the service name |
| D3 | IF-04 names both mediation and the discovery stream | Discovery stream is IF-11 |
| D4 | `StreamDirectives` and discovery both push rule modes | One path: IF-11 |
| D5 | Lifecycle and capability-kind enums differ between sections | Union, defined above and in 02 |
| D6 | Priority numbers read both ways | Lower wins everywhere |
| D7 | "Zero data loss" from a bounded ring buffer | Bounded, drop-oldest, drops counted |
| D8 | Telemetry claims no paths, but `MediationRequest` sends workspace path and identity | `repo_id` and keyed hash only (G5) |
| D9 | Three telemetry event types, while the flows describe more; hook-only metrics required on all | Full event list; `metrics` required only for hook events |
| D10 | `trace_id` typed as UUID | W3C trace context, 32 hex characters |
| D11 | Local override could set `hook.mode=shadow`; bypass variable unrestricted | G3; rules carry `bypassable` |
| D12 | Noisy rules auto-downgrade, so bypass spam could disable security rules | Rules carry `downgradable`; security class defaults to false |
| D13 | Global `core.hooksPath` silently disables repo hooks | Shim chains to them (G8) |
| D14 | Daemon-down behavior only says "auto-start" | Per-rule-class fail policy, readable without the daemon |
| D15 | Floating control updates versus a pinned lock | Lock records every resolved digest; no silent downgrade |
| D16 | "Byte-identical" signed snapshots across nodes | Compare content digests; signatures may differ |
| D17 | Names `forge`, `forge-agent`, `forge.lock`, `forge.*` | `mcli`, `mcli-agent`, `mcli.lock`, `mcli.*`; "Forge" and "MCP Forge" name the registry services |
| D18 | Violations patched in place at `pre-commit` | Block and print the diff (G8) |
| D19 | EA translation layer is server side, but plans had the LeanIX adapter in the agent | Follow the spec: adapter and routing in a Go service (plan 11) |
| D20 | No component collects telemetry or stores lineage | Plan 21, OpenTelemetry by default |
| D21 | Web console and IDE extensions named, not specified | Plans 22 and 23 |
| D22 | "Multi-agent orchestrator" and "enterprise service graph" undefined | One pluggable reviewer (plan 20) until an owner defines more |
| D23 | Consensus store given as Raft or etcd | PostgreSQL behind `StateStore` (plan 16) |
| D24 | An ontology compiler and store embedded in the agent | Signed lookup tables only; no reasoner in the agent or hooks (ADR 0007) |

## Team workstreams

The spec's ten teams, mapped to plans.

| Team | Plans |
|---|---|
| 1 Core edge | 01, 03, 04, 08 |
| 2 Supply chain and pinning | 07, 18 |
| 3 AST and security controls | 06 |
| 4 MCP Forge | 09, 19 |
| 5 Semantic and ontology | 14 |
| 6 Scraper and drift | 12 |
| 7 Mediation and configuration | 11, 15, 16, 20 |
| 8 Provenance and telemetry | 05, 13, 21 |
| 9 Domain patterns | packs for 07 (no core plan) |
| 10 DevEx, CLI and console | 10, 17, 22, 23 |

## Decisions

Confirmed 2026-12-13: the product is `mcli` ("Forge" and "MCP Forge" remain the names of the
two registry services); this repo builds both workstation and server sides; the existing
scraper is Go and Python. Approved 2026-12-13: the reconciliation with the build specification
(D17-D23); plan the console UI and IDE extensions; keep PostgreSQL; no team has built against
the spec's `forge.tip.v1` messages.

| # | Open question | Assumed | Needed by |
|---|---|---|---|
| O2 | Go for server APIs (recommended, not yet confirmed) | yes | 16 |
| O3 | Windows support in the first release? | Linux and macOS only | 03 |
| O4 | Where is the scraper, and what lineage format does it emit? | unknown | 12 |

## Working a phase

1. Read this file and the phase file; nothing else should be needed.
2. Per task: write the listed tests, watch them fail, implement, run
   `scripts/verify.sh --quick`.
3. A phase is done when its **Done when** list holds and `scripts/verify.sh` passes.
4. New test binaries go in `tests/<tier>/` with a `[[test]]` entry in the owning crate.
