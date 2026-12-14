# 04: Shims, bootstrap, doctor

**Depends:** 03 · **Class:** core · **Interfaces:** IF-06 (client)

## Goal
One command wires git and an AI assistant to the agent, and one command removes it cleanly.
Shims contain no policy.

## Contracts
```
mcli hook <git:pre-commit|git:pre-push|ai:<harness>:pre|ai:<harness>:post>
mcli bootstrap [--dry-run] [--surface git,claude-code,...]
mcli uninstall [--dry-run]
mcli doctor [--json]
```
```rust
pub trait AssistantAdapter {           // one per assistant; translates its native format
    fn parse(&self, stdin: &[u8]) -> Result<HookEvalRequest, AdapterError>;
    fn render(&self, resp: &HookEvalResponse) -> AdapterOutput;  // stdout, stderr, exit code
}
```
State written by bootstrap: `~/.mcli/install.json` listing every file changed, its prior
content hash and a backup, and the previous `core.hooksPath`.

`~/.mcli/policy-fallback.json` (written by the daemon, read by the shim when the daemon is
unreachable): per workspace class, `warn` or `fail_closed`.

Daemon down: try to start it, wait up to 200 ms, retry once, then apply the fallback and say
so on stderr.

## Harness coverage
`docs/harness-support.md` holds the matrix, tiers and sources. Every harness sits behind
`AssistantAdapter`; git shims cover all of them as a floor. This phase ships git and Claude
Code. The rest follow in this order, one task each (answers O5):

| Order | Harness | Tier |
|---|---|---|
| 1 | Claude Code | native hook |
| 2 | Cursor | native hook |
| 3 | agy | native hook |
| 4 | opencode | plugin |
| 5 | pi | plugin |
| 6 | Codex CLI | native hook |
| 7 | GitHub Copilot | native hook |
| 8 | JetBrains Junie | native hook |
| 9 | Windsurf / Devin | native hook |
| 10 | Gemini CLI | native hook |

A harness with no blocking hook (JetBrains AI Assistant today) gets MCP registration only
(plan 09), and `doctor` says its actions are checked at git time, not at tool time.

A plugin-tier shim passes the native event to `mcli hook` and applies the answer; it holds no
policy.

**Shared conformance suite** (`tests/integration/adapter_conformance.rs`, fixtures in
`contracts/fixtures/harness/<name>/`): every adapter runs the same cases (allow, deny, patch,
MCP call, malformed input, daemon down) from recorded native payloads. A new adapter adds
fixtures and a registry entry, not new test logic.

Map each harness's before-MCP-call event to `PreToolUse` with a `tool_call` payload. A stop or
end-of-session event needs a new IF-06 trigger: add it as a contract change, test-first, with
the first adapter that has one. Re-verify each harness's events and format against its current
documentation before writing its adapter.

**A refusal is not an outage.** The daemon-down fallback applies only when the agent cannot be
reached or answers 503. A 400 or 413 (a path outside the workspace, an oversize body) means no
rule ran: the shim blocks, under the same classes that fail closed, and says why. A staged
symlink that points outside the repo is refused today; decide its handling before release.

## Constraints
G2 (includes shim process start), G3, G6, G8. Bootstrap merges into assistant settings and
never replaces the file. Verify each assistant's hook format against its current
documentation when writing the adapter.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 04-TC-01 | Repo has its own `.git/hooks/pre-commit` | ours runs, then theirs; either failure blocks | system |
| 04-TC-02 | Repo sets its own `core.hooksPath` (husky style), which overrides global | `doctor` reports it as uncovered, with the fix | system |
| 04-TC-03 | Global `core.hooksPath` already set | preserved and chained; restored on uninstall | system |
| 04-TC-04 | Every other git hook name present in a repo | still runs under our hooks dir | system |
| 04-TC-05 | Bootstrap twice; interrupted halfway | idempotent; re-run completes; uninstall restores bytes | torture |
| 04-TC-06 | Assistant settings file invalid or hand-edited | left untouched, clear error | integration |
| 04-TC-07 | Daemon down, both fallback classes | exit 0 with warning / exit 1 with reason | integration |
| 04-TC-08 | Adapter fed truncated, huge or non-JSON stdin | fallback result, never a crash | security |
| 04-TC-09 | Filenames with spaces, newlines, unicode; partially staged file | staged blob is checked, not the worktree | system |
| 04-TC-10 | 1,000 warm invocations | p95 under 10 ms | perf |
| 04-TC-11 | Shared conformance cases against every registered adapter | same decision; native output per fixture | integration |

## Tasks
1. **Shim client** (`src/mcli-cli/src/hook.rs`): no async runtime in this path; TC-07, 09, 10.
2. **Git installer and chaining** (`install/git.rs`): TC-01..04.
3. **Assistant adapter, Claude Code first** (`adapters/claude_code.rs`) and the
   conformance suite: TC-06, 08, 11.
4. **`bootstrap`, `uninstall`, `install.json`** (`install/mod.rs`): TC-05.
5. **`doctor`**: checks socket, versions, each surface, and uncovered repos; every failure
   line ends with the command that fixes it.
6. **Remaining adapters**, in the order under Harness coverage, each passing TC-05, 06, 08 and
   11. They do not gate this phase's Done when.

All tests use a temporary `HOME` and `GIT_CONFIG_GLOBAL`; none may touch the real ones.
Verify: `scripts/verify.sh --tier integration,system,security,perf`.

## Threats
| Risk | Mitigation |
|---|---|
| `git commit --no-verify` or an assistant with hooks disabled | documented: shims are guardrails, not a security boundary; CI must run the same rules |
| Bootstrap damages user configuration | backups, `--dry-run`, byte-exact uninstall |

## Done when
On a clean account: bootstrap, commit in a repo with existing hooks, see the request in the agent's log,
uninstall, and the configuration is byte-identical to before.
