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
`POST /v1/hooks/evaluate` and `GET /v1/system/plumbing`. No rules exist yet, so every valid
request gets `allow`.

## Hooks

`mcli bootstrap` sets a global `core.hooksPath` (chaining to the hooks you had) and adds
`PreToolUse` and `PostToolUse` hooks to Claude Code's `settings.json`. Git checks on commit,
merge commit and push. A hook starts the agent if needed; if it still cannot get an answer, it
warns or blocks according to `<mcli home>/policy-fallback.json` (default: warn). Only Claude Code
and git are wired, and Claude Code has not been tested live. `--no-verify`, `disableAllHooks` or
a repository's own `core.hooksPath` get round them ([plan 04](../plans/04-shims-bootstrap.md)).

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
| `CLAUDE_CONFIG_DIR` | where `bootstrap` finds Claude Code settings | `$HOME/.claude` |

## Exit codes

| Code | `mcli` | `mcli-conformance` | `mcli-mock` |
|---|---|---|---|
| 0 | success | conforms | |
| 1 | operation failed | has findings | server stopped |
| 2 | usage error | could not check, or usage | refused address, bind or usage error |
| 3 | agent unavailable | | |

`mcli hook` exits 0 to allow. A block exits 1 from git hooks and 2 from Claude Code hooks;
a failure of the shim itself exits 2.
