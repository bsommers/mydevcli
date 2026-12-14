# ADR 0007: Ontology grounding and provenance

Date: 2026-12-13 · Status: proposed

## Context
Founding principles 4 and 5 (`plans/README.md`, G14, G15): all functionality is aligned with
domain ontologies in four BFO-informed tiers, with PROV-O for provenance. The build
specification (section 4) treats tier 3 as line-of-business domains and embeds a semantic
compiler in the agent. This ADR widens tier 3 and moves all reasoning out of the agent.

## Decision

### Tiers
| Tier | Holds | Source |
|---|---|---|
| 1 top | A small subset of BFO 2020: entity, continuant, occurrent, independent continuant, material entity, specifically and generically dependent continuant, quality, role, disposition, process, site, temporal region | BFO, imported unchanged |
| 2 middle | CCO modules (agent, information entity, event, artifact, time first); PROV-O and its BFO alignment; our `sec`, `infra` and `swdev` modules that model NIST material | CCO, W3C, ours |
| 3 domain | `sec`, `infra`, `dev`, `cloud` (provider-neutral) with one module each for `cloud.aws`, `cloud.azure`, `cloud.gcp`, `cloud.oci`, `cloud.alibaba`, others later; business domains such as `payments` | ours |
| 4 instance | Reified individuals: a repo, file version, schema (OpenAPI, Protobuf, SQL), graph, cloud resource, rule, pattern, pack version, policy-as-code, ontology build, verb run | generated; policies are authored |

A lower tier specialises or instantiates a higher one, never the reverse. A provider module
maps its terms to neutral `cloud` concepts; providers never reference each other. Tier 4 about
a workstation stays on the workstation (G5).

Policies-as-code are tier 4 artifacts informed by tier 3 domain ontologies
([plan 25](../../plans/25-policy-as-code.md)).

### Base IRI
The base of our own IRIs (`<base>` in plan 14) is configurable and can be changed.
`https://chariot.org/` is an example for now; nothing may hard-code it. Contracts, packs and
output carry concept ids, so a change of base does not alter them. It does change our IRIs in
the registry and therefore `ontology_revision`. Imported IRIs (BFO, CCO, PROV-O) are not
affected.

