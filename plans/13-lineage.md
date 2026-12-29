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

## As built (2026-12-13)

- A file version is its git blob id; its entity is `urn:mcli:file:<keyed hash of the id>`.
  Renames, rebases and other rewrites that keep content keep lineage. Changed content that
  nothing recorded is reported as unknown.
- Store: `src/mcli-lineage`, at `<home>/lineage/lineage.db`. The telemetry writer hands each
  scrubbed envelope, with paths and commit ids kept beside it, to a lineage thread before the
  WAL append. A full queue, a refused record or an unusable store is counted: `degraded`
  holds `lineage`, health has a `lineage` component, and answers list the gap. Losses the
  store cannot be told of are counted in `<home>/lineage.missed`.
- A file is generated by a `PostToolUse` write. The `post-commit` shim reports each file of
  the commit with the blob it replaced (`POST /v1/commits`), which gives `wasDerivedFrom`.
- A verified pack's graph is stored when its rules load, and `config:<revision>` is derived
  from the loaded pack digests.
- `mcli lineage <file|commit>`: text shows local paths; `--json` is the export.
  `GET /v1/lineage/{ref}` takes an entity id, commit id or blob id and answers the same.
- Tests: TC-01 `tests/system/lineage_golden.rs`, TC-02 `tests/integration/lineage_rewrite.rs`,
  TC-07 and 09 `tests/integration/lineage_events.rs`, TC-11
  `tests/torture/lineage_unavailable.rs`.

### Gaps

- No injection (plan 09): TC-01 starts at the assistant's write. No MCP events. Of the event
  types, only `hook.evaluated` and `verb.ran` (from `post-commit`) are emitted.
- An evaluation names only the rules that found something. A clean write reaches the pack and
  its source files through `config:`, not each rule's primary source.
- A rule id is one node: after a pack update it is derived from every version that had it.
- Ontology and registry builds ship no PROV; only packs do.
- The export has its own schema, `mcli.lineage.export/v1`: `schema`, `found`, `graph` (PROV-O
  JSON-LD), `gaps`, `note`. It is not an IF-05 envelope. No qualified association names the rule followed.
- Retention: the daemon prunes at start and every 6 hours, keeping 90 days. `lineage.retention_days`
  in the local config file changes it (0 keeps all); org and repo files cannot set it.
- Identical content is one version: a hand-written file equal to a recorded one has its
  lineage. Empty files are never recorded.
- `PostToolUse` ids are SHA-1, so in a SHA-256 repository they do not match git's. With
  line-ending or clean filters, the written bytes and the committed blob differ.
- Merge commits git makes itself do not run `post-commit`. A hook shim installed before this
  plan does not report commits until `mcli bootstrap` is run again.
- A pre-commit or pre-push event records its first 32 files. A commit records up to 1024
  and counts the rest.
