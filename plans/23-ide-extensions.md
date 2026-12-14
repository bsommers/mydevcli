# 23: IDE extensions (VS Code and JetBrains)

**Depends:** 06, 09 (lineage view needs 13) · **Class:** optional · **Interfaces:** IF-06, IF-07, IF-09

JetBrains means IntelliJ IDEA, PyCharm and the other IntelliJ Platform IDEs. VS Code includes its
forks (Cursor, Devin Desktop, Antigravity IDE). See `docs/harness-support.md`.

## Goal
Developers see findings, fixes and approved patterns inside VS Code and JetBrains IDEs. The
extensions are thin clients of `mcli-agent` and hold no policy.

## Contracts
- Transport: the agent's Unix socket (Node `http` with `socketPath`; Java
  `UnixDomainSocketAddress`). No TCP. Windows waits on O3.
- **IF-06 change:** add trigger `editor:save` and surfaces `vscode` and `jetbrains`, using the
  existing `file_write` payload so unsaved buffers can be checked. It is additive, evaluates
  only, and must land before `v1` is frozen. Pack rules may name it in `triggers`.
- Shared protocol fixtures in `contracts/fixtures/` drive both extensions' tests.

## Features, in order
1. Status indicator from `/v1/system/plumbing`, with `degraded` shown.
2. Diagnostics for findings; severity and rule id visible.
3. Quick fix: show the diff, apply only on the developer's action, only if `base_sha256`
   matches the buffer.
4. Catalog search and pattern injection with a dry-run preview.
5. Lineage for the current file.
6. Register `mcli mcp serve` for the IDE's assistant, with consent and clean removal.

## Stack
| | VS Code (`ide/vscode`) | JetBrains (`ide/jetbrains`) |
|---|---|---|
| Language | TypeScript | Kotlin |
| Build | esbuild | IntelliJ Platform Gradle Plugin 2.x |
| UI | native diagnostics, code actions, tree views | inspections or annotators, intentions, tool window |
| Tests | `@vscode/test-cli` | platform test fixtures and Plugin Verifier |
| Publish | VS Marketplace and Open VSX | JetBrains Marketplace, signed |

Use native widgets. Microsoft's webview UI toolkit is deprecated; a view that truly needs web
content reuses plan 22's components and follows the editor's theme variables. The JDK version
follows the targeted IDE platform.

The JetBrains plugin depends only on `com.intellij.modules.platform` unless a feature needs
more, and Plugin Verifier runs against IntelliJ IDEA and PyCharm at least. The VS Code extension
is checked in each fork before that fork is listed as supported.

## Constraints
G1, G2, G3, G6, G8. Checks never block the editor's UI thread. In an untrusted workspace the
extension reads nothing from workspace settings that changes which binary runs or which socket
is used. A missing agent is shown with the command that fixes it, never silently ignored.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 23-TC-01 | Golden file opened and saved | same finding and diff in both IDEs as the CLI | system |
| 23-TC-02 | Agent stopped, restarted, or slow | visible state; editor responsive; recovers | torture |
| 23-TC-03 | Buffer changed after the finding | stale patch not applied | integration |
| 23-TC-04 | Untrusted workspace sets a binary or socket path | ignored | security |
| 23-TC-05 | Large file, rapid saves | debounced; latest result wins | stress |
| 23-TC-06 | Finding text containing markup or command links | rendered inert | security |
| 23-TC-07 | Install, upgrade, uninstall | no leftover configuration | system |

## Tasks
1. **Spike, then ADR:** direct socket client per IDE against one `mcli lsp` server that both
   consume. Check which IDE editions each route supports. Record in
   `docs/adr/0006-ide-integration.md`.
2. **Trigger and surfaces** in the contract, test-first.
3. **VS Code**, features 1-3, then 4-6: TC-01 to 06.
4. **JetBrains**, the same order.
5. **Packaging, signing and publishing** (publishing needs explicit approval): TC-07.
6. **Gate stages** for Node and the JDK, skipped with a visible notice when absent.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Two codebases drift | shared fixtures and one feature table; no logic beyond presentation |
| Editor checks read as enforcement | hooks and CI remain the enforcement points; documented |

## Done when
Both extensions show the golden finding and apply its fix, and removing them changes no policy.
