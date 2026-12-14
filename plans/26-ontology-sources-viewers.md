# 26: Pluggable ontology sources and viewers

**Depends:** 14 part A · **Class:** core (ports), optional (each adapter) · **Interfaces:** IF-01

## Goal
`mcli` works with [ontology-graph-visualizer](https://github.com/bsommers/ontology-graph-visualizer)
and tracks its ontologies. Owner requirement (2026-12-13): the viewer and the ontologies are
always pluggable and replaceable.

## Contracts
- **Exchange by document, never by code.** `mcli` links no viewer code and needs no viewer to
  run. The visualizer's formats (`stack-1.0.0`, scene IR `1.0.0`) are one adapter each.
- `OntologySource`: yields a neutral concept graph. Adapters: the built-in registry (default),
  a registry file, a visualizer stack or scene document.
- `GraphExporter`: concept graph to bytes, selected by format name. Adding a format or a source
  adds an adapter and changes no caller.
- Configuration, `<mcli home>/ontology.json`, user or org only, never read from a checked repo:
  `{ "sources":[{name,format,path}], "active":"builtin", "viewer":{format,command[],url} }`.
  No viewer is configured by default.
- `mcli ontology export [--format F] [--source S] [--all-tiers] [--out FILE]`,
  `mcli ontology diff <source> <source>`, `mcli ontology view` (export, then run the
  configured viewer command). Every command takes `--json` (G12).
- Each external source records the version and `sha256` it was read from; `diff` reports added,
  removed, re-tiered, re-parented and relabelled concepts. That is how `mcli` tracks the
  visualizer's ontologies: nothing is adopted without a person choosing it.

## Constraints
G3, G5, G7, G9, G14. Export shows tiers 3 and 4; tiers 1 and 2 need `--all-tiers` (for
ontologists). A replacement source passes the same registry checks as the built-in one, and
changing source never removes or weakens a security rule. No workspace path, content or
identity is exported. Imported files are untrusted: size, count and depth limits.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 26-TC-01 | Export the registry twice | identical bytes | unit |
| 26-TC-02 | Export accepted by the visualizer's own loader | loads, same node and edge counts | system, manual |
| 26-TC-03 | Visualizer stack imported, then exported | no concept or relation lost | integration |
| 26-TC-04 | Swap source, format and viewer by configuration only | each works, no code change | integration |
| 26-TC-05 | Oversized, malformed, duplicate ids, cycles, dangling edges | rejected, naming it | security |
| 26-TC-06 | Default export scanned for tier 1-2 names and IRIs | none | security |
| 26-TC-07 | Repo file tries to set a source or viewer command | ignored | security |

## Not in this plan
Turtle import; making a replacement source the active registry for packs and the daemon
(plan 14 part B decides how that revision is signed).

## As built (2026-12-13)

- Crate `mcli-ontology` and `mcli ontology export|diff|view`; see `docs/ontology-viewers.md`.
- TC-02, run once by hand: the loader (`loadStackFromString`, viewer commit `7604796`)
  accepted both exports with no warnings and kept every count: 64 nodes and 28 relations by
  default, 86 and 89 with `--all-tiers` (builtin registry 1.0.0). Nothing repeats this run.
- A third format, `graph-1.0.0`, carries the neutral graph (`groups`, `concepts`, `relations`)
  for a viewer that reads neither visualizer format.

Not done:
- Node positions, and module ids and names that differ from their graph's, are lost when a
  stack is rewritten.
- No events or PROV.
