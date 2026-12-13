# 14: Ontology projection

**Depends:** 07 · **Class:** optional · **Interfaces:** IF-02

## Goal
Upstream tiers 1-3 (BFO, security, domain) compile to flat tier 4 tables the agent already
understands, replacing tag matching without exposing upper tiers.

## Contracts
```rust
pub trait Projector { fn project(&self, tags: &DomainTags) -> Result<Projection, ProjectError>; }
// Projection { rule_ids, tool_allowlist, explanations: rule_id -> tier-3 wording, revision }
```
`FlatProjector` (plan 07 behavior) is the default. `CompiledProjector` reads a signed table
built upstream by `mcli ontology compile`.

## Constraints
G3, G4, G7, G9. Compilation runs upstream, not in the hook path. Tier 1 and 2 terms never
appear in agent, CLI or MCP output. A compiled projection may add rules but not remove any the
flat projector selects for security packs.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 14-TC-01 | Same input axioms in any order | identical table digest | unit |
| 14-TC-02 | Flat and compiled on golden tags | superset for security rules | integration |
| 14-TC-03 | Contradictory or cyclic axioms | compile error naming them | unit |
| 14-TC-04 | Scan all user-facing output for upper-tier IRIs | none | security |
| 14-TC-05 | Table missing or bad signature | flat projector, `degraded` | integration |
| 14-TC-06 | Axiom set producing rule explosion | capped with error | torture |

## Tasks
1. **Choose the reasoning subset** (which OWL or rule features are really needed) and record
   it in `docs/adr/0003-ontology.md`, with a sample from the domain owners. No sample, no
   further work.
2. **`Projector` seam and `FlatProjector`:** refactor only, existing tests unchanged.
3. **Compiler and signed table:** TC-01, 03, 06.
4. **`CompiledProjector` in shadow**, comparing with flat: TC-02, 04, 05.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Full ontology reasoning becomes its own research project | task 1 gates the plan; tags remain a supported end state |

## Done when
Removing the compiled table changes nothing but the extra rules, and no upper-tier term is
visible anywhere.
