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
| `ontology/` | concept registry and its base IRI |

## Concepts

Packs, manifests, findings, telemetry and mediation messages have optional `concepts` and
`ontology_revision` fields that name entries in the registry. `mcli-conformance` checks them; the
schemas do not require them, and they never change a decision
([plan 14](../plans/14-ontology-projection.md), part A).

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
    triggers: [PreToolUse, "git:pre-commit"]   # omit to run on every hook
    remediation_pattern: db/find-by-id
targeting: { languages: [typescript], tags: [payments] }
mcp_bindings:
  - server_id: mcp-forge/threat-model-advisor
    auto_attach_when: [api-route-created]
```

A pattern's `params` file is JSON, `{"<name>": {"required": bool, "default": "…", "pattern": "…"}}`
(all three optional), not a JSON Schema. A value without a declared `pattern` takes only
`[A-Za-z0-9_.-]{1,64}`.

A pattern may also list what it `provides`. These fields are validated today; nothing acts on
them until plans 06, 07 and 09.

## Not fixed yet

The `v1` contracts count as alpha until plan 07 passes the golden path. Signing and bundle
formats belong to plan 07; EA (IF-08) to plan 11; console API (IF-10) to plan 22.
