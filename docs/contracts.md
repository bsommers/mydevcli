# Contracts

[← Documentation](README.md) · plan: [02](../plans/02-contracts.md)

`contracts/` is the source; Rust types follow it.

| Path | Holds |
|---|---|
| `schemas/` | pack, lock, telemetry, capability manifest, health |
| `openapi/` | agent local API (IF-06), registry (IF-02), MCP Forge (IF-03) |
| `proto/` | mediation (IF-04), discovery (IF-11) |
| `fixtures/valid`, `fixtures/invalid` | one example or fault per file |
| `fixtures/golden` | one rule, fix, input file, expected response and lineage |

## Loading untrusted documents

`parse` and `decode` accept JSON or YAML, apply the size (8 MiB) and depth (64) limits, then
the schema, then pack rules (unique ids, contained paths). `inspect` returns every fault.

## Pack

```yaml
apiVersion: mcli/v1
kind: Pack
name: golden/appsec
version: 1.0.0
class: security          # security | platform | domain
rules:
  - id: sec/no-raw-sql
    engine: treesitter   # treesitter needs `language`
    language: typescript
    source: rules/no-raw-sql.scm
    severity: high
    default_mode: enforce
    on_unavailable: fail_closed
```

## Not fixed yet

The `v1` contracts count as alpha until plan 07 passes the golden path. Signing and bundle
formats belong to plan 07; EA (IF-08) to plan 11; console API (IF-10) to plan 17.
