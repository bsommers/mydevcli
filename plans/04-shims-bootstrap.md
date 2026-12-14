# 04: Shims, bootstrap, doctor

**Depends:** 03 · **Class:** core · **Interfaces:** IF-06 (client)

## Goal
One command wires git and an AI assistant to the agent, and one command removes it cleanly.
Shims contain no policy.

## Contracts
```
mcli hook <git:pre-commit|git:pre-push|ai:claude-code:pre|ai:claude-code:post>
mcli bootstrap [--dry-run] [--surface git,claude-code]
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

## Later surfaces
After Claude Code: Cursor, Gemini CLI and Windsurf, one adapter each (O5 sets the order). Map each
assistant's before-MCP-call event to `PreToolUse` with a `tool_call` payload. A stop or
end-of-session event needs a new IF-06 trigger: add it as a contract change, test-first, with the
first adapter that has one. Verify each assistant offers these events before writing its adapter.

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

## Tasks
1. **Shim client** (`src/mcli-cli/src/hook.rs`): no async runtime in this path; TC-07, 09, 10.
2. **Git installer and chaining** (`install/git.rs`): TC-01..04.
3. **Assistant adapter, Claude Code first** (`adapters/claude_code.rs`): TC-06, 08.
4. **`bootstrap`, `uninstall`, `install.json`** (`install/mod.rs`): TC-05.
5. **`doctor`**: checks socket, versions, each surface, and uncovered repos; every failure
   line ends with the command that fixes it.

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
