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
