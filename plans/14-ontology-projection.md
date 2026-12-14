# 14: Ontology grounding and projection

**Depends:** A on 02; B on 07 and A · **Class:** core · **Interfaces:** IF-01, IF-02, IF-05,
IF-06

## Goal
Every verb, rule, pattern, finding and capability is grounded in the four tiers of
`docs/adr/0007-ontology-grounding.md`. Part A (early) gives them shared concept ids. Part B
(later) compiles reasoning into flat tables. The agent never reasons.

# Part A: registry, references, seed tiers

Lands before the `v1` contract freeze (plan 02: `v1alpha` until plan 07 passes the golden
path). The schemas set `additionalProperties: false`, so adding even an optional field later
breaks older readers.

## Contracts
`contracts/schemas/concept-registry.json`, data in `contracts/ontology/registry.json`:
```jsonc
{ "registry_version":"1.0.0",
  "concepts":[{ "id":"sec:sql-injection", "iri":"<base>/sec#SqlInjection", "tier":3,
    "label":"SQL injection", "parents":["<id>"], "links":[{"rel":"addresses","id":"<id>"}],
    "tags":["appsec"], "status":"active|deprecated", "replaced_by":"<id>",
    "source":{"name":"..","version":"..","url":"..","licence":"..","digest":"sha256:.."} }],
  "bindings":[{ "kind":"verb|trigger|event_type", "name":"commit", "concepts":["dev:commit"] }] }
```
`ontology_revision` = `sha256:` digest of the canonical registry. Ids follow ADR 0007.
`concepts` below means: array of concept ids, unique, at most 32, tier 3 or 4 only.

### Fields to add
| File | Field | Required by |
|---|---|---|
| `mcli-pack.schema.json` | `ontology_revision` (string, the registry the pack was built against) | `validate-pack` |
| `mcli-pack.schema.json` | `rules[].concepts` | `validate-pack` |
| `mcli-pack.schema.json` | `patterns[].concepts` | `validate-pack` |
| `capability-manifest.json` | `concepts`, `ontology_revision` | `validate-plugin` |
| IF-06 `HookEvalResponse` | `findings[].concepts`, `ontology_revision` | agent always sends |
| IF-06 lineage response (plan 13) | `concepts` per node, `ontology_revision` | plan 13 |
| `telemetry-envelope.json` | `concepts`, `ontology_revision` (top level) | agent always sends |
| `telemetry-envelope.json` | `event_type` values `verb.ran`, `agent.action`, `pack.built`, `ontology.built` | - |
| `mcli.mediation.v1.MediationRequest` | `repeated string concepts = 11; string ontology_revision = 12;` | - |

All are optional in the schema; the column says what enforces presence. Unchanged:
`mcli-lock` (`ontology_revision` exists; it takes the digest above), `component-health`, and
`domains`, `tier3_domains`, `domain_tags`, which stay plain words resolved through `tags`.
Matching Rust types, fixtures and the golden pack, response, lineage and telemetry change in
the same task. `concepts` explains a decision; it never changes one in part A.

### Seed tiers
Smallest set that grounds what exists, not a survey:
- Tier 1: the BFO subset in ADR 0007.
- Tier 2: the CCO classes actually used as parents; PROV-O and the pinned alignment; `sec`,
  `infra`, `swdev` stubs with the NIST items that seed rules link to.
- Tier 3: `dev` (every plan 24 verb), `sec` (golden and first packs), `infra`, `cloud` neutral,
  then `cloud.aws|azure|gcp|oci|alibaba` with compute, object storage, identity and network
  only; `payments` for the golden pack.
- Tier 4: golden pack rule, pattern and pack version; the registry build itself.

# Part B: compiled reasoning

## Contracts
```rust
pub trait Projector { fn project(&self, tags: &DomainTags) -> Result<Projection, ProjectError>; }
// Projection { rule_ids, tool_allowlist, explanations: rule_id -> tier-3 wording, revision }
```
`FlatProjector` (plan 07 behavior) is the fallback. `CompiledProjector` reads a signed table
built upstream by `mcli ontology compile`.

