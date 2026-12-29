---
status: IN PROGRESS (PR #4 awaiting green CI, then merge)
next: `gh pr checks 4`; if green `gh pr merge 4 --merge`, else re-run: `gh run rerun <id> --failed`
---

# Checkpoint (2026-12-27)

**Status:** IN PROGRESS. PR #4 awaiting CI.

## State

- `main` has PRs #1 (feat/mcp) and #3 (macOS fixes). PR #4 `feat/golden-gate` (06-TC-11 gate in
  `validate-pack`, plus a `Feed::drain` fix for a CI flake) is open; merge it when CI is green.
  never `git add` it. No pull requests. No background processes started by this session.
- Full gate `scripts/verify.sh`: **101/101 PASS** (run locally, 2026-12-25; the build box was unreachable).
- Built this session, all pushed: ADR 0008 follow-ups; bypass reason kept in
  `<home>/bypass-reasons.jsonl` (0600, 500 chars, 1 MiB cap, never sent); lineage pruning
  (90 days default, `lineage.retention_days` in the local config only, org/repo layers refuse
  it; `Feed::start(home, retention_days)`); lineage export schema `mcli.lineage.export/v1`
  (`schema`, `found`, `graph`, `gaps`, `note`; old `api_version`/`provenance` keys gone).
- Tests added: `tests/system/bypass_log.rs`, `tests/integration/lineage_prune.rs`, a case in
  `tests/unit/config_merge.rs`.

## Plan 24, lifecycle verbs (PR #2, `feat/verbs`)

- All eight tasks are built: `check`, `explain`, `remediate`, `commit`, `push`, `scan`, `test`,
  `report`. Gaps are in plan 24's "As built" section. The ones that matter: `scan` does not skip
  binary files, list the rules that ran or name missing providers; `test` takes no runner from the
  config layers and records nothing; `report` only counts and its `--since` does not narrow the
  event totals.
- Not reviewed by the owner: only Claude Code is detected as an assistant; `push` takes configured
  remotes and local branches only; `test` runs every toolchain a fixed table detects, and a
  `package.json` test script counts as one.
- Open question: `mcli check --only <area>` is not offered, because rules name no area. Add areas
  to the pack contract, or drop the flag from plan 24?

## Next step

Wait for the owner's request. Nothing approves a further commit, push or PR: each push so far
was approved one at a time.

## Authorizations

None outstanding. All earlier commit/push approvals are used up.

## Dead ends and traps

- The build box refuses SSH intermittently (plain `ssh` and `ssh -6` have each failed on
  different days); on failure run the gate locally with `umask 022` and
  `CARGO_TARGET_DIR=/datanapps/cargo-target/mydevcli-ret`, never `/tmp`.
- `config_*` tests fail under umask 002 or a world-writable temp dir.
- Repo is public: no build-box name or local paths in files.

## Open limits

CI: `verify` passes on Linux and macOS (PR #3). The system file walk starts at `/private` on macOS,
where `/etc` is a link. Linux timing tests (`telemetry_latency`, `lineage_unavailable` (fixed in PR #4: `Feed::drain` now waits up to 20 s; the daemon uses `drain_briefly`),
`mcp_upstream_faults`) flaked on loaded runners; a re-run passed.

Daemon socket and `org-state.json` are user-owned; a duplicate required pattern id makes
injection ambiguous; the MCP rule view has no org layer; built-in check ids are overridable by
a user pack; no signed end-to-end test; org system file checks are tested on Linux and macOS only. Cleanups: `SystemOrg::check(bytes)`,
`SyncOptions.required`. Leftover build outputs under `cargo-target/mydevcli-*` can be deleted.

## Waiting on owner

1. Nothing. GSD onboarding was declined by the owner (2026-12-23); `plans/` stays the contract.

Decided 2026-12-19 and built: tighten-only config kept; bypass reason kept locally; retention
90 days; own export schema.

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
