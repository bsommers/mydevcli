# 16: Control plane and multi-node coherency

**Depends:** 08 · **Class:** optional · **Interfaces:** IF-11

## Goal
Management nodes push signed, versioned configuration to agents, stay coherent with each
other, and accept changes through one validated API.

## Contracts
The server is Go (`server/controlplane`); the agent client is Rust. The trait below is
written as a Rust signature for brevity and is implemented as a Go interface.

- `mcli.fds.v1` delta stream with `ACK`/`NACK`; type URLs for hook rules, pattern policy,
  MCP and capabilities, and secrets.
- Send order for additions: capabilities and MCP before hook rules that reference them;
  removals in reverse.
- `pub trait StateStore { fn head(&self) -> Rev; fn cas(&self, base: Rev, change: Change) ->
  Result<Rev, Conflict>; fn watch(&self, from: Rev) -> Stream<Rev>; }` in-memory and
  PostgreSQL (decided, D23).
- REST: `PATCH /v1/config/resources/{kind}/{name}` with `If-Match`.
- `snapshot(rev, node_profile) -> Snapshot` is pure; nodes compare content digests.
- Agent: the stream is a `ConfigSource` filling the `Org` layer; last good persisted.
- Bootstrap file `~/.mcli/bootstrap.yaml`: endpoints, trust root, credentials reference.

## Constraints
G1, G3, G4, G10. Snapshots are signed by a key the node holds or relayed pre-signed; agents
verify either way. Revisions never go backwards on an agent; a rollback is a new, higher
revision. A node never serves a revision it has not fully compiled.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 16-TC-01 | Two writers from the same base | one succeeds, one gets a conflict | integration |
| 16-TC-02 | Three nodes, same revision and profile | equal content digests | integration |
| 16-TC-03 | Agent moves to a lagging node | keeps newer revision | torture |
| 16-TC-04 | Invalid or badly signed resource | `NACK`, old revision serves, event raised | security |
| 16-TC-05 | Stream drops mid-update; duplicated or reordered delta | atomic apply or nothing | torture |
| 16-TC-06 | Store unavailable | nodes serve last snapshot; writes refused | torture |
| 16-TC-07 | Unauthorized or unauthenticated mutation | refused and audited | security |
| 16-TC-08 | 1,000 agents, one rule change | all converge; time recorded | perf |
| 16-TC-09 | Rotated credential via secret resource | used without restart, never logged | security |

## Tasks
1. **`StateStore` in memory, then PostgreSQL:** TC-01, 06.
2. **Snapshot compiler:** TC-02.
3. **Stream server and agent client:** TC-03, 04, 05.
4. **Mutation API with roles and audit events**, `mcli config apply`, admin MCP tools: TC-07.
5. **Secrets resources and credential rotation:** TC-09.
6. **Scale test:** TC-08.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| A compromised node pushes permissive policy | signing key separate from nodes where possible; agents refuse to loosen locked fields without the org signature |
| Bad change reaches the whole fleet | canary channel and `NACK`-rate halt |

## Done when
A rule promoted through the API reaches agents connected to different nodes at the same
revision, and a bad one is refused everywhere while the old one keeps working.
