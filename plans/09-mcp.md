# 09: MCP server, pattern injection, proxy

**Depends:** 07, 08 · **Class:** core · **Interfaces:** IF-03, IF-07

## Goal
Assistants connect to one local MCP server that offers pinned patterns, deterministic
injection and only approved upstream tools.

## Contracts
- `mcli mcp serve` (stdio). Loopback HTTP only behind a config flag, with a per-session token
  and `Origin` checking.
- Tools: `inject_pattern{pattern_id,params,target_dir,dry_run}`, `list_patterns`,
  `explain_finding{rule_id}`. Proxied tools are namespaced `<server>__<tool>`.
- Admin tools (`mcli_admin_*`) are off by default and can only do what `mcli config` can.
- `inject(pattern, params, root) -> Plan{files:[{path,action,sha256}]}`; applying writes all
  or nothing and updates `mcli.lock`.
- A pattern's params file is `{name: {required, default, pattern}}`.
- Upstream servers come from signed org config (`Org` layer), with tool allow-list, timeout
  and output size cap. Tokens live in the OS keychain.

Each proxied call emits `mcp.tool_invoked`; the server and tool appear in the provenance graph,
never the arguments (G5). A pack's `mcp_bindings` can suggest an approved server, never add one.

## Constraints
G3, G4, G7, G8. Injection stays inside the workspace and never overwrites a modified file
without `force`. Upstream tool results and descriptions are data: they cannot change policy.
A tool whose description or schema changes from the approved digest is withheld until
re-approved.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 09-TC-01 | Handshake and tool list with a real MCP client library | conforms | system |
| 09-TC-02 | Inject golden pattern twice | same bytes; second is a no-op | integration |
| 09-TC-03 | Params with path traversal or template syntax | rejected or treated as literal text | security |
| 09-TC-04 | Target has local edits; failure mid-write | refused; workspace unchanged | torture |
| 09-TC-05 | Upstream slow, dead, huge output, bad schema | bounded error; other tools work | torture |
| 09-TC-06 | Upstream changes a tool description | tool withheld, event emitted | security |
| 09-TC-07 | Unapproved server configured by a repo | never started | security |
| 09-TC-08 | Rule set reloads during a session | tool list change notification, no disconnect | integration |
| 09-TC-09 | Local tool call latency | p95 under 25 ms | perf |

## Tasks
1. **Injection planner and applier** (`src/mcli-inject`), shared with
   `/v1/patterns/inject` and `mcli pattern inject`: TC-02, 03, 04.
2. **MCP server** (`src/mcli-mcp`): TC-01, 08, 09.
3. **Upstream multiplexer** against `mock-mcp-forge`: TC-05, 06, 07.
4. **Register the server in bootstrap** (extends plan 04) with uninstall support.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Prompt injection through upstream results | the proxy grants no extra authority; hooks still check what the assistant then does |
| Upstream server runs arbitrary local code | only org-approved commands, pinned by digest where possible |

## Done when
An assistant injects the golden pattern, the lock records it, and the hooks pass on the result.

## As built

Built: `mcli-inject` (shared by `mcli pattern inject`, `POST /v1/patterns/inject` and MCP),
`mcli mcp serve` over stdio, the upstream multiplexer, and registration in Claude Code.

- **Workspace.** The repository around the server's working directory, plus the client's MCP
  roots. The file system root, the home directory and its parents are never one, here or for
  `POST /v1/patterns/inject`. A tool argument
  can only point inside these. A relative `target_dir` is under the first.
- **Rules.** Before anything is written, every rendered file is evaluated as a `PreToolUse`
  file write, by the daemon, for all three callers. Anything but `allow` refuses the whole
  injection (`403 denied` over the API); `--force` does not skip it. With no verdict (no daemon,
  or a file that is not text) the hooks' fail policy decides and `degraded` says `agent`. A dry
  run is not evaluated.
- **Parameters.** A value, or a default, must match the parameter's `pattern`; without one,
  `[A-Za-z0-9_.-]{1,64}`.
- **Targets.** No rendered path or target is `.git`, `mcli.lock`, an assistant instruction file
  (`CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `GEMINI.md`) or inside assistant, CI or editor configuration
  (`.claude`, `.claude.json`, `.cursor`, `.gemini`, `.codex`, `.agent`, `.agents`, `.opencode`,
  `.pi`, `.windsurf`, `.mcp.json`, `.vscode`, `.idea`, `.github`, `.gitlab`, `.gitlab-ci.yml`,
  `.circleci`, `.husky`, `.githooks`, `.devcontainer`, `.envrc`, `.mcli`, `.mcli.yaml`), in any
  case. A workspace root inside one is refused too, unless it is a repository below it, such as
  a worktree.
- **No `force`** over MCP or the API; only the command line can replace a file that differs.
- **Admin tools** (`--admin`): `mcli_admin_config_explain` and `mcli_admin_config_set`. `set`
  refuses anything less strict than the value now in force, including undoing a local
  tightening. There is no `unset` or `apply`.
- **Changes.** The installed packs, pack sources, local and repository configuration are
  looked at once a second; upstream `list_changed` is forwarded.
- **Records.** `mcp.tool_invoked` and the new `mcp.tool_withheld` carry server and tool only
  (`POST /v1/mcp/events`, which refuses unknown fields). A lost record is in the answer's
  `degraded` (`_meta` for proxied results) and counted. The MCP library's logging is off, as it
  would print arguments.
- **Registration.** User scope: `mcpServers.mcli` in `$CLAUDE_CONFIG_DIR/.claude.json`, else
  `~/.claude.json`. An entry of that name that is not exactly ours is left alone.

### Gaps

- The approved list comes from the signed organisation bundle through the daemon
  (`GET /v1/org/mcp`, [ADR 0008](../docs/adr/0008-signed-org-config.md)), on Linux only; without
  `/etc/mcli/org.yaml` it is empty. Servers are never read from a repository or a local file.
- No OS keychain or token broker, so an HTTP server that needs a token cannot be used.
- The server's own rule view has no org layer.
- The daemon socket belongs to the user, so a same-user process could answer `/v1/org/mcp`.
- No end-to-end test of an approved server with a signed bundle through the real binaries.
- No loopback HTTP transport (and so no per-session token or `Origin` check). Only protocol
  revisions with an `initialize` handshake are offered.
- A digest pin covers the command file only, not its arguments, interpreter targets or
  libraries. On Linux a sealed in-memory copy of the hashed bytes is what runs, so a pinned
  `#!` script sees `/proc/self/fd/N` as `$0`, a pinned binary cannot find files relative to
  itself (`$ORIGIN`, `/proc/self/exe`), setuid bits do not apply, and `vm.memfd_noexec=2`
  stops it starting. Elsewhere (macOS included) the file is hashed, then run by path, so
  whoever can write it can swap it in between.
- An apply that is killed part way can leave some files written.
- The pattern template syntax has no escape.
- Pack targeting is not applied to patterns.
- There is no `mcli pattern list`; `list_patterns` over MCP is the only listing.
- Claude Code rewrites `.claude.json` while running; a `bootstrap` or `uninstall` at the same
  moment can lose one of the two writes. The server was not tried in a live Claude Code session.
- The latency test (09-TC-09) uses one small pack.
