# 18: Forge pack registry

**Depends:** 02, 07 · **Class:** server · **Interfaces:** IF-01, IF-02

## Goal
A Go service that accepts signed packs from pattern repos and serves them to agents.

## Contracts
- `POST /v1/packs` (CI identity, OIDC): a signed bundle in the plan 07 format.
- `GET /v1/index`: signed `{packs[{name,version,class,digest}]}`; `GET /v1/blobs/{digest}`.
- Layout `server/go.mod`, `server/registry`; Go types generated from `contracts/`.
- Storage seam: `type BlobStore interface { Put, Get, List }`, filesystem first.

## Constraints
G3, G4, G10, G11. A published `name@version` is immutable. A pack's `class` is allowed only
for publisher identities the org config maps to it.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 18-TC-01 | Publish, then an agent syncs it | verified and composed by the Rust agent | system |
| 18-TC-02 | Unsigned, wrong identity, republished version | refused | security |
| 18-TC-03 | Domain publisher claims `class: security` | refused | security |
| 18-TC-04 | Oversize or hostile archive | refused, bounded memory | torture |
| 18-TC-05 | Concurrent publish of one version | one wins | stress |
| 18-TC-06 | Restart mid-publish | no partial entry | torture |

## Tasks
1. **Go module and gate:** add `go vet` and `go test` stages to `scripts/verify.sh`; codegen
   from `contracts/`.
2. **Publish and verify:** TC-02, 03, 04, 05, 06.
3. **Index and fetch**, run against plan 07's client: TC-01.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| A compromised registry serves bad packs | agents verify publisher signatures themselves |

## Done when
A pack published by CI reaches an agent, and the same checks pass with the mock registry.
