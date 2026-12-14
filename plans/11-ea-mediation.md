# 11: Enterprise architecture providers

**Depends:** 10 · **Class:** optional · **Interfaces:** IF-08

## Goal
Vendor-neutral architecture decisions (radar ring, required patterns) from interchangeable
providers: Git ADR files first, then LeanIX.

## Contracts
```rust
pub trait EaProvider: Send + Sync {
  fn resolve_bounded_context(&self, repo: &RepoRef) -> Result<BoundedContext, EaError>;
  fn evaluate_tech_choice(&self, c: &TechChoice) -> Result<RadarVerdict, EaError>;
  fn required_patterns(&self, c: &ContextQuery) -> Result<Requirements, EaError>;
  fn emit_attestation(&self, a: &Attestation) -> Result<Ack, EaError>;
  fn capabilities(&self) -> EaCapabilities;
}
// ring: adopt | trial | assess | hold | reject | unknown
```
Routing: the spec's `mediation-routing.yaml` (lines 1097-1126) in the `Org` layer; lower
priority number wins; `strictest_wins` on conflicting verdicts; `shadow` providers are queried
and compared, never used.
MCP: `mcli_check_ea_alignment`; resource `mcli://ea/radar-constraints`.

## Where each part runs
The agent holds the `EaProvider` interface, the Git ADR provider, the cache and a remote provider
that speaks `mcli.ea.v1`. The LeanIX adapter and provider routing run in a Go service
(`server/ea`); no workstation holds LeanIX credentials or sees its vocabulary (D19). The server
part adds `contracts/proto/mcli/ea/v1/provider.proto` and an EA mock.

## Constraints
G1, G5, G9. Hooks read only the cached projection. Stale data is labelled with its age.
`unknown` never blocks. `emit_attestation` sends data outward, so it is off until the org
enables it.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 11-TC-01 | Shared provider conformance suite on each adapter | same results for same facts | integration |
| 11-TC-02 | Providers disagree; equal priority | strictest; deterministic | unit |
| 11-TC-03 | Provider down, rate limited, slow | cached answer with age; hook latency unchanged | torture |
| 11-TC-04 | Shadow provider differs | verdict unchanged; discrepancy counted | integration |
| 11-TC-05 | No provider configured | tools report `unmounted`; nothing else changes | smoke |
| 11-TC-06 | Unmapped vendor lifecycle value | `unknown`, warned | unit |
| 11-TC-07 | Attestation disabled | no outbound request | security |

## Tasks
1. **Interface, router, cache** (`src/mcli-ea`): TC-02, 03, 04, 05.
2. **Git ADR provider** (Markdown with front matter): TC-01.
3. **MCP tools and rejected-technology hook** (starts `shadow`).
4. **LeanIX adapter** (in `server/ea`, behind the proto and mock above): first write `docs/ea-leanix-mapping.md` from the real tenant's schema.
   The spec's field names (Fact Sheet types, `TechnicalFit`, lifecycle) are unverified. Test
   against recorded, sanitized responses: TC-01, 06, 07.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Wrong mapping blocks approved tech | shadow period with discrepancy review before enforce |
| Recorded fixtures leak internal architecture | synthesize fixtures; never commit real responses |

## Done when
The same query answers from Git ADRs alone and from both providers, and removing LeanIX needs
only a config change.
