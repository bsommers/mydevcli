# Checkpoint (2026-12-13 ~21:00, claude-ultra session)

**A claude-pro session (6ce51343) was set to auto-resume at 9:30pm. If you are it: stop, do not edit
this repo or redo this work.**

## State

- Branch `main` at `05a734b` (pushed). Everything since is **uncommitted** (about 134 paths, all
  intended): owner decisions, plan 25, plan 14 part A, plan 04, plan 05, macOS CI fix, client
  connect retry, quiet `git init` fix, docs sync.
- Baseline: `scripts/verify.sh` 33/33, `scripts/examples.sh` ok. Release `hook_latency` and
  `cargo deny` ok (before the last small changes). Linux only; build with
  `CARGO_TARGET_DIR` set off the repo disk.
- No agents or daemons running. The remote build box was unreachable; all runs were local.
- CI for `05a734b` failed on macOS only (`agent_socket`: likely fd limit 256, reproduced on Linux;
  `agent_lifecycle`: guess, full accept queue). Fixes are unverified on macOS.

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

## Waiting on owner

- Commit and push: approved 2026-12-13 ("yes, commit and push, then watch CI").
- Choices to confirm: no `mcli` confirmation prompt on commit/push; signed-policy override is not a
  loosening; daemon down means warn (`standard`) or block (`critical`); writes outside the Claude
  Code project are refused (may be noisy); two new licences in `deny.toml` (ISC,
  CDLA-Permissive-2.0); telemetry key is a 0600 file (no keychain), so `telemetry` reports degraded.

## Not done

- BFO/CCO/PROV-O imports (14-TC-12); 14-TC-10 passes vacuously until a release tag exists.
- No rules yet (plans 06, 07), so every checked request is allowed. No live Claude Code test;
  bootstrap never run on the real HOME. Only `hook.evaluated` events are emitted.

## Next

1. On owner approval: commit, push, then `gh run watch` and check the macOS job.
2. Then plans 06 and 07 (rules and signed policy), and 13 (lineage).
