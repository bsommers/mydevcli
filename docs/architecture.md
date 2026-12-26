# Architecture

[← Documentation](README.md)

The system architecture that supports a unified developer experience. The experience itself is
described in [Developer experience](developer-experience.md): the same checks, patterns and
explanations in git, AI assistants, IDEs and the terminal. This page shows which part delivers
each of those.

**Much of it is planned.** "Built" below means the code exists today; a number in brackets is the
[plan](../plans/README.md#phases) that delivers a planned part. Where a plan and the
[build specification](../spec/forge_ecosystem_build_specification.md) differ, the plan wins.

![Architecture](diagrams/architecture.svg)

Solid boxes exist. Dashed boxes are planned, with the plan number.

## What the developer gets, and what delivers it

| The developer gets | Delivered by | Status |
|---|---|---|
| One command to wire up git and an assistant, check it, and remove it | `mcli bootstrap`, `doctor`, `uninstall` | built [04] for git and Claude Code |
| The same check on commit, push and assistant edits | shims that call `mcli-agent`; they hold no policy | built [03, 04] for git and Claude Code; no rules yet |
| A fast answer that works offline | rules evaluated locally by the agent from cached signed packs | planned [06, 07] |
| A proposed fix, not only a refusal | rule engine: Tree-sitter and Wasm rules, unified diffs | planned [06] |
| Organization rules that stay current but reproducible | signed pack registry, pack composition, `mcli.lock` | planned [07, 18] |
| Settings changes that apply without a restart | layered config and live reload, `mcli config` | planned [08] |
| Approved patterns and tools inside the assistant | local MCP server and proxy, capability registry, MCP Forge | local server built [09] (stdio; upstream servers from the signed organisation bundle, ADR 0008); rest planned [10, 19] |
| Architecture decisions applied to their work | architecture providers (Git ADRs, LeanIX) | planned [11] |
| Warning of schema drift | scraper/differ adapter and drift hook | planned [12] |
| "Why is this code like this?" | provenance graph, `mcli lineage` | built, with gaps [13] |
| A second opinion on risky changes, with a bounded wait | escalation to the AICL mediator | planned [15, 20] |
| Their own numbers, and exactly what would be sent | local event log, `mcli stats`, `mcli telemetry show` | built [05] |
| Findings and fixes in the editor | VS Code and JetBrains extensions | planned [23] |
| Fleet and rule-health views | console API, web UI, telemetry collector | planned [17, 21, 22] |

## One hook, end to end

![Hook flow](diagrams/hook-flow.svg)

The agent's evaluate endpoint [03] and the shims [04] are built. With no rules yet, a checked
request returns `allow`; rules [06] are planned. The message shapes are in `contracts/`.

- Decision severity is `deny` > `escalate` > `patch` > `allow`.
- Mode order is `off` < `shadow` < `warn` < `enforce`. `shadow` records and returns `allow`;
  `warn` returns `allow` with findings; `enforce` returns the computed decision.
- An unknown value from a newer peer decodes to the strictest one.
- `pre-commit` never edits files or the index: it blocks and prints the diff.

## The four planes

| Plane | Parts | Role | Status |
|---|---|---|---|
| 1. Upstream registries (Go) | pack registry ("Forge"), MCP Forge | publish signed rule and pattern packs; catalog approved MCP servers and broker tokens | planned [18, 19]; loopback mocks built |
| 2. AICL coordination (Go) | mediator, control plane, architecture providers, telemetry collector, console | judge escalations, push config, aggregate events and lineage, show fleet health | planned [11, 16, 17, 20, 21]; mock mediator built |
| 3. Workstation agent (Rust) | `mcli-agent`: hook API, rule engine, pack cache and lock, event log, MCP server | make decisions on the developer's machine | daemon and hook API [03], telemetry [05] and concepts on findings [14A] built; the rest planned [06-10, 13, 14B, 15] |
| 4. Developer surfaces | `mcli` CLI, git and assistant shims, IDE extensions | what the developer touches | CLI, git and Claude Code shims built [04]; other assistants and IDE extensions planned [04, 23] |

The workstation plane runs without planes 1 and 2. They are optional services added around it
and, apart from an explicit escalation, no hook decision waits on them. The console web UI [22]
is TypeScript and replaceable behind its API.

## Interfaces

The contracts for these are defined in plan [02](../plans/02-contracts.md) unless noted. A
defined contract does not mean a running implementation.

| ID | Between | Form | Implemented by |
|---|---|---|---|
| IF-01 | pattern repos → registry | `mcli-pack.yaml`, signed bundle | planned [07, 12, 18] |
| IF-02 | registry → agent | OCI or HTTPS bundle fetch | planned [07, 18] |
| IF-03 | MCP Forge → agent | MCP over streamable HTTP | planned [09, 19] |
| IF-04 | agent ↔ mediator | gRPC `mcli.mediation.v1` | planned [15, 20] |
| IF-05 | agent → collector | OTLP and PROV-O JSON-LD | OTLP sender built [05]; PROV-O and collector planned [13, 21] |
| IF-06 | shims and extensions ↔ agent | HTTP/1.1 and JSON on a Unix socket | agent [03], git and Claude Code shims [04] built; extensions planned [23] |
| IF-07 | assistants and IDEs ↔ agent | MCP, stdio or loopback HTTP | stdio built [09]; HTTP planned |
| IF-08 | agent/mediator ↔ EA system | `mcli.ea.v1` provider (defined in plan 11) | planned [11] |
| IF-09 | anyone → component health | `ComponentHealthReport` | agent's `/v1/system/plumbing` built [03]; `mcli doctor` built [04]; other components planned |
| IF-10 | console → fleet backend | REST (defined in plan 22) | planned [17, 21, 22] |
| IF-11 | management node → agent | gRPC delta discovery `mcli.fds.v1` | planned [16] |

## Key guarantees

These bind every plan ([global constraints](../plans/README.md#global-constraints)). They are
requirements on the design; most cannot be observed until the parts that carry them exist.

- **Offline first.** No decision waits on the network, except an explicit escalation, which has
  a deadline and a fallback.
- **Fast.** Target: warm `allow` under 10 ms at p95 for a file up to 200 KiB, with a 50 ms hard
  deadline per local evaluation. Measured once on
  Linux with no rules: p95 2.6 ms for git, 3.6 ms for a 200 KiB assistant write
  ([plan 04](../plans/04-shims-bootstrap.md#as-built-2026-12-13)).
- **Tighten only.** No repo file, local override, environment variable or agent-reachable API
  can loosen a signed organization rule.
- **Verify before load.** Unsigned or badly signed packs and config are never applied.
- **No source leaves the machine** in telemetry, lineage or escalation: no code, prompts, diffs,
  absolute paths or raw identities.
- **Never silent.** Skipped checks, fallbacks and dropped events are reported and counted.
- **Deterministic.** Same inputs, packs and config give the same decisions and patches.
- **Git safety.** The index is never modified, nothing is committed for you, and existing hooks
  keep running.
- **Optional stays optional.** Core crates do not depend on optional ones.

The socket permissions and peer check do not separate processes running as the same user,
including an AI agent. The protection there is that the API cannot loosen policy.

## What is built today

| Crate | Holds | Depends on |
|---|---|---|
| `mcli-core` | `Decision`, `Mode`, errors, state layout | `rustix` |
| `mcli-cli` | the `mcli` binary, hook shims and adapters, install and uninstall | core, agent, domain, contracts, telemetry |
| `mcli-domain` | decision logic, free of transport and runtime ([ADR 0005](adr/0005-hexagonal-architecture.md)) | core, contracts |
| `mcli-agent` | socket adapter and daemon lifecycle | domain, core, contracts, telemetry |
| `mcli-contracts` | types, schema validation, concept registry, generated gRPC, compatibility check | core |
| `mcli-telemetry` | scrubber, sealed local queue, OTLP exporter | core, contracts |
| `mcli-mocks` | `mcli-mock` | contracts |
| `mcli-conformance` | `mcli-conformance` | contracts |

`mcli-core` has no async runtime and no network dependency.

**Execution.** `mcli` parses arguments, resolves `McliHome` and prints. Logs go to stderr, data
to stdout. `mcli agent start` runs the daemon, which passes requests from its socket to
`mcli-domain`. `mcli-conformance` reads a bounded file and validates it:

![Validation](diagrams/document-validation.svg)

**Storage.** The layout is defined and permission-checked in `mcli-core`; starting the agent
creates it. `bootstrap` adds its hooks and records.

```
~/.mcli/                 $MCLI_HOME
├── run/mcli.sock        0700 directory; socket 0600
├── run/agent.log        background agent log (not rotated)
├── hooks/               git hooks installed by bootstrap
├── install.json         what bootstrap changed; backups/ holds the originals (never of the Claude Code user config)
├── policy-fallback.json warn or block when the agent is down
├── cache/mcli.db        planned (07)
├── telemetry/wal.db     encrypted event queue; key and config.json beside it
└── bootstrap.yaml       planned (16)
```

**Networking.** `mcli` and `mcli-conformance` open no network connections; the agent listens
only on its Unix socket, and connects out only if telemetry export is configured. `mcli-mock` listens on
loopback: HTTP for the registry and MCP Forge, gRPC for the mediator. See
[mocks and conformance](mocks-and-conformance.md) and [contracts](contracts.md).

Languages are recorded in [ADR 0001](adr/0001-languages.md): Rust on the workstation, Go for
server APIs (recommended, not yet confirmed), TypeScript and Kotlin for the web and IDE clients.
