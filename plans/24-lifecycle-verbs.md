# 24: Lifecycle verbs

**Depends:** 04, 05, 06, 07 · **Class:** core · **Interfaces:** IF-06 (client)

## Goal
Developers, engineers, architects, enterprise architects and security engineers reach `mcli`
through one short set of verbs that follow their lifecycles (founding principle 3). Each verb
is a way into an engine another plan builds; this plan adds no second engine. A person or an
AI assistant may run any verb, including `commit` and `push`.

## Verbs

Nine lifecycle verbs. **None is built today** (only `paths` and `agent` exist, and they are not
lifecycle verbs). `bootstrap` is specified and built in plan 04; this plan owns the other eight.
The count is fixed: adding a verb is a change to this plan.

| Verb | Main personas | What it does | Engine (plan) | Status | Concept area |
|---|---|---|---|---|---|
| `bootstrap` | developer, engineer | connects git and assistants to the agent | 04 | planned | workspace setup |
| `check` | all | verdict on the change about to land: staged, or a given diff range | 06, 07; architecture rules 11, 12 | planned | policy compliance |
| `scan` | security, architect, EA | findings over the whole workspace or a path | 06, 07; drift 12; technology choice 11 | planned | weakness and conformance |
| `remediate` | developer, engineer, security | applies the safe patches for current findings to the worktree | 06 (`patch apply`), 09 (patterns) | planned | remediation |
| `test` | developer, engineer | runs the repo's tests and records the result | 24 (runner), 13 (record) | planned | verification |
| `commit` | developer, engineer | `check`, then `git commit` of what is already staged | 24 (git port), 04 (hooks) | planned | change |
| `push` | developer, engineer | `check` of the outgoing commits, then `git push` | 24 (git port), 04 (hooks) | planned | change publication |
| `report` | security, architect, EA | a readable account of findings, decisions and provenance | 05, 13; 10, 11, 12 if present | planned | evidence |
| `explain` | all | why a rule or finding applies, in domain words, with its source | 06, 07, 14 if present | planned | explanation |

Dependency and vulnerability findings and waivers come from [plan 25](25-policy-as-code.md):
`check` (and so `commit` and `push`) and `scan` report them, `explain` names the policy and any
waiver, and `report` lists both. Until plan 25 lands these verbs run without them.

Concept areas are plain words until `docs/adr/0007-ontology-grounding.md` maps each to its
concepts (G14).

Existing commands keep their jobs and are not wrapped in new names:

| Need | Command (plan) |
|---|---|
| Is my setup healthy, remove it | `doctor`, `uninstall` (04) |
| Get, pin and publish rules | `sync`, `lock`, `pack build\|sign\|verify`, `init --stack` (07) |
| Settings | `config` (08) |
| Add an approved pattern | `pattern inject` (09) |
| What exists and is approved | `catalog` (10) |
| Where did this come from | `lineage` (13) |
| Raw counters and exported data | `stats`, `telemetry` (05) |
| One patch by id | `patch apply <id>` (06), the step `remediate` repeats |

## Contracts
```
mcli check     [PATH...] [--range <a>..<b>] [--only <area>] [--strict] [--json]
mcli scan      [PATH...] [--only <area>] [--strict] [--json]
mcli remediate [<finding-id>...] [--dry-run] [--json]
mcli test      [--dry-run] [--json] [-- <runner args>]
mcli commit    [-m <msg> | -F <file>] [--dry-run] [--json]
mcli push      [<remote> [<branch>]] [--dry-run] [--json]
mcli report    [--kind summary|findings|provenance|architecture] [--since <age>] [--json]
mcli explain   <rule-id|finding-id> [--json]
```

### Flags
- `--json` on every verb (G12).
- `--dry-run` on every verb that changes something (`bootstrap`, `remediate`, `test`, `commit`,
  `push`): it shows what would happen, writes nothing in the repo, runs no test and no
  git command that writes, and exits as the real run's checks would. Read-only verbs do not
  accept it (usage error).
- `--only` takes a plain area name (for example `security`, `architecture`). `--strict` makes
  any `degraded` entry fail, for CI.

### Exit codes
Those of `mcli_cli::exit`; no new values.

