# Checkpoint (2026-12-19, plan 24 tasks 1-8 built; pull requests #1 and #2 open)

## State

- Branch `feat/verbs`, cut from `feat/mcp` at `af5f97b`, pushed to origin on 2026-12-19.
- Open pull requests, neither merged: #1 `feat/mcp` into `main` (nine commits, 242 files), and
  #2 `feat/verbs` into `feat/mcp` (nine commits, stacked on #1; GitHub retargets it to `main` when
  #1 merges). Their descriptions list the open decisions and gaps.
- Plan 24 is in nine commits (plus a checkpoint refresh, `6b9d9d1`), newest first: `report` (`4f1a91f`), `test` (`4da6c91`), a
  README and checkpoint commit, `scan`, `commit` and `push`, `remediate`, `explain`, `check`.
  Another session in this worktree wrote `scan` and its 24-TC-12 test; it is its own commit.
- All eight tasks are built. Full gate `scripts/verify.sh`: 108/108 PASS on 2026-12-19, run on
  the tree of `4f1a91f`.
- Gaps are in plan 24's "As built" section. The ones that matter: `scan` does not skip binary
  files, does not list the rules that ran and does not name missing providers; `test` takes no
  runner from the config layers and records nothing; `report` only counts (findings are not
  stored) and its `--since` does not narrow the event totals.
- Commits `cd516ac` and `37bd295` were built from saved trees and never gated alone.
- Several sessions can edit this worktree: look at `git status` before `git add -A`.
- `.claude/` stays untracked; never `git add` it.
- No background jobs running.

## Next step

The owner reviews and merges #1, then #2. Nothing was merged. A `/release` waits on those merges
and on the "Waiting on owner" answers below.

Task 5 and 7 designs were the agent's and the owner has not reviewed them: only Claude Code is
detected as an assistant; `push` takes configured remotes and local branches only; `test` runs
every toolchain a fixed table detects, and a `package.json` test script counts as one.

Baseline: `scripts/verify.sh --quick`.

## Authorizations

The owner said, verbatim: "yes, start plan 24 on a local branch" (asked as: the command frame and
`mcli check`, without pushing). Then: "commit it to feat/verbs", "yes, make those three commits
locally, no push", "split the scan files into their own local commit", and "yes, commit
those locally" (three times, for the README, `test` and `report`), then "open pull requests for
feat/mcp and feat/verbs". That one approved pushing `feat/verbs` and opening #1 and #2; used up.
Nothing approves a merge, a release or any further push.

## Dead ends and traps

- The build box sometimes refuses SSH after quick reconnects; retry later or build locally with
  `umask 022` and a target dir off `/tmp`.
- Leftover build outputs `cargo-target/mydevcli-fix{a,b}` (about 27 GB) can be deleted (offered,
  no reply).

## Open after the fixes

- Follow-up hardening items are in the agent's private memory notes, not here: public repo.
- `config_*` tests fail under umask 002 or a world-writable temp dir (also before these fixes).

## Waiting on owner

1. Review and merge of #1 and #2. Further commits and pushes need a new approval.
2. Signed org config: answered; see the end of `docs/adr/0008-signed-org-config.md`.
3. Plan 08 text let a local file loosen non-security rules. Built tighten-only instead (G3 and the
   IF-06 contract). Confirm, or ask for the looser form.
4. The bypass reason is required but neither recorded nor sent (G5). Should it be kept locally?
5. Lineage retention: nothing calls `prune`. Suggested: 90 days, `lineage.retention_days`.
6. Lineage export has the shape of the envelope's `provenance` member. Suggested: own schema.
7. GSD onboarding: answered "recommend no, `plans/` is the contract"; no reply.

8. `mcli check --only <area>` is not offered: rules name no area, so it needs a pack contract
   change. Add areas, or drop the flag from plan 24?

ADR 0008, decided while building and told to the owner, no reply: required packs must be signed
by a `packs` key in the system file and keep rule precedence; an optional bundle once accepted is
strict if removed; rootless containers (user namespaces) get the strict state.

Open limits (ADR 0008): daemon socket and `org-state.json` are user-owned (same-user process can
answer `/v1/org/mcp`, or delete record and cache to look never-synced); duplicate required
pattern id makes injection ambiguous; MCP rule view has no org layer; built-in check ids
overridable by a user pack; no signed end-to-end test; Linux only. Cleanups:
`SystemOrg::check(bytes)`, `SyncOptions.required`.

## Lessons from plan 08

- Never read untrusted YAML into a value tree: aliases expand it (`mcli_config::parse` uses
  bounded visitors). `mcli-packs` `detect_workspace` still does, off the daemon path.
- The contract's `wire_enum!` types turn unknown strings into a default; strict input needs its
  own enums.

## Where to look

- Verbs: `src/mcli-domain/src/{verbs,explain}.rs`, `src/mcli-cli/src/cmd/{check,explain,remediate}.rs`, `tests/system/verbs_cli.rs`.
- `plans/README.md` for plan status; each plan's "As built" section lists its gaps (24 is the latest).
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
