# 19: MCP Forge gateway

**Depends:** 02, 09 · **Class:** server · **Interfaces:** IF-03

## Goal
A Go service holding the catalog of vetted MCP servers and issuing short-lived credentials.

## Contracts
- `GET /v1/catalog`: signed list of `{id, version, transport, tools[{name, schema_sha256}],
  lifecycle_status}`.
- `POST /v1/tokens {server_id}`: user OIDC in, scoped token out, lifetime 1 h or less.
- Layout `server/mcpforge`.

The gateway also applies per-server, per-developer rate limits, and runs any server it hosts in
a sandbox with no network or filesystem access beyond its catalog entry. Both need tests before
the plan is done: over-limit calls are refused and audited; a sandbox escape attempt fails.

## Constraints
G3, G5, G11. The gateway never stores a user's upstream secret in logs or the catalog.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 19-TC-01 | Agent syncs catalog and calls a tool with a brokered token | works end to end | system |
| 19-TC-02 | Token for an unapproved or rejected server | refused and audited | security |
| 19-TC-03 | Expired or wrong-audience identity | refused | security |
| 19-TC-04 | Gateway down | agent uses cached catalog; `degraded` | integration |
| 19-TC-05 | Secrets in logs under failure | none | security |

## Tasks
1. **Catalog with signing and lifecycle:** TC-04.
2. **Token broker:** TC-02, 03, 05.
3. **End-to-end with the Rust multiplexer:** TC-01.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Broker is a high-value target | short lifetimes, per-server scope, audit |

## Done when
Rejecting a server in the catalog removes its tools from assistants on the next sync.
