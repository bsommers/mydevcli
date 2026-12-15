# Running

[← Documentation](README.md) · setup: [GETTING_STARTED.md](GETTING_STARTED.md)

No authentication or backend service is needed for anything built so far. Verified on Linux,
not on macOS.

## Commands and flags

| Program | Command | Flags |
|---|---|---|
| `mcli` | `paths` | `--json`; global `--help`, `--version` |
| `mcli` | `agent start` | `--foreground`, `--json` |
| `mcli` | `agent stop`, `agent status` | `--json` |
| `mcli` | `bootstrap` | `--dry-run`, `--surface git\|claude-code` (default: git and each assistant present), `--json` |
| `mcli` | `pattern inject <id>` | `--param name=value`, `--target-dir`, `--dry-run`, `--force`, `--json` |
| `mcli` | `mcp serve` | `--admin`, `--home`; stdio only, see below |
| `mcli` | `uninstall` | `--dry-run`, `--json` |
| `mcli` | `doctor`, `stats`, `telemetry off` | `--json` |
| `mcli` | `telemetry show` | `--last` (20), `--json` |
| `mcli` | `telemetry tail` | `--json` |
| `mcli` | `hook <event>` | run by the installed hooks; `--home` |
| `mcli-conformance` | `validate-pack <dir>`, `validate-plugin <file>`, `validate-telemetry <file>` | `--json` |
| `mcli-mock` | `mediator`, `registry`, `mcp-forge` | `--listen` (`127.0.0.1:0`), `--fault normal\|delay\|error\|malformed`, `--delay-ms` (2000) |

## Agent daemon

`mcli agent start` runs it in the background, logging to `<mcli home>/run/agent.log`, and
succeeds if it is already running; `--foreground` keeps it in the terminal. `mcli agent status`
exits 3 with a hint when it is not running.

It listens only on `<mcli home>/run/mcli.sock` (mode 0600), for the same user, and serves
`POST /v1/hooks/evaluate` and `GET /v1/system/plumbing`, among others (`contracts/openapi/`). No rules exist yet, so every valid
request gets `allow`.

## Hooks

`mcli bootstrap` sets a global `core.hooksPath` (chaining to the hooks you had) and adds
`PreToolUse` and `PostToolUse` hooks to Claude Code's `settings.json`. Git checks on commit,
merge commit and push. A hook starts the agent if needed; if it still cannot get an answer, it
warns or blocks according to `<mcli home>/policy-fallback.json` (default: warn). Only Claude Code
and git are wired, and Claude Code has not been tested live. `--no-verify`, `disableAllHooks` or
a repository's own `core.hooksPath` get round them ([plan 04](../plans/04-shims-bootstrap.md)).

## MCP server

`mcli mcp serve` speaks MCP on stdin and stdout. `mcli bootstrap` registers it as the user-scope
server `mcli` in Claude Code's `.claude.json` (a server of yours with that name is kept), and
`mcli uninstall` removes it. It offers `list_patterns`, `inject_pattern` and `explain_finding`,
and writes only inside the repository it was started in or a root the client declares, never over
a file that differs.

Every injection, from MCP, the API or `mcli pattern inject` (with or without `--force`), is
checked like an assistant's own file writes: if any file is not allowed, nothing is written.
Parameter values must match the pattern's declared regular expression, else only letters, digits,
`_`, `.` and `-` (up to 64). Nothing is written into assistant, CI or editor configuration such
as `.claude`, `.github` or `.vscode`, or to `CLAUDE.md`, `CLAUDE.local.md`,
`AGENTS.md` or `GEMINI.md`
([list](../plans/09-mcp.md#as-built)). `--admin` adds `mcli_admin_config_explain` and `mcli_admin_config_set`,
which can only make a rule stricter; add it to the registered arguments yourself (bootstrap then
treats the entry as yours). Upstream (proxied) servers are built but none can be configured yet.
There is no HTTP transport ([plan 09](../plans/09-mcp.md)).

## Telemetry

Each hook evaluation is recorded in an encrypted local queue, without code, prompts or paths.
Nothing is sent unless `<mcli home>/telemetry/config.json` says so:

```json
{"export": true, "endpoint": "https://collector.example", "flush_secs": [30, 60]}
```

`OTEL_*` variables are ignored; plain `http` is accepted for loopback only. `mcli telemetry show`
prints the events, `mcli telemetry off` stops sending. The key is a 0600 file (no OS keychain
yet), so the `telemetry` health component reports `degraded`.

## Environment

| Variable | Effect | Default |
|---|---|---|
| `MCLI_HOME` | state directory, absolute path | `$HOME/.mcli` |
| `MCLI_LOG` | `mcli` log filter on stderr, e.g. `debug` | `warn` |
| `CLAUDE_CONFIG_DIR` | where `bootstrap` finds Claude Code `settings.json` and `.claude.json` | `$HOME/.claude`, `$HOME/.claude.json` |

## Exit codes

| Code | `mcli` | `mcli-conformance` | `mcli-mock` |
|---|---|---|---|
| 0 | success | conforms | |
| 1 | operation failed | has findings | server stopped |
| 2 | usage error | could not check, or usage | refused address, bind or usage error |
| 3 | agent unavailable | | |

`mcli hook` exits 0 to allow. A block exits 1 from git hooks and 2 from Claude Code hooks;
a failure of the shim itself exits 2.
