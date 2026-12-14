# 13: Provenance and lineage

**Depends:** 05, 07, 09 · **Class:** core · **Interfaces:** IF-05

## Goal
`mcli lineage <file|commit>` explains which pattern, rule, pack version and source produced
or changed it.

## Contracts
- Entities: `urn:mcli:file:<keyed-hash>`, `pack:<name>@<version>#<digest>`,
  `rule:<id>`, `source:<url>#<section>`. Activities: one per event. Agents: developer id,
  assistant, agent version.
- Relations: `wasGeneratedBy`, `used`, `wasDerivedFrom`, `wasAssociatedWith`,
  `wasInfluencedBy`.
- `pub fn trace(store: &ProvStore, r: &Ref) -> LineageGraph;` and `GET /v1/lineage/{ref}`.
- Local store is separate from the telemetry WAL: the WAL drops and is emptied after export,
  lineage must not.
- Commit linking: a `post-commit` shim records commit id to file hashes.

An assistant acting for a developer is recorded with `prov:actedOnBehalfOf`, which joins the
relations above.

## Constraints
G5, G7. Paths are stored locally only; exported graphs carry keyed hashes. Retention is
configurable and pruning is reported.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 13-TC-01 | Golden path: inject, edit, commit | chain reaches pack, rule and source | system |
| 13-TC-02 | File renamed, amended commit, rebase | traced by content, or says "unknown from here" | integration |
| 13-TC-03 | Hand-written file | reports no lineage; invents nothing | unit |
| 13-TC-04 | Export of a graph | PROV-O context valid; no paths | security |
| 13-TC-05 | Cycle or missing node | terminates, marks the gap | unit |
| 13-TC-06 | Store at one million edges | trace under 1 s | perf |

## Tasks
1. **Store and graph build from events** (`src/mcli-lineage`): TC-05, 06.
2. **`post-commit` shim** (extends plan 04): TC-01, 02.
3. **`mcli lineage`** text and `--json` output: TC-03.
4. **Export** JSON-LD inside the IF-05 envelope: TC-04.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Lineage read as proof of compliance | output states it records observed actions; local data is user-editable |

## Done when
The golden file traces to its rule and source section, and unrelated files report nothing.
