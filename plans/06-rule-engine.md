# 06: Rule engine and remediation

**Depends:** 03, 05 · **Class:** core · **Interfaces:** IF-06

## Goal
Real findings and patches from Tree-sitter queries and sandboxed Wasm rules, honoring modes.
Rules load from an unsigned local directory until plan 07.

## Contracts
- Tree-sitter rule: a `.scm` query whose `@violation` capture marks the finding.
- Remediation: `{capture, replace_template, add_imports[]}`; output is a unified diff plus the
  `base_sha256` of the content it applies to.
- Wasm rule ABI: export `evaluate(ptr,len) -> u64` over JSON `{path,language,content}` →
  `{findings[]}`. No imports: no filesystem, network, clock or randomness. Fuel and memory
  limits per call.
- `PolicySnapshot { revision, rules: Vec<CompiledRule> }`, immutable, shared by `Arc`.
- Built-in non-code checks: reading secret files (`.env` and similar) into assistant context;
  calling an MCP server not on the approved list.

Languages at first: TypeScript, Python, Go.

`pre-commit` never applies a patch: it blocks, prints the diff and the command
`mcli patch apply <id>`. `PostToolUse` returns the diff to the assistant.

A rule runs only for the hooks in its `triggers` (all of them when empty). A finding names the
rule's `remediation_pattern` when it has one.

## Constraints
G2, G7, G8. A patch is emitted only if it applies to `base_sha256`, re-parses without new
syntax errors, and re-running the rule on the result finds nothing. Otherwise return the
finding without a patch.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 06-TC-01 | Raw SQL and unredacted PII fixtures, three languages | finding with correct line | unit |
| 06-TC-02 | Safe look-alikes (string in comment, parameterized query) | no finding | unit |
| 06-TC-03 | Each mode against the same violation | per README definitions | unit |
| 06-TC-04 | Patch applied, then re-evaluated | clean; second patch is empty | integration |
| 06-TC-05 | Two rules patching overlapping ranges | higher priority wins; other reported unpatched | unit |
| 06-TC-06 | Syntax errors, binary, BOM, CRLF, 10 MiB minified file | no crash; size limit reported as `degraded` | torture |
| 06-TC-07 | Wasm: infinite loop, memory bomb, trap, forbidden import | killed or refused; fallback applied | security |
| 06-TC-08 | Catastrophic query pattern | deadline enforced | torture |
| 06-TC-09 | `cat .env`, path variants and symlinks to secrets | `deny` under enforce | security |
| 06-TC-10 | 100 runs, shuffled rule load order | identical bytes | unit |
| 06-TC-11 | Golden file set with 150 rules loaded | p95 under 10 ms | perf |

## Tasks
1. **Compile and query** (`src/mcli-engine/src/treesitter.rs`), parse cache keyed by content
   hash: TC-01, 02, 06, 08.
2. **Modes and combining** wired into the evaluator host: TC-03, 10.
3. **Patcher** with the three checks above, and `mcli patch apply`: TC-04, 05.
4. **Wasm sandbox** (`wasm.rs`): TC-07.
5. **Secret and MCP guards:** TC-09.
6. **Latency gate** in `mcli-conformance validate-pack`: TC-11.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| False positives train people to bypass | every new rule ships `shadow`; promotion needs measured data |
| Shell-command inspection is easy to evade (`sh -c`, encodings) | documented as best effort; not claimed as a sandbox |
| AST rules miss data flow across files | escalation (plan 15), not guessed locally |

## Done when
The golden path returns the expected patch, the patched file is clean, and a hostile Wasm
module cannot affect the daemon.

## As built (2026-12-13)

- Crate `mcli-engine`: evaluators `treesitter`, `wasm` and `guard`, `validate(&snapshot)`
  (also precompiles), `patch::apply`, and a golden-set runner. The daemon registers all of them.
- Wasm ABI as implemented: the module exports `memory` and `evaluate(ptr: i32, len: i32) -> i64`
  and imports nothing. The host grows the memory, writes the JSON input into the new pages and
  passes its address and length. The result is `(ptr << 32) | len` of `{"findings": [...]}`,
  each with optional `message` and `line`. Limits: 4 MiB module, 32 MiB memory, 20 million fuel,
  1 MiB output, 1000 findings.
- The built-in secret-file and MCP-server guards ship in `shadow`.
- TC-11 release p95 was 8.6 ms (limit 10).

Not done:
- Task 6 (2026-12-27): `mcli-conformance validate-pack` runs an optional `golden.json` in the
  pack: `{"cases": [{"name", "path", "file", "expect"}]}`, 1 to 200 cases. `file` is a text file
  inside the pack written as `path` in a workspace; `expect` lists the rule ids that must report.
  Each case must report exactly those, none degraded, and the p95 over 50 rounds must be under
  10 ms (200 ms in an unoptimised build). The file is not part of the signed bundle, and no
  test covers a p95 over budget.
- No approved-MCP-server list: there is no org configuration to fill it from.
- Shadow findings are dropped by `combine`, so there is no data to promote a rule.
- One patch per response, also when a request covers several files.
- No Python parameterization and no `.js`.