## Constraints
G3, G4, G7, G9, G14, G15. Compilation runs upstream or in CI, never in the hook path, and
records PROV (plan 13). Tier 1 and 2 names never appear in agent, CLI, MCP or IDE output. A
compiled projection may add rules but not remove any the flat projector selects for security
packs.

## Test matrix
| ID | Scenario | Expected | Tier | Part |
|---|---|---|---|---|
| 14-TC-01 | Same input axioms in any order | identical table digest | unit | B |
| 14-TC-02 | Flat and compiled on golden tags | superset for security rules | integration | B |
| 14-TC-03 | Contradictory or cyclic axioms | compile error naming them | unit | B |
| 14-TC-04 | Scan all user-facing output for tier 1-2 names and IRIs | none | security | A |
| 14-TC-05 | Table missing or bad signature | flat projector, `degraded` | integration | B |
| 14-TC-06 | Axiom set producing rule explosion | capped with error | torture | B |
| 14-TC-07 | Registry: duplicate id or IRI, missing parent, tier inversion | rejected, naming it | unit | A |
| 14-TC-08 | Pack rule with unknown, tier 2 or no concept | `validate-pack` exit 1 | system | A |
| 14-TC-09 | Every verb, trigger and event type | has a binding | integration | A |
| 14-TC-10 | Removed or redefined id against the last release | build fails | integration | A |
| 14-TC-11 | Hook latency with and without concept tables | difference under 1 ms p95 | perf | A |
| 14-TC-12 | Imported file differs from its recorded digest | build fails | security | A |

## Tasks
Part A:
1. **Registry** schema, loader and checks: TC-07, 10.
2. **Contract fields** above, fixtures, conformance: TC-08; 02-TC-01..02 still pass.
3. **Seed tiers** in `ontology/`, vendored imports, notices; check the PROV alignment against
   the pinned CCO release: TC-09, 12.
4. **Concepts on findings and events** by table lookup: TC-04, 11.

Part B:
5. **Choose the reasoning subset** (which OWL or rule features are needed), recorded as an
   amendment to ADR 0007 with a sample from the domain owners.
6. **`Projector` seam and `FlatProjector`:** refactor only, existing tests unchanged.
7. **Compiler and signed table:** TC-01, 03, 06.
8. **`CompiledProjector` in shadow**, comparing with flat: TC-02, 05.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Ontology work becomes its own research project | seed only what a verb or rule uses; part B starts from a real sample |
| Wrong mapping read as compliance | links are labelled ours, with source and version |
| Upstream release breaks IRIs (CCO did in 2.0) | pinned, vendored imports; our ids stay stable |

## Done when
Part A: every verb, rule, pattern, finding and capability resolves to a registered concept.
Part B: removing the projection table changes nothing but the extra rules, and no upper-tier
term is visible anywhere.

## As built (part A, 2026-12-13)

- Registry: `contracts/ontology/registry.json`, schema `contracts/schemas/concept-registry.json`,
  loader and checks in `mcli-contracts` (`Registry`, `registry_breaking_changes`). Our IRIs are
  stored relative to the base.
- Base IRI: `contracts/ontology/config.json`; `MCLI_ONTOLOGY_BASE_IRI` overrides IRI expansion
  (`base_iri`). `ontology_revision` hashes the registry with IRIs expanded by the configured
  base, so changing the file changes it and the variable does not.
- Enforcement is `Registry::check_document`, run by `mcli-conformance`. Schemas and `decode`
  still accept documents without concepts. A revision other than the current one is accepted.
- `combine` copies a rule's concepts onto its findings (`RulePolicy.concepts`) and sends the
  snapshot's `ontology_revision`. Decisions do not change.
- The lineage response has no schema yet (plan 13); only the golden `lineage.jsonld` carries
  `mcli:concept` and `mcli:ontologyRevision`. No component emits telemetry or mediation
  requests yet, so only their contracts carry the fields.
- Added for the golden lineage nodes: `dev:source-file`, `dev:coding-agent`.

Not done:
- Turtle sources in `ontology/`, vendored BFO, CCO and PROV-O imports, their digests
  (14-TC-12), and the PROV alignment check against a pinned CCO release. No CCO class is used
  as a parent yet.
- `NOTICE` attribution is written by hand; a test checks it names each source and licence.
- 14-TC-10 compares with the last git tag and passes with a message while there is none.
