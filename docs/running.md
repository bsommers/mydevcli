# Running

[← Documentation](README.md) · setup: [GETTING_STARTED.md](GETTING_STARTED.md)

No authentication or backend service is needed for anything built so far.

## Commands and flags

| Program | Command | Flags |
|---|---|---|
| `mcli` | `paths` | `--json`; global `--help`, `--version` |
| `mcli` | `agent start` | `--foreground`, `--json` |
| `mcli` | `agent stop`, `agent status` | `--json` |
| `mcli-conformance` | `validate-pack <dir>`, `validate-plugin <file>`, `validate-telemetry <file>` | `--json` |
| `mcli-mock` | `mediator`, `registry`, `mcp-forge` | `--listen` (`127.0.0.1:0`), `--fault normal\|delay\|error\|malformed`, `--delay-ms` (2000) |

## Agent daemon

`mcli agent start` runs it in the background, logging to `<mcli home>/run/agent.log`, and
succeeds if it is already running; `--foreground` keeps it in the terminal. `mcli agent status`
exits 3 with a hint when it is not running.

It listens only on `<mcli home>/run/mcli.sock` (mode 0600), for the same user, and serves
`POST /v1/hooks/evaluate` and `GET /v1/system/plumbing`. No rules exist yet, so every valid
request gets `allow`. Nothing calls it automatically; hooks are
[plan 04](../plans/04-shims-bootstrap.md).

## Environment

| Variable | Effect | Default |
|---|---|---|
| `MCLI_HOME` | state directory, absolute path | `$HOME/.mcli` |
| `MCLI_LOG` | `mcli` log filter on stderr, e.g. `debug` | `warn` |

## Exit codes

| Code | `mcli` | `mcli-conformance` | `mcli-mock` |
|---|---|---|---|
| 0 | success | conforms | |
| 1 | operation failed | has findings | server stopped |
| 2 | usage error | could not check, or usage | refused address, bind or usage error |
| 3 | agent unavailable | | |