| Code | Meaning for a verb |
|---|---|
| 0 `OK` | done; nothing blocks. `warn` findings and `degraded` entries are printed |
| 1 `FAILED` | blocking findings, a failed test run, a refused or failed git step, a `fail_closed` fallback, or `--strict` with `degraded` |
| 2 `USAGE` | bad arguments |
| 3 `UNAVAILABLE` | the verb needs the agent, it cannot be reached and no fallback applies |

A git or test runner's own exit code is reported in the output, not passed through.

### JSON
One envelope in `contracts/`, versioned (G10):
`{schema, verb, outcome: pass|blocked|error, dry_run, findings[], actions[], degraded[]}`.
It is printed on stdout for exit 0 and 1 alike.

### Thin adapters
Each verb parses arguments, calls one use case in `mcli-domain`, and renders the result
(ADR 0005). No policy, combining or ordering lives in `src/mcli-cli`. New ports, each with a
real adapter and a test fake: `Vcs` (status, staged content, commit, push) and
`TestRunner`. `mcli-domain` spawns no process. Verdicts come through the same path as
the shim, including the daemon-down behaviour of plan 04, so a verb and a hook agree (G7).
MCP and IDE frontends call the same use cases; every verb is open to an assistant.

### `check`, `scan`, `remediate`
`check` reads staged blobs, not the worktree, so it matches `pre-commit`. `scan` is not on a
hook deadline, but each file still has one; skipped files appear in `degraded` (G6).
`remediate` writes a patch only when its `base_sha256` matches the file and the plan 06 checks
pass; otherwise it reports the finding unpatched. It never stages, commits or changes the index
(G8). A file fixed after staging needs the user to stage it again.

### `test`
The runner comes from a fixed table of detected toolchains (`cargo test`, `go test ./...`,
`pytest`, the `package.json` test script), or from the `Org` or `Local` config layer. A repo
file or a pack can never supply a command. The command is printed before it runs. Running tests
runs repo code, exactly as typing the command would.

### `commit` and `push`
A person or an AI assistant may run them. Neither needs a terminal or a prompt of `mcli`'s own;
an assistant still works under its harness's permission prompts.

1. No git hook, shim or daemon calls them on its own (G8).
2. They show what will be committed or pushed.
3. `commit` commits the index as it is: no `git add`, `-a` or `--amend`. `push` sends the named
   or configured branch: no force, delete, mirror or tag options.
4. Neither passes extra arguments to git, sets `core.hooksPath` or uses `--no-verify`. All
   hooks run. The verb's own `check` is in addition to them, never instead of them.
5. Anything these verbs cannot express is done with git directly.
6. PROV-O records which agent ran the verb and on whose behalf (`prov:actedOnBehalfOf`).

`MCLI_BYPASS_REASON` behaves in the verb's `check` as in the hook (plan 08).

### `report`
Local only; it sends nothing. It labels each source that is missing or stale, and states that
it records observed actions and is not proof of compliance. `--json` output carries `repo_id`
and keyed hashes, not paths or identities (G5).

### Packs and plugins
Packs and plugins **add behaviour to verbs, never verbs**:

| A pack or plugin adds | It shows up in |
|---|---|
| rules, each naming its area and concepts | `check`, `scan`, hooks; selected by `--only` |
| remediation patterns | `remediate`, `pattern inject` |
| rule wording and sources | `explain` |
| capabilities and providers (plan 10, 11) | `scan`, `report`, `catalog` |

None can add a top-level command, a subcommand, a shell command or a test runner. New rule
fields (area, concepts) are a contract change under G10.

## Constraints
G3, G5, G6, G7, G8, G9, G12, G13, G14, G15. Each run that reads policy or changes something
records a PROV-O activity with the agent that acted and on whose behalf; a dry run records
that it was one. Verbs work with every optional plan absent.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 24-TC-01 | Every verb: `--help`, `--json`, bad flag, `--dry-run` on a read-only verb | documented flags and exit codes | system |
| 24-TC-02 | Same staged content through `check` and `pre-commit` | same decision and patch bytes | system |
| 24-TC-03 | Blocking finding with `--json` | exit 1, valid envelope on stdout | integration |
| 24-TC-04 | Every `--dry-run` | worktree, index, refs and remote byte-identical | integration |
| 24-TC-05 | `commit`/`push` run by a person and by an assistant without a terminal | same result and hooks; PROV names the agent and on whose behalf | security |
| 24-TC-06 | `commit` with unstaged and untracked files; rejecting `pre-commit` hook | only the index committed; hook blocks; nothing changed | system |
| 24-TC-07 | Git arguments captured over all verb inputs, including a branch named like an option | no forbidden option; refused or literal | security |
| 24-TC-08 | `remediate` on a partially staged or since-edited file; interrupted | unpatched and reported; no half-written file; index untouched | torture |
| 24-TC-09 | Repo file or pack supplies a test command or a verb | ignored and reported | security |
| 24-TC-10 | Agent down, both fallback classes; `--strict` with `degraded` | exit 0 with `degraded` / exit 1 | integration |
| 24-TC-11 | Optional providers absent | `report` and `scan` succeed and name what is missing | smoke |
| 24-TC-12 | `scan` over a large tree with binary and 10 MiB files | bounded memory; skips listed | torture |
| 24-TC-13 | `report --json` on canary paths and identities | none appear | security |

