# Checkpoint (refreshed after the CLI wiring, before `/clear`; claude-ultra session)

**A claude-pro session (6ce51343) was set to auto-resume at 9:30pm. If you are it: stop, do not edit
this repo or redo this work.**

## State

- Branch `feat/packs-engine-ontology`, from `main` at `1d55386`.
- Full gate **52/52 PASS**, `cargo deny` ok, on build-box label `resume` (2026-12-13 21:19):
  seam, packs (07), engine (06), ontology (26), daemon wiring.
- After that snapshot: `combine.rs` keeps a fix on a `deny` (06-TC-05). mcli-domain tests pass.
- Daemon: `src/mcli-agent/src/rules.rs` (verified packs from `$MCLI_HOME/mcli-sources.yaml`,
  built-in guards in shadow, 5 s reload, 7 d max age).
- Owner on a rejected pack at startup, verbatim: "keep the warning, don't block".
- CLI wiring done (`sync`, `lock`, `pack`, `init`, `patch apply`, hook patch saving,
  `validate-pack` compiles rules, signed-pack end-to-end test). Full gate 54/54 per its agent.
  No subagents running.

## Remote build

rsync tree (exclude `target`) to `~/wt/mydevcli-<label>` on the build box,
`CARGO_TARGET_DIR=$HOME/cargo-target/mydevcli-<label>`, `~/.cargo/bin` on PATH.

## Next

Done after `/clear` (2026-12-13 ~22:31): gate **54/54** confirmed on label `resume`; as-built notes
and statuses for plans 06, 07, 26; 26-TC-02 passed once against the real viewer loader.

1. Committed and pushed on `feat/packs-engine-ontology` (owner asked); no PR yet, `main` unchanged.
2. Then plan 13 (lineage).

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

