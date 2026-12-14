# AI harness and IDE support

What each harness offers, from its documentation as read on 2026-12-13. Nothing here was tested
against a running harness. "unverified" means the documentation read did not settle it.
Re-check before writing an adapter (plan 04).

Only the Claude Code adapter and git hooks are implemented, and the adapter has not been run
against a live Claude Code. Every other row is research.

## Tiers

| Tier | Meaning | What `mcli` does |
|---|---|---|
| Native hook | config-file command hook that can block a tool call | adapter, plus a merge into the harness config |
| Plugin | hooks exist only as in-process code | adapter, plus a thin plugin that calls `mcli hook` and holds no policy |
| MCP only | no blocking hook found; MCP client | `mcli mcp serve` (plan 09); advisory |
| Git hooks only | none of the above | git shims |

Git hooks are the floor under every tier. They are guardrails that `--no-verify` skips, so CI
runs the same rules.

## Matrix

| Harness | Tier | Blocking pre-tool | Post-tool | Stop / session | Extension mechanism | MCP client | Config | Sources |
|---|---|---|---|---|---|---|---|---|
| Claude Code | native | `PreToolUse` | `PostToolUse` | `Stop`, `SessionEnd` | plugins | yes | `~/.claude/settings.json`, `.claude/settings*.json`; MCP `~/.claude.json`, `.mcp.json` | [hooks](https://code.claude.com/docs/en/hooks), [plugins](https://code.claude.com/docs/en/plugins), [MCP](https://code.claude.com/docs/en/mcp) |
| Cursor | native | `preToolUse`, `beforeShellExecution`, `beforeMCPExecution` | `postToolUse`, `afterFileEdit` | `stop`, `sessionEnd` | plugins (MCP; hooks layout unverified) | yes | `~/.cursor/hooks.json`, `.cursor/hooks.json`; MCP `mcp.json` beside them | [hooks](https://cursor.com/docs/agent/hooks), [MCP](https://cursor.com/docs/mcp), [plugins](https://cursor.com/docs/plugins) (note 1) |
| agy (Antigravity CLI) | native | `PreToolUse` | `PostToolUse` | `Stop`; session end unverified | plugins | yes | `~/.gemini/config/hooks.json`, `.agents/hooks.json`; MCP `mcp_config.json` beside them | [hooks](https://antigravity.google/docs/hooks/), [plugins](https://antigravity.google/docs/plugins), [MCP](https://antigravity.google/docs/mcp) |
| opencode | plugin | permission `evaluate` hook can deny; blocking from `execute.before` unverified (note 2) | `execute.after` | event stream; event names unverified | TS plugins in `.opencode/plugins/`, `~/.config/opencode/plugins/` | yes | `opencode.json(c)`; global path unverified | [server hooks](https://opencode.ai/v2/docs/build/plugins/server), [V1 migration](https://opencode.ai/v2/docs/build/plugins/migrate-v1), [plugins](https://opencode.ai/docs/plugins/), [MCP](https://opencode.ai/docs/mcp-servers/) |
| pi | plugin | `tool_call` returns `block` | `tool_result` | `agent_settled`, `session_shutdown` | TS extensions in `~/.pi/agent/extensions/`, `.pi/extensions/` | yes (built in) | `settings.json` under `~/.pi/agent`, exact path unverified | [extensions](https://docs.pi.dev/latest/extensions), [home](https://pi.dev/) |
| Codex CLI | native | `PreToolUse` (not hosted tools) | `PostToolUse` | `Stop`, `SessionEnd` | plugins | yes | `~/.codex/hooks.json` or `config.toml`, same under `.codex/` | [hooks](https://learn.chatgpt.com/docs/hooks), [MCP](https://learn.chatgpt.com/docs/extend/mcp) |
| GitHub Copilot (CLI, cloud agent, VS Code) | native (VS Code hooks are preview) | `preToolUse` | `postToolUse` | `agentStop`, `sessionEnd` | plugins | yes (MCP calls through hooks: unverified) | `~/.copilot/hooks/`, `.github/hooks/*.json`; also reads `.claude/settings.json` | [reference](https://docs.github.com/en/copilot/reference/hooks-reference), [VS Code hooks](https://code.visualstudio.com/docs/copilot/customization/hooks), [VS Code MCP](https://code.visualstudio.com/docs/copilot/customization/mcp-servers) |
| Windsurf, now Devin Desktop: Cascade | native | `pre_run_command`, `pre_write_code`, `pre_mcp_tool_use` (exit 2) | `post_*` | `post_cascade_response`; session end unverified | plugin format unverified | yes | `~/.codeium/windsurf/hooks.json`, `.windsurf/hooks.json`; JetBrains plugin `~/.codeium/hooks.json` | [hooks, older zh mirror](https://docs.windsurf.com/zh/windsurf/cascade/hooks) (note 3) |
| Devin Local and Devin CLI | native | `PreToolUse` | `PostToolUse` | `Stop`, `SessionEnd` | Devin plugins | yes | `~/.config/devin/config.json`, `.devin/hooks.v1.json`; MCP `.devin/mcp_config.json` | [hooks](https://docs.devin.ai/cli/extensibility/hooks/lifecycle-hooks), [locations](https://docs.devin.ai/desktop/cascade/hooks), [MCP](https://docs.devin.ai/desktop/cascade/mcp) |
| Gemini CLI | native | `BeforeTool` | `AfterTool` | `AfterAgent`, `SessionEnd` | extensions | yes | `~/.gemini/settings.json`, `.gemini/settings.json` | [hooks](https://geminicli.com/docs/hooks/reference/), [MCP](https://geminicli.com/docs/tools/mcp-server/) (note 4) |
| JetBrains Junie | native (CLI; IDE plugin unverified) | `PreToolUse` | `PostToolUse` | `Stop`, `SessionEnd` | extensions | yes | `~/.junie/config.json`; project hooks ignored by default | [hooks](https://junie.jetbrains.com/docs/junie-cli-hooks.html), [config](https://junie.jetbrains.com/docs/junie-cli-configuration.html) |
| JetBrains AI Assistant | MCP only | none found (unverified) | none found | none found | IntelliJ Platform plugins | yes | IDE Settings, Tools, AI Assistant, MCP | [MCP](https://www.jetbrains.com/help/ai-assistant/mcp.html) |

## IDEs

| IDE | Integration | Sources |
|---|---|---|
| VS Code | extension (plan 23); it can register MCP servers | [MCP API](https://code.visualstudio.com/api/extension-guides/ai/mcp) |
| VS Code forks (Cursor, Devin Desktop, Antigravity IDE) | harness rows above; extension compatibility and registry per fork unverified | - |
| IntelliJ IDEA, PyCharm and other IntelliJ Platform IDEs | one plugin (plan 23), verified per product | [compatibility](https://plugins.jetbrains.com/docs/intellij/plugin-compatibility.html) |

## Adapter notes

- **Failure behaviour differs.** Claude Code and Cursor hooks fail open by default on a crash or
  timeout (opt-in `onFailure: "block"`, `failClosed`). Copilot command `preToolUse` errors deny,
  timeouts allow. Adapters set the fail-closed option where the fail policy says so, and
  `doctor` reports harnesses that cannot honour it (G6).
- **Trust prompts.** Codex hooks do not run until the user trusts them (`/hooks`); `doctor`
  must say so. Project-scoped hooks or extensions in Copilot and pi also depend on trust.
- **agy.** Third-party reports say an empty `{}` reply denies a `PreToolUse` call (unverified),
  so the adapter always returns an explicit decision.
- **Double firing.** Copilot reads `.claude/settings.json`, so one tool call can reach `mcli`
  twice or under the wrong adapter. Test this when both are bootstrapped.

## Notes on sources

1. The `cursor.com/docs` pages redirected to `docs.grok.com/build/agents-window/`, which shows
   the same `.cursor` paths under the name "Grok Build". The reason is unverified. The page also
   says its terminal UI blocks on fewer events and stores hooks under `.grok/hooks/`.
2. The V2 migration page shows a throwing `execute.before` but does not state that it blocks.
   V1 plugins do not run in V2, so the plugin must target the installed major version.
3. The English Windsurf URL redirects to Devin documentation. Which hook files current Devin
   Desktop still reads for Cascade is unverified.
4. The Gemini CLI documentation says it was replaced by Antigravity CLI on 2026-06-18 for
   unpaid and Google One users.
