# Architecture

[← Documentation](README.md)

![Architecture](diagrams/architecture.svg)

Solid boxes exist. Dashed boxes are planned, with the plan number.

## Crates

| Crate | Holds | Depends on |
|---|---|---|
| `mcli-core` | `Decision`, `Mode`, errors, state layout | `rustix` |
| `mcli-cli` | the `mcli` binary | core |
| `mcli-contracts` | types, schema validation, generated gRPC, compatibility check | core |
| `mcli-mocks` | `mcli-mock` | contracts |
| `mcli-conformance` | `mcli-conformance` | contracts |

`mcli-core` has no async runtime and no network dependency.

## Execution today

`mcli` parses arguments, resolves `McliHome` and prints. Logs go to stderr, data to stdout.
`mcli-conformance` reads a bounded file and validates it:

![Validation](diagrams/document-validation.svg)

## Planned hook flow

![Hook flow](diagrams/hook-flow.svg)

Severity order is `deny` > `escalate` > `patch` > `allow`; mode order is
`off` < `shadow` < `warn` < `enforce`. An unknown value from a newer peer decodes to the
strictest one.

## Storage

```
~/.mcli/                 $MCLI_HOME
├── run/mcli.sock        0700 directory; socket planned (03)
├── cache/mcli.db        planned (07)
├── telemetry/wal.db     planned (05)
└── bootstrap.yaml       planned (16)
```

The layout is defined and permission-checked in `mcli-core`; no command creates it yet.

## Networking

`mcli` and `mcli-conformance` open no connections. `mcli-mock` listens on loopback: HTTP for
the registry and MCP Forge, gRPC for the mediator. The planned interfaces IF-01 to IF-11 are
listed in [the plan](../plans/README.md#interfaces).
