# Checkpoint (refreshed after the CLI wiring, before `/clear`; claude-ultra session)

**A claude-pro session (6ce51343) was set to auto-resume at 9:30pm. If you are it: stop, do not edit
this repo or redo this work.**

## State

- `main` `1d55386`; `feat/packs-engine-ontology` `20f15b8` committed and pushed (owner asked); no PR.
- Current branch `feat/lineage` off `20f15b8`, nothing committed. Gate was 54/54 on `20f15b8`'s code.
- Owner, verbatim: "yes, commit on a new branch and push it", "start plan 13 on a branch off this one",
  "should we onboard this to GSD for tracking and build?" (answered: recommend no, `plans/` is the
  contract; no reply yet). Committing or pushing `feat/lineage` has not been asked for.
- Repo is public: no build-box name or local paths in files.

**2026-12-13, latest (supersedes "Next" item 2 below):** plan 13 is built and wired on `feat/lineage`,
committed and pushed (owner: "yes, commit and push"), no PR; full gate **63/63** (label `lineage`, rerun by the main session). Gaps are in plan 13
"As built". Both `.claude/worktrees/agent-*` copies are now redundant (not removed).
Waiting on owner: lineage retention default and config key (nothing calls `prune`);
whether the export (shape of the envelope's `provenance` member) needs its own schema.

## Remote build

rsync tree (exclude `target`) to `~/wt/mydevcli-<label>` on the build box,
`CARGO_TARGET_DIR=$HOME/cargo-target/mydevcli-<label>`, `~/.cargo/bin` on PATH.

## Next

Done after `/clear` (2026-12-13 ~22:31): gate **54/54** confirmed on label `resume`; as-built notes
and statuses for plans 06, 07, 26; 26-TC-02 passed once against the real viewer loader.

1. Committed and pushed on `feat/packs-engine-ontology` (owner asked); no PR yet, `main` unchanged.
2. Plan 13. Design: the lineage store ingests the PROV graph of each telemetry envelope (keyed,
   path-free) plus local-only paths and commit ids; file identity = git blob id.
   - **Store: done**, uncommitted in `.claude/worktrees/agent-a6a09af1fe306486d`: `src/mcli-lineage`,
     workspace member, `Cargo.lock`, tests `lineage_*` + `tests/support/lineage.rs`. Agent's run: 17
     tests (13-TC-03,04,05,06,08), clippy, fmt ok; verify.sh not run; tests never seen red.
     API: `ProvStore::open(path)` (tightens parent dir to 0700, give own subdir), `insert(graph,
     &Local{paths,commit,recorded_at})`, `note_gap(n)`, `prune(t)`/`last_prune`, `paths_of`,
     `trace(&store, &Ref::{Entity,Path,Commit})` -> `LineageGraph{found,nodes,gaps}.to_jsonld()`.
     Wiring notes: `scrub` graphs make no file entities yet (need `wasGeneratedBy`/`wasDerivedFrom`);
     one bad value rejects the insert (ids `urn: pack: rule: ontology: config: source:`,
     `urn:mcli:file:<token>`, inline `qualifiedAssociation`, `mcli:outcome`); hash the current file
     and use `Ref::Entity` (Path = last recorded); export omits gaps and the "observed actions, not
     proof" note (caller adds); nothing calls `prune` yet (retention config needed).
   - **Pack PROV: done**, uncommitted in `.claude/worktrees/agent-a889e3a4bef12ab8b` (branch
     `worktree-agent-a889e3a4bef12ab8b`): `mcli_packs::{build_at}`, `VerifiedPack::provenance()`,
     rule `reference` field. Agent's run: 294 tests, clippy, fmt ok; verify.sh not run.
     Gaps: times only with `SOURCE_DATE_EPOCH`; strict graph equality on verify (shape changes
     need a compat path); no registry/ontology build PROV; `reference` undocumented.
   - No agents running. Next: copy both worktrees' changes (incl. untracked) into `feat/lineage`, then wire: daemon
     feeds the store (plus pack `provenance()` on load), telemetry digests become git blob ids,
     `post-commit` shim, `mcli lineage [--json]`, `GET /v1/lineage/{ref}`, export; tests
     13-TC-01,02,07,09,11; full gate; "As built" in plan 13 (MCP/injection events wait for
     plan 09). Never `git add` `.claude/`.

Gaps not wired: per-workspace targeting, approved MCP server list (no org config yet), shadow hits
not recorded (no data for rule promotion), one patch per response.
06-TC-11 gate not in `validate-pack` (packs define no golden-set format: needs a contract
decision). No `sync --update`, so exact pins in the home lock never move (agent suggests adding
it). Tampering while the daemon runs only logs; the warning shows after restart.
No `sync.completed`, metrics or PROV.

## Packs report (07), for integration

- API (`mcli_packs`): `SourcesConfig::load`, `.trust_root()`; `build(dir)`, `bundle.sign(&key,
  expires)`, `VerifiedPack::verify`; `Store::new(home).sync(&cfg, &SyncOptions::new(
  store.home_lock(), now))` (repo lock: `activate=false`, `update=Update::{None,All,Pack}`,
  `allow_downgrade` from CLI only); `Store::load(&trust, &LoadOptions{now,max_age})` ->
  `Active::{snapshot, snapshot_for(&Workspace)}`; `init_stack`, `detect_workspace`.
- Integrator: on `LoadError::Rejected` keep the old snapshot, never allow silently at startup;
  stale/expired rules use evaluator `"stale"` (register none); set a real `max_age`; trust only
  from mcli home/org config; fill `approved_mcp_servers` from org config.
- Signing: Ed25519 via `ring` (`docs/adr/0002-signing.md`); no keyless/issuer, cosign or
  transparency log (compared from docs only, neither built).
- 28/28 tests (agent's run); clippy, fmt, deny licences ok. New deps base64, semver, tar, flate2.
- Missing: CLI/daemon wiring, events/metrics/health (G11), PROV (G15), `oci://`, TLS untested,
  registry index signature ignored, `escalate` flag not carried, concepts not checked,
  blob GC, `pack keygen` verb; TC-10 used threads, not processes.

## Engine report (06), for integration

- API (`mcli_engine`): `evaluators()` (`treesitter`, `wasm`, `guard`), `validate(&snapshot)`,
  `guard::{builtin_rules, SECRET_RULE, MCP_RULE}` (shadow), `patch::apply(root, &patch)`,
  `golden::{run, Report::passes}`, `MAX_CONTENT_BYTES` 2 MiB.
- 37/37 tests, clippy, fmt (agent's run). TC-11 release p95 8.6 ms (limit 10). `cargo deny` not
  run. New deps: tree-sitter (+3 grammars), wasmi, similar; dev wat.
- Integrator: agent registers `evaluators()`, calls `validate()` before `replace_snapshot`
  (also precompiles, else first request can exceed 50 ms), merges `builtin_rules()`, fills
  `approved_mcp_servers`; CLI `patch apply` (a PreToolUse patch returns `BaseChanged`);
  `validate-pack` runs `golden` in release.
- **Fix:** `combine` returns `deny` with no patch if any enforced finding is unpatched, so the
  higher-priority patch (06-TC-05) never reaches the response. Also drops shadow hits (no data
  for promotion) and returns one patch per multi-file request.
- Golden `.scm` uses `@sql`, not `@violation` (fix fixture, drop fallback); Wasm ABI (`memory`,
  `evaluate`, host grows memory) should go in plan 06. No Python parameterization, no `.js`.

## Visualizer (owner, verbatim)

"make sure we're able to work with this vizualizer and track along with its related ontolgoies
(the viewer and the ontologies should always be pluggable and replaceable!)
https://github.com/bsommers/ontology-graph-visualizer.git". Plan written:
`plans/26-ontology-sources-viewers.md`. Told owner: built-in registry stays active; export shows
tiers 3-4 unless `--all-tiers`. 26-TC-02 must run against the real viewer loader.

## Owner decisions (verbatim)

- "yes AI assistant can fully operate mcli , any verb"
- "chariot.org for the example webdomain for now (modify able and fully configurable)"
- "organization's ontologists own the stewardship and/or creation of all ontologies at Tier-1,
  Tier-2. Tier-1 is almost >99% assured to be a BFO. Ontologists and other governance teams select
  domain stewardship of Tier-3, and Tier-4. Generally, engineers, developers, and specific teams are
  responsible for Tier-4 and being aligned with Tier-3. most people should never have to worry about
  Tier-1, Tier-2 because this system and our tooling deals with it behind the scenes"
- "dependecy, vulnerability scanning and waviers are in scope and handled by policy-as-code with
  manual override as needed per policy that is to be specified in the future ( and changeable).
  Policies-as-code are also Tier-4 artifacts with Tier-3 domain ontologies informing them"
- "mcli is the front door or the primary user interface to software factories (dim, dark, other at
  any level 1-5)"
- "Work in parallel subagents whenever possible"

## Choices confirmed by owner (2026-12-13, "yes, start plans 06 and 07 and keep those choices")

No `mcli` confirmation prompt on commit/push; signed-policy override is not a loosening; daemon
down means warn (`standard`) or block (`critical`); writes outside the Claude Code project are
refused; ISC and CDLA-Permissive-2.0 in `deny.toml`; telemetry key is a 0600 file.

## Not done

- BFO/CCO/PROV-O imports (14-TC-12); 14-TC-10 passes vacuously until a release tag exists.
- No live Claude Code test; bootstrap never run on the real HOME. Only `hook.evaluated` emitted.

