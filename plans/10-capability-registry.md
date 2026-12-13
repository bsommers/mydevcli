# 10: Capability registry and discovery

**Depends:** 09 · **Class:** core · **Interfaces:** IF-07, IF-09

## Goal
One index of what exists, what is approved and what this repo uses, queried by people and
agents, where a lifecycle change mounts or unmounts a capability without reinstalling.

## Contracts
```rust
pub struct Registry;  // indexes CapabilityManifest from packs, MCP catalog, lock, providers
impl Registry {
    pub fn search(&self, q: &Query) -> Vec<Hit>;          // text, language, domain, kind
    pub fn inspect(&self, id: &CapabilityId) -> Option<Detail>;
    pub fn apply(&mut self, c: LifecycleChange) -> MountPlan;
}
pub fn effective_status(claims: &[Claim]) -> Status;      // strictest signed claim wins
```
MCP: tools `mcli_discover_capabilities`, `mcli_inspect_capability`; resource
`mcli://workspace/capabilities`. CLI: `mcli catalog search|status|inspect`.

Fallbacks: `on_unavailable` = `skip|warn|use_cached|fail_closed`; `on_rejected` =
`unmount_silent|warn_with_alternative|block`.

## Constraints
G3, G6, G9. Only signed org sources can set `active`; anything self-declared starts at
`candidate` and is shown but not mounted. `shadow` runs and records but changes no decision.
The registry works with zero providers beyond local packs.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 10-TC-01 | Every lifecycle transition | mounted, hidden or advisory as defined | unit |
| 10-TC-02 | Manifest claims itself `active` | treated as `candidate` | security |
| 10-TC-03 | Reject a capability while a call is in flight | call ends; next is refused with alternative | integration |
| 10-TC-04 | Duplicate ids, `superseded_by` cycle | deterministic winner; cycle reported | unit |
| 10-TC-05 | Each fallback value with its provider down | behaves as named | integration |
| 10-TC-06 | 5,000 manifests | search p95 under 25 ms | perf |
| 10-TC-07 | Manifest text containing instructions | returned as data, length-capped | security |

## Tasks
1. **Index and `effective_status`** (`src/mcli-registry`, SQLite): TC-01, 02, 04, 06.
2. **Mount and unmount** across evaluators and MCP upstreams: TC-03, 05.
3. **MCP surface and `mcli catalog`:** TC-07.
4. **`validate-plugin`** requires a health report and metrics (G11).

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Rejecting a security control removes protection | `security_control` rejection needs the same signed org authority as adding one, and is evented |

## Done when
Flipping one manifest to `rejected` removes it from discovery and hooks on the next sync, with
no restart.
