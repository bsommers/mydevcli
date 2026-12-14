# Checkpoint (handoff to another agent, 2026-12-13)

## State

- Branch `feat/lineage` at `f4637f2`, pushed. It holds plan 13 (lineage), built and wired.
- It is stacked on `feat/packs-engine-ontology` (`20f15b8`, pushed). `main` is `1d55386`.
- No pull requests. Merge or open the packs branch first, or stack the two PRs.
- Full gate `scripts/verify.sh`: **63/63 PASS** on the committed code.
- This checkpoint is committed and pushed on top of `f4637f2`. `.claude/` stays untracked; never `git add` it.
- No agents or background jobs running.
- `.claude/worktrees/agent-a6a09af1fe306486d` and `agent-a889e3a4bef12ab8b` are redundant copies of
  work now committed; not removed.

## Waiting on owner

Nothing is in progress; no next task has been chosen.

1. Lineage retention: nothing calls `prune`, so the store only grows. Suggested: 90 days,
   `lineage.retention_days`.
2. Lineage export has the shape of the envelope's `provenance` member. Suggested: keep it and give it
   its own schema.
3. GSD onboarding (asked "should we onboard this to GSD for tracking and build?"): answered
   "recommend no, `plans/` is the contract"; no reply.

Commit and push approvals given so far covered only the work already pushed. Ask again.

## Where to look

- `plans/README.md` for plan status; each plan's "As built" section lists its gaps (13 is the latest).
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

- Not wired: per-workspace targeting, approved MCP server list (no org config yet), shadow hits not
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
