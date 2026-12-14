# 13: Provenance and lineage

**Depends:** records: 02, 05 and 14 part A; graph and query: 07, 09 · **Class:** core ·
**Interfaces:** IF-05

## Goal
PROV-O from the first event: no action is emitted without its record. `mcli lineage
<file|commit>` explains which actor, verb, pattern, rule, pack version, ontology revision and
source produced or changed it.

## Contracts
- Entities: `urn:mcli:file:<keyed-hash>` (one per content version),
  `pack:<name>@<version>#<digest>`, `rule:<id>`, `ontology:<revision>`, `config:<revision>`,
  `source:<url>#<section>`.
- Agents: developer (`prov:Person`, keyed hash), assistant session (`prov:SoftwareAgent`,
  `prov:actedOnBehalfOf` the developer), `mcli-agent` version, build pipeline. The agent is
  the running session, not the product (ADR 0007).
- Relations: `wasGeneratedBy`, `used`, `wasDerivedFrom`, `wasAssociatedWith`,
  `actedOnBehalfOf`, `wasAttributedTo`, `wasInformedBy`, `wasInfluencedBy`,
  `hadPrimarySource`; `qualifiedAssociation`/`hadPlan` names the verb or rule followed.
- Every activity has start and end time, `ontology:` and `config:` entities it used, and
  `mcli:concept` ids (plan 14).

| Activity | Used | Generated | Event |
|---|---|---|---|
| Ontology build | vendored sources with versions and digests | registry, tables | `ontology.built` |
| Pack build | rule and pattern sources, registry | signed pack | `pack.built` |
| Verb run (`check`, `scan`, `commit`, ...) | inputs, packs | report, patch or commit | `verb.ran` |
| Agent action (assistant tool call or write) | prior file versions | new file versions | `agent.action` |
| Hook evaluation, bypass | file, pack, rule | decision, patch | `hook.*` |
| Pattern injection, remediation | pattern, pack | files | `pattern.injected` |
| Sync, config, capability change | bundle or config | active revision | `sync.*`, `config.*`, `capability.*` |
| MCP call, escalation | server, tool | result reference | `mcp.tool_invoked`, `escalation.triggered` |

A run that only reads policy still records what it used (G15). A failed or denied activity is
recorded with its outcome.

- `pub fn trace(store: &ProvStore, r: &Ref) -> LineageGraph;` and `GET /v1/lineage/{ref}`.
- Local store is separate from the telemetry WAL: the WAL drops and is emptied after export,
  lineage must not. Records reach it off the hook path; if it cannot take one, the loss is
  counted and the graph marks a gap (G6).
- Commit linking: a `post-commit` shim records commit id to file hashes.
- Build activities ship their PROV inside the artifact (pack, registry), so a workstation can
  trace to sources offline; it is covered by the signature.

## Constraints
G5, G7, G15. Paths are stored locally only; exported graphs carry keyed hashes, never
content digests of workspace files. Arguments, prompts and code are never recorded.
Retention is configurable and pruning is reported.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 13-TC-01 | Golden path: inject, edit, commit | chain reaches pack, rule and source | system |
| 13-TC-02 | File renamed, amended commit, rebase | traced by content, or says "unknown from here" | integration |
| 13-TC-03 | Hand-written file | reports no lineage; invents nothing | unit |
| 13-TC-04 | Export of a graph | PROV-O context valid; no paths | security |
| 13-TC-05 | Cycle or missing node | terminates, marks the gap | unit |
| 13-TC-06 | Store at one million edges | trace under 1 s | perf |
| 13-TC-07 | Every event type | carries a graph with activity, agent and `used` | integration |
| 13-TC-08 | Graph checked against PROV constraints (an id both entity and activity) | rejected | unit |
| 13-TC-09 | Assistant action | session agent acts on behalf of the developer | integration |
| 13-TC-10 | Pack and registry build | traces to each source, version and digest | system |
| 13-TC-11 | Store unavailable during hooks | decision unaffected; gap counted and shown | torture |

## Tasks
1. **Record builder** used by every event emitter (with plan 05): TC-07, 08, 09.
2. **Build provenance** for ontology and pack builds (with plans 14 and 07): TC-10.
3. **Store and graph build from events** (`src/mcli-lineage`): TC-05, 06, 11.
4. **`post-commit` shim** (extends plan 04): TC-01, 02.
5. **`mcli lineage`** text and `--json` output: TC-03.
6. **Export** JSON-LD inside the IF-05 envelope: TC-04.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Lineage read as proof of compliance | output states it records observed actions; local data is user-editable |
| Volume from recording every evaluation | retention and pruning; TC-06 |

## Done when
Every event type carries valid PROV, the golden file traces to its rule and source section,
and unrelated files report nothing.