## Tasks
In delivery order. `bootstrap` ships with plan 04, before any of these.
1. **Frame:** commands return output and an exit code together (today a failure drops stdout),
   the envelope schema, the shared flags: TC-01, 03.
2. **`check`** (after 06): TC-02, 10.
3. **`explain`** (after 06).
4. **`remediate`** (after 06 task 3): TC-04, 08.
5. **`commit`, `push`** (after 04): `Vcs` port, acting-agent record: TC-05..07.
6. **`scan`** (after 07): TC-12.
7. **`test`**: TC-09.
8. **`report`** (after 05; gains lineage from 13 and providers from 10-12 as they land):
   TC-11, 13.

New test files go in `tests/<tier>/` with a `[[test]]` entry.
Verify: `scripts/verify.sh --tier integration,system,security,torture,smoke`.

## Threats
| Risk | Mitigation |
|---|---|
| An assistant commits or pushes something unwanted | `check` and all repo hooks run; no force or `--no-verify`; harness permission prompts; PROV names the agent |
| `check` then `commit` sees a changed index | git hooks evaluate again at commit time |
| `test` run in an untrusted clone executes its code | command printed first; no commands from repo files or packs; documented |
| A clean `scan` read as "secure" | output lists the rules and areas that ran and what was skipped |
| Verb list grows with each feature | fixed count; packs cannot add verbs |

## Done when
In a clean repo a person can bootstrap, check, remediate, test, commit, push and report; a
verb and its hook give the same verdict; an assistant can run every verb; no shim or hook
commits or pushes on its own; every dry run leaves no trace in the repo.

## As built

Tasks 1 (for `check`, `explain`, `remediate`, `commit`, `push`, `scan`, `test` and `report`), 2, 3, 4, 5, 6, 7 and 8.

- `mcli check [PATH...] [--range <a>..<b>] [--strict] [--json]`. The use case and its `Vcs` and
  `Judge` ports are in `mcli-domain::verbs`; `Judge` is the hook's own evaluation, so the two
  agree, including with the agent down. The request names its surface `cli`.
- `mcli commit [-m <msg> | -F <file>] [--dry-run] [--json]` judges what is staged, then runs
  `git commit` where the command was run. Without `-m` or `-F` git opens its editor; with
  `--json` or no terminal that is a usage error. Nothing staged is an error unless a merge is
  in progress.
- `mcli push [<remote> [<branch>]] [--dry-run] [--json]` takes a configured remote and a local
  branch only, judges every blob the remote is not known to hold, then pushes
  `refs/heads/<branch>` to the same name, with no tags or submodules. The default remote is
  where git would push the branch, else `origin`.
- Both list what they commit or push (the first 100 commits). Anything but allow stops before
  git writes, and every git hook still runs. With a message, git's output goes to stderr.
- A verb run inside Claude Code (`CLAUDECODE`) names that surface and session in its
  request, so the agent's PROV-O record names the session acting for the developer.
- The envelope is `contracts/schemas/verb-result.schema.json` (`mcli.verb.v1`). It has an
  optional `error` text for `outcome: error`. A patch is an action `patch-offered`.
- `--range` is judged as `pre-push` judges: every blob the range would publish.
- Errors, never a pass: not in a worktree, a revision that names no commit, a path outside
  the worktree, or paths under which nothing changed.
- `mcli explain <rule-id> [--json]`: the rule as the agent enforces it here (`GET /v1/rules`),
  with severity, mode, hooks, fallback, the layer that set each value, concept labels, the pack
  or "built into mcli", the pack's `reference`, its remediation and pattern. The envelope gains
  an optional `explanation`. An unknown rule exits 1; no agent exits 3.
