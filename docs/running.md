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
| `mcli` | `sync` | `--allow-downgrade` (packs only), `--json`; also fetches the organisation bundle |
| `mcli` | `org init <dir>` | `--name` (`org/config`), `--json` |
| `mcli` | `org build <dir>` | `--out`, `--probe`, `--json` |
| `mcli` | `org sign <bundle>` | `--key`, `--expires` (`30d`, the most), `--json` |
| `mcli` | `org verify <bundle>` | `--trust <org.yaml>` (a draft system file), `--json` |
| `mcli` | `org status` | `--json` |
| `mcli` | `org trust` | `--file <org.yaml>`, `--json`; needs root |
| `mcli` | `uninstall` | `--dry-run`, `--json` |
| `mcli` | `check [PATH...]` | `--range <a>..<b>`, `--strict`, `--json`; the hooks' verdict on what is staged, or on what a range would push |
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
treats the entry as yours). Upstream (proxied) servers are those the
[organisation configuration](#organisation-configuration) approves, and no others.
There is no HTTP transport ([plan 09](../plans/09-mcp.md)).

## Organisation configuration

One signed bundle can loosen rules, require packs and approve upstream MCP servers
([ADR 0008](adr/0008-signed-org-config.md)). Linux only. Without the system file
`/etc/mcli/org.yaml` there is no organisation layer.

### Publisher

```bash
mcli pack keygen --out org-key.pem                       # once; keep it private
mcli org init config/                                    # mcli-pack.yaml and org-config.yaml
mcli org build config/ --out 'org+config@1.0.0.mcpack'   # --probe records tool digests
mcli org sign 'org+config@1.0.0.mcpack' --key org-key.pem --expires 30d
mcli org verify 'org+config@1.0.0.mcpack' --trust org.yaml
```

Publish the file to the source the system file names (a directory or a registry, as for packs).

- Every change needs a higher `version` in `mcli-pack.yaml` and a higher `sequence` in
  `org-config.yaml`. A bundle expires at most 30 days after signing, so re-sign and republish
  before then, even with nothing changed.
- `--probe` starts or contacts each listed server from your machine and writes the digest of
  each listed tool into `org-config.yaml`. It never adds a tool. When a digest changes the file
  is rewritten and its comments are lost; review the change before signing. A stdio server's
  `sha256` must already be right (`sha256sum` of the command). No token is sent, so a server that
  needs one cannot be probed.
- No secrets belong in the document.
- To rotate a key, add the new one to the system file under the same identity, publish with it,
  then remove the old one.

### Administrator

Write the system file, check it with `mcli org verify --trust`, and install it on each machine
with your package or configuration management, or with `sudo mcli org trust --file org.yaml` (a
regular file, not a link, owned by you or root):

```yaml
bundle:
  name: org/config
  source: https://packs.example.com   # or an absolute directory
  min_version: 1.0.0                  # optional; older bundles are refused
  required: true                      # going without a verified bundle is a fault
trust:
  - identity: org-admin@example.com
    key: "ed25519:<from mcli pack keygen>"
    roles: [org]
```

The file and every directory above it must be owned by root and not writable by group or other.
YAML anchors and aliases are refused. The installed file is believed only in the initial user
namespace (`/proc/self/uid_map` reading `0 0 4294967295`): anyone can mount a file that looks like
root's inside their own. So in a rootless container, or any other user namespace, a machine with
the file gets the strict state. A key in `mcli-sources.yaml` or a repository can never
hold the `org` role.

### Developer

`mcli sync` fetches and verifies the bundle; a running agent applies it within seconds.
`mcli org status` shows the source, version, signer, expiry and approved servers,
`mcli config explain` which values `org` set, and `mcli doctor` what is wrong. While a required
bundle is missing, expired or unverifiable, nothing is loosened and no upstream server is
approved. The same holds with `required: false` once a bundle has been accepted: optional means
never having synced one. A required pack whose signature has expired does not count. A required pack must still be listed under `packs` in `mcli-sources.yaml`;
`mcli sync` and `mcli lock` fail while it is not installed, and `mcli lock` keeps it even where
workspace detection would leave it out.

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
