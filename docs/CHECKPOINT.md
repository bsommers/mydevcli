# Checkpoint (2026-12-14)

## State

- Current branch `feat/mcp`, cut from `feat/config-reload` (`e61e7de`, pushed). It holds plan 09
  (MCP), built, committed and pushed (owner: "commit and push it").
- Stack: `main` (`1d55386`) <- `feat/packs-engine-ontology` <- `feat/lineage` <-
  `feat/config-reload` <- `feat/mcp`. No pull requests.
- Full gate `scripts/verify.sh` on this tree: **83/83 PASS**. One earlier run under heavy load
  failed `integration:packs_cli` with "evaluator `treesitter` is unavailable" (most likely the
  50 ms deadline in a debug build); 60 reruns and the next gate passed.
- `.claude/` stays untracked; never `git add` it.
- No agents or background jobs running.

## Session request (verbatim)

"resume from checkpoint", then "commit and push it"

## Next step

No next task chosen. After plan 09, the critical path in `plans/README.md` ends;
remaining core plans are 10, 24 and 25. Plan 09 code has had no independent security review.

## Waiting on owner

1. Further commits and pushes: approvals cover only work already pushed.
2. How signed org config is distributed. Without it no upstream MCP server is approved, so the
   proxy runs only in tests; there is also no keychain adapter for tokens.
3. Plan 08 text let a local file loosen non-security rules. Built tighten-only instead (G3 and the
   IF-06 contract). Confirm, or ask for the looser form.
4. The bypass reason is required but neither recorded nor sent (G5). Should it be kept locally?
5. Lineage retention: nothing calls `prune`. Suggested: 90 days, `lineage.retention_days`.
6. Lineage export has the shape of the envelope's `provenance` member. Suggested: own schema.
7. GSD onboarding: answered "recommend no, `plans/` is the contract"; no reply.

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
