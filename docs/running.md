# Running

[← Documentation](README.md) · setup: [GETTING_STARTED.md](GETTING_STARTED.md)

No authentication or backend service is needed for anything built so far.

## Commands and flags

| Program | Command | Flags |
|---|---|---|
| `mcli` | `paths` | `--json`; global `--help`, `--version` |
| `mcli-conformance` | `validate-pack <dir>`, `validate-plugin <file>`, `validate-telemetry <file>` | `--json` |
| `mcli-mock` | `mediator`, `registry`, `mcp-forge` | `--listen` (`127.0.0.1:0`), `--fault normal\|delay\|error\|malformed`, `--delay-ms` (2000) |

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
| 3 | reserved: agent unavailable | | |
