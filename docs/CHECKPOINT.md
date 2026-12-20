# Checkpoint (2026-12-15)

## State

- Branch `feat/mcp`: plan 09 (`0347623`) plus follow-up commits of fixes, pushed. No pull requests.
- Full gate `scripts/verify.sh` on the committed code: **89/89 PASS**.
- `.claude/` stays untracked; never `git add` it.
- ADR 0008 built, committed and pushed to `feat/mcp`; full gate 99/99. No pull request.
- Bypass log, lineage retention and export schema built; full gate 101/101 with the new tests (run locally).

## Next step

Nothing in progress. ADR 0008 is done; wait for the owner's next request.

Decided while building (tell the owner): required packs must be signed by a `packs` key in the
system file and keep rule precedence; an optional bundle once accepted is strict if removed;
rootless containers (user namespaces) get the strict state.

Open limits: daemon socket and `org-state.json` are user-owned (same-user process can answer
`/v1/org/mcp`, or delete record and cache to look never-synced); duplicate required pattern id
makes injection ambiguous; MCP rule view has no org layer; built-in check ids overridable by a
user pack; no signed end-to-end test; Linux only. Cleanups: `SystemOrg::check(bytes)`,
`SyncOptions.required`.

## Authorizations

The owner approved committing and pushing the ADR 0008 build to `feat/mcp`, without a pull
request. That is used up. Nothing approves a further commit, push or PR.

## Dead ends and traps

- The build box sometimes refuses SSH after quick reconnects; retry later or build locally with
  `umask 022` and a target dir off `/tmp`.
- Leftover fix build outputs (`cargo-target/mydevcli-fix{a,b,c}`, about 31 GB) can be deleted.

## Open after the fixes

- Follow-up hardening items are in the agent's private memory notes, not here: public repo.
- `config_*` tests fail under umask 002 or a world-writable temp dir (also before these fixes).

## Waiting on owner

1. Further commits and pushes: approvals cover only work already pushed.
2. Signed org config: answered; see the end of `docs/adr/0008-signed-org-config.md`.
3. Decided 2026-12-19 and built: tighten-only config kept; bypass reason kept locally in
   `bypass-reasons.jsonl`; lineage retention 90 days (`lineage.retention_days`, local file only);
   lineage export has its own schema `mcli.lineage.export/v1`. Tests: `tests/system/bypass_log.rs`,
   `tests/integration/lineage_prune.rs`. No test that retention 0 keeps records (would need
   `Feed::start` to take the retention).
4. GSD onboarding: answered "recommend no, `plans/` is the contract"; no reply.

## Lessons from plan 08

- Never read untrusted YAML into a value tree: aliases expand it (`mcli_config::parse` uses
  bounded visitors). `mcli-packs` `detect_workspace` still does, off the daemon path.
- The contract's `wire_enum!` types turn unknown strings into a default; strict input needs its
  own enums.

## Where to look

- `plans/README.md` for plan status; each plan's "As built" section lists its gaps (09 is the latest).
- Plan 08: `src/mcli-config`, `src/mcli-agent/src/settings.rs`, `src/mcli-cli/src/cmd/config.rs`.
- Lineage: `src/mcli-lineage`, `src/mcli-agent/src/lineage.rs`, `src/mcli-cli/src/cmd/lineage.rs`.
- Existing installs need `mcli bootstrap` again to get the `post-commit` shim.
- Integrator notes for plans 06 and 07: this file as of commit `f4637f2`.

## Remote build

Heavy builds and the gate run on the Linux build box (see the private global instructions). rsync the
tree (exclude `target`, `.venv`, `.claude`) to `~/wt/mydevcli-<label>`,
`CARGO_TARGET_DIR=$HOME/cargo-target/mydevcli-<label>`, `~/.cargo/bin` on PATH.

**Repo is public: no build-box name or local paths in files.**

## Known gaps outside plan 13

Not rechecked against the latest code:

- Not wired: per-workspace targeting, approved MCP server list in hook rules (no org config yet), shadow hits not
  recorded, one patch per response.
- 06-TC-11 gate not in `validate-pack` (no golden-set format: needs a contract decision).
- No `sync --update`, so exact pins in the home lock never move.
- Tampering while the daemon runs only logs; the warning shows after restart.
- BFO/CCO/PROV-O imports (14-TC-12); 14-TC-10 passes vacuously until a release tag exists.
- No live Claude Code test; bootstrap never run on the real HOME.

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
- "make sure we're able to work with this vizualizer and track along with its related ontolgoies
  (the viewer and the ontologies should always be pluggable and replaceable!)
  https://github.com/bsommers/ontology-graph-visualizer.git" (plan 26; 26-TC-02 must run against the
  real viewer loader. Told owner: built-in registry stays active; export shows tiers 3-4 unless
  `--all-tiers`.)

Confirmed choices ("yes, start plans 06 and 07 and keep those choices"): no `mcli` confirmation prompt
on commit/push; signed-policy override is not a loosening; daemon down means warn (`standard`) or
block (`critical`); writes outside the Claude Code project are refused; ISC and CDLA-Permissive-2.0
in `deny.toml`; telemetry key is a 0600 file.