- `mcli remediate [--dry-run] [--json]`: patches what is staged, judged as `check` judges it,
  one file at a time, through the `Worktree` port and the plan 06 patcher. Actions are
  `patched`, `would-patch` and `unpatched`; a dry run prints the diffs (not with `--json`).
  It passes only if every blocking finding is in a file that was patched and has findings of
  one rule, since a patch does not say what it fixes.
- `mcli scan [PATH...] [--strict] [--json]`: every file the index tracks (`Listing` port),
  judged as `pre-commit` judges, in batches of at most 200 files or 16 MiB so memory stays
  bounded. Skipped, and named in `degraded` (the first 50, then a count): files over 2 MiB (the
  engine's limit, over which it refuses a whole request), symbolic links, submodules and paths
  the contract cannot carry. Binary files are sent; the engine reads them lossily. A scan with
  nothing under the given paths is an error. TC-12 is `tests/torture/scan_large_tree.rs`.
- `mcli test [--dry-run] [--json] [-- <runner args>]`: runs every toolchain a fixed table
  detects in the worktree's top directory (`Cargo.toml`: `cargo test`; `go.mod`: `go test
  ./...`; `pytest.ini`, `conftest.py` or `pyproject.toml`: `pytest`; a `package.json` with a
  `test` script: `npm test`), each as a program and arguments, never a shell line. The command
  is printed to stderr first and the runner's output follows it there, so `--json` stays
  clean. Actions are `passed`, `failed` (with the runner's exit code) and `would-run`; a failed
  run is `blocked` and exits 1. Nothing detected is an error. Arguments after `--` go to the
  one runner, and are refused when the table finds several. No repository file or pack can add
  a row or a command (TC-09 is `tests/security/test_verb.rs`).
- `mcli report [--kind summary|findings|provenance|architecture] [--since <age>] [--json]`:
  local only, and it succeeds with every source absent. It reads the event store's counters
  and the lineage store (activities by outcome, and the rules that recorded activities used),
  and says in `degraded` what is missing, partial or unreadable: no events, no lineage store,
  events dropped, records that never reached the store, records pruned within the window,
  and the architecture providers (plans 10 to 12, not built). The result is the verb
  envelope: each fact is an action (`repo`, `telemetry`, `decisions`, `modes`, `activities`,
  `outcomes`, `rule`, `note`), and the `note` says it records observed actions and is not
  proof of compliance. `repo` is a keyed hash of the worktree root, as events carry. No path,
  identity or commit id appears in either output (TC-13). `--since` takes `30m`, `24h` or
  `7d` and filters the lineage counts only. TC-11 is `tests/smoke/report_cli.rs`, TC-13
  `tests/security/report_canaries.rs`.

Gaps:

- `report` counts; it lists no individual finding, since findings are not stored. Event
  totals are not by time, so `--since` does not narrow them and the report says so. There is
  no `repo_id` before the machine has recorded an event. `scan` does not name missing
  providers, which TC-11 asks of it too.

- `test` has no runner from the `Org` or `Local` config layer, since the config schema has no
  key for one. It records nothing (no `verb.ran` event, no lineage entry), so plan 13 cannot
  yet say a test ran. It runs the runner with the caller's whole environment.

- `scan` reads the index, so untracked files and unstaged edits are not scanned. It has no
  `--only`, and does not yet list which rules and areas ran (the threat table asks for it).
  It offers no patch: batches mix files.

- `remediate` takes no finding ids (findings have none) and patches only what a verdict
  carries: enforced rules, one patch per file per run. Stage and run it again for more.
- `explain` takes a rule id only: findings have no id of their own. Policies and waivers wait
  for plan 25. The MCP `explain_finding` tool still reads the packs itself, without the
  organisation layer.
- `--only` is not offered: no rule or finding names an area yet (a pack contract change, G10).
- PROV-O comes from the agent's record of the evaluation. The acting agent is self-declared
  by the environment; only Claude Code is detected. There is no activity of its own for a
  commit, push or remediation, and a dry run is not marked as one. Nothing is recorded when
  the agent is down.
- `push` asks no server what it holds: it goes by the remote-tracking refs, which may be
  stale or, with a separate `pushurl`, describe another repository. An installed `pre-push`
  hook judges again with what the server says.
- The other verbs are not built.