### NIST material
NIST frameworks and catalogs are documents, not ontologies, and none is imported as one. Our
tier 2 modules model their items (a control, practice or outcome is an information content
entity that directs or describes acts) and keep the NIST identifier, document version and URL.
First inputs: [CSF 2.0](https://csrc.nist.gov/pubs/cswp/29/the-nist-cybersecurity-framework-csf-20/final)
(26 February 2024); [SP 800-53 Rev. 5](https://csrc.nist.gov/pubs/sp/800/53/r5/upd1/final),
also published as [OSCAL](https://pages.nist.gov/OSCAL/learn/concepts/layer/control/catalog/sp800-53rev5-example)
data (the generator input); [SSDF, SP 800-218 v1.1](https://csrc.nist.gov/pubs/sp/800/218/final)
(a 1.2 draft exists); [SP 800-207](https://csrc.nist.gov/pubs/sp/800/207/final) zero
trust; [SP 800-145](https://csrc.nist.gov/projects/cloud-computing/publications) cloud
definitions for the neutral `cloud` module. A generated link is a mapping claim of ours, not
a NIST statement or a compliance result.

### Concept references
- A **concept id** is `<module>:<slug>` (`sec:sql-injection`, `dev:commit`,
  `cloud.aws:object-bucket`), pattern `^[a-z][a-z0-9.]*:[a-z0-9][a-z0-9_.-]*$`, at most 96
  characters. The **concept registry** maps each id to exactly one IRI, a tier, a plain label,
  parents, links (for example `addresses` a NIST control), source, licence and status.
- Contracts, packs and output carry ids, not IRIs, and name only tier 3 or 4 concepts.
  Tier 1 and 2 are reached through registry parents. BFO and CCO names and IRIs never appear
  in agent, CLI, MCP or IDE output (G14). NIST control identifiers may appear in `report`.
- Rules, patterns, findings and capabilities carry `concepts`. Verbs, hook triggers and event
  types are bound to concepts in the registry (`bindings`), so requests need not repeat them.
- `validate-pack` rejects an unknown id and a rule, pattern or capability with none.
- Fields to add to the contracts: plan 14, part A.

### Hot path
No reasoner, triple store, OWL parser or SPARQL in `mcli-agent` or hooks. `mcli ontology
compile` runs upstream or in CI: it classifies, checks consistency and writes signed flat
tables (registry, rule to concepts, projection) keyed by `ontology_revision`, the digest of
the registry. The agent verifies and loads them at activation (G4) and does map lookups.
A missing table means the flat projector and `degraded`, never a skipped security rule.

### PROV-O and BFO
PROV-O is the record format (plan 13). The alignment to BFO and CCO is the third-party one of
[Prudhomme et al., Scientific Data 2025](https://doi.org/10.1038/s41597-025-04580-1), with
[CC0 mapping files](https://github.com/BFO-Mappings/PROV-to-BFO). It is not a W3C or BFO
standard. It is used at build time only.

| PROV-O | Aligned to |
|---|---|
| `prov:Activity` | equivalent to BFO process (`obo:BFO_0000015`) |
| `prov:Entity` | subclass of: independent continuant other than spatial region, or generically or specifically dependent continuant |
| `prov:Agent` | BFO: subclass of a material entity that participates in an activity and bears a role realized there. CCO: equivalent to a CCO Agent that is agent in some activity |
| `prov:Person`, `prov:Organization` | the CCO class intersected with `prov:Agent` |
| `prov:Role` | subclass of BFO role |
| `prov:Plan`, `prov:Bundle` | subclass of generically dependent continuant; CCO information content entity |
| `prov:Location` | equivalent to BFO site |

Caveats:
- A BFO-aligned `SoftwareAgent` is running software on a particular machine (a material
  entity), not the product or its code. We identify the agent per running session and link it
  to the product and version; a rule or pack is never an agent, it is a `prov:Plan` or an
  entity used.
- PROV lets an agent also be an entity, but
  [forbids an entity that is also an activity](https://www.w3.org/TR/prov-constraints/)
  (constraint 55). The build checks this.
- `prov:Entity` is a fixed aspect of a thing: a changed file is a new entity.
- The alignment was built against an earlier CCO release; plan 14 re-checks it against the
  pinned one.

### Stewardship
- The organisation's ontologists own creation and stewardship of tier 1 and tier 2 (tier 1 is
  almost certainly BFO).
- Ontologists and other governance teams select domain stewards for tier 3 and tier 4.
- Generally engineers, developers and specific teams are responsible for tier 4 and its
  alignment with tier 3.
- Most users never have to see tier 1 or tier 2; the tooling handles it.

### Governance and versioning
- Sources live in `ontology/` as Turtle, one module per file, reviewed like code. Each module
  has a named steward (above). Imports are vendored at a pinned release with digests; no build fetches
  "latest".
- An IRI and an id are never reused or redefined. Terms are deprecated with `replaced_by`.
- The registry has a semantic version and a digest. Adding terms is minor; changing a parent
  or removing a link is major. A lock records `ontology_revision`; a newer registry may add
  rules to a projection but not silently remove a security rule (G3).
- Every ontology build is a PROV activity naming its inputs.

### Licences
| Source | Terms |
|---|---|
| BFO 2020 ([ISO/IEC 21838-2:2021](https://committee.iso.org/standard/74572.html)) | files in [BFO-2020](https://github.com/BFO-ontology/BFO-2020) are CC BY 4.0: attribute. The ISO document itself is copyrighted; do not copy its text |
| [CCO](https://github.com/CommonCoreOntology/CommonCoreOntologies) | BSD-3-Clause. Since [2.0](https://github.com/CommonCoreOntology/CommonCoreOntologies/releases) a new namespace with opaque ids; it imports BFO 2020. 2.2 is listed as latest; the project advises waiting for 4.0 before upgrading |
| [PROV-O](https://www.w3.org/TR/prov-o/) (W3C Recommendation, 30 April 2013) | W3C document licence; reference the namespace `http://www.w3.org/ns/prov#`, keep notices |
| [NIST publications](https://www.nist.gov/open/copyright-fair-use-and-licensing-statements-srd-data-software-and-technical-series-publications) | works of NIST staff are not under US copyright, may be abroad; check each document and cite it |
| Cloud provider terms and docs | proprietary; use product names as identifiers, write our own definitions, copy no documentation |

`THIRD_PARTY` notices are generated from the registry's source records.

## Consequences
- Grounding is core: plan 14 part A lands before the `v1` contract freeze.
- We author most of tiers 2 and 3; BFO and CCO give structure, not security or cloud content.
- Developers see domain words; upper tiers can change without touching hooks.
- Ids are as expressive as the compiled tables. A question needing inference is answered
  upstream.

## Alternatives
- **Reasoner or triple store in the agent** (the specification): cannot be bounded within G2.
- **Full IRIs in every contract:** verbose, and exposes upper-tier namespaces.
- **Free tags only:** no shared meaning; kept only as the plain `domains` and `tags` aliases.
