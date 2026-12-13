# 02: Contracts, mocks, conformance

**Depends:** 01 · **Class:** core · **Interfaces:** defines IF-01..IF-11

## Goal
Every seam exists as a machine-checked file with a mock and a conformance check, so teams can
build against it before the real peer exists.

## Layout
`contracts/{schemas,openapi,proto,fixtures}/`, `src/mcli-contracts` (generated and
hand-written types), `src/mcli-mocks`, `src/mcli-conformance`.

## Contracts

### IF-06 hook API (`openapi/local-daemon-v1.yaml`)
```jsonc
// POST /v1/hooks/evaluate
{ "api_version":"v1", "request_id":"<uuid>", "trace_id":"<32 hex>",
  "trigger":"PreToolUse|PostToolUse|git:pre-commit|git:pre-push",
  "workspace_root":"/abs/path",
  "actor":{"surface":"claude-code","surface_version":"x","session_id":null},
  "payload":{ "kind":"file_write","path":"rel/path","content":"..." } }
  // or {"kind":"tool_call","tool_name":"..","arguments":{}}
  // or {"kind":"git","staged":[{"path":"..","status":"A|M|D|R","blob_sha":".."}]}
// 200
{ "api_version":"v1", "request_id":"..", "decision":"allow|patch|deny|escalate",
  "mode":"shadow|warn|enforce",
  "findings":[{"rule_id":"..","severity":"low|medium|high|critical",
               "message":"..","path":"..","line":1}],
  "patch":{"unified_diff":"..","base_sha256":".."},
  "remediation_pattern":null,
  "escalation":{"mediation_id":"..","payload_sha256":".."},
  "degraded":["..."], "config_revision":"rev-0" }
```
Errors: `{ "error":{"code","message","hint"} }`; 400 invalid, 403 wrong peer, 413 too large
(default 8 MiB), 503 starting. Also `POST /v1/patterns/inject`
(`pattern_id`, `target_dir`, `params`, `dry_run`), `GET /v1/system/plumbing`,
`GET /v1/lineage/{ref}`, `GET /v1/config`, `PUT /v1/config/local/{key}`.

### IF-01 pack (`schemas/mcli-pack.schema.json`)
```yaml
apiVersion: mcli/v1
kind: Pack
name: org/appsec-controls
version: 1.2.0
class: security            # security | platform | domain  (priority 100 | 200 | 300)
domains: [payments]
rules:
  - id: sec/no-raw-sql
    engine: treesitter     # treesitter | wasm
    language: typescript
    source: rules/no-raw-sql.scm
    remediation: fixes/parameterize.yaml   # optional
    severity: high
    default_mode: shadow
    bypassable: false
    downgradable: false
    on_unavailable: fail_closed            # skip | warn | fail_closed
    escalate: false
patterns:
  - { id: payments/create-refund-handler, version: 2.1.0, params: params.json, files: template/ }
```

### `mcli.lock` (`schemas/mcli-lock.schema.json`, canonical JSON)
`lock_version`, `packs[{name,version,source,digest,signer,constraint,pin:"exact|floating"}]`,
`injected[{pattern_id,version,files:[{path,sha256}]}]`, `ontology_revision?`.

### IF-05 envelope (`schemas/telemetry-envelope.json`)
`api_version`, `event_id`, `time`, `trace_id`, `span_id`,
`event_type` (`hook.evaluated`, `hook.bypassed`, `pattern.injected`, `escalation.triggered`,
`sync.completed`, `config.applied`, `config.rejected`, `capability.changed`),
`actor{developer_id,surface,agent_version}`, `workspace{repo_id,domain_tags,lock_digest}`,
`metrics{latency_ms,mode,decision,rule_id?,pattern_id?}` (hook events only),
`provenance{@context,@graph}`. `additionalProperties: false` outside `@graph`.

### Capability manifest (`schemas/capability-manifest.json`)
The spec's schema, with `kind` = `pattern_pack | security_control | mcp_server |
ingestor_differ | ea_authority | mediator | exporter | projector` and `lifecycle_status` and
`fallback` as in README. `transport.protocol`: `mcp_stdio | mcp_http | wasm_sandbox |
unix_socket | grpc`.

### IF-09 health
`{component_id, interface_id?, status, reason?, since, counters{}, detail{}}`.

### Protos
```protobuf
package mcli.mediation.v1;
service Mediator { rpc Mediate(MediationRequest) returns (MediationResponse); }
message MediationRequest {
  string request_id=1; string trace_id=2; string repo_id=3; string developer_id=4;
  string actor_agent=5; repeated string domains=6; repeated string active_patterns=7;
  string mcli_lock_digest=8; ContextSummary context=9; string prov_activity_id=10;
}
message ContextSummary { string language=1; repeated string touched_ast_nodes=2;
  repeated string data_flows=3; }
message MediationResponse {
  enum Decision { DECISION_UNSPECIFIED=0; DECISION_ALLOW=1; DECISION_PATCH=2; DECISION_DENY=3; }
  Decision decision=1; string reason=2; bytes patch_payload=3;
  string remediation_pattern_id=4; string attestation_id=5;
}
```
`mcli.fds.v1` is the spec's `discovery.proto` (lines 1442-1493), with `cosign_signature`
renamed `signature`. `mcli.ea.v1` is in plan 11. IF-10 paths are in plan 17.

## Constraints
G5, G10. Unknown enum values decode to the safest meaning (`deny`, `enforce`), never panic.
Schemas are the source; a test fails if Rust types and schemas drift.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 02-TC-01 | Every valid fixture against its schema and Rust type | round-trips unchanged | unit |
| 02-TC-02 | Each invalid fixture (missing field, wrong enum, extra key) | rejected, naming the field | unit |
| 02-TC-03 | Pack with duplicate rule ids, `..` in `source`, absolute path | rejected | security |
| 02-TC-04 | Deeply nested or 100 MiB document | size and depth limit error, bounded memory | torture |
| 02-TC-05 | Unknown decision or mode from a newer peer | `deny` / `enforce`, logged | unit |
| 02-TC-06 | Telemetry fixture containing a source-code or path field | schema rejects | security |
| 02-TC-07 | Proto breaking-change check against the last tag | fails on removed or retyped field | integration |
| 02-TC-08 | Each mock: normal, delay, error, malformed modes | behaves as flagged | integration |
| 02-TC-09 | `validate-pack` on golden and broken packs | exit 0 / 1 with a finding per fault | system |

## Tasks
1. **Schemas, fixtures, types** (`contracts/`, `src/mcli-contracts`): TC-01..06.
2. **Protos and codegen**, with a breaking-change check: TC-07.
3. **Mocks** `mock-mediator`, `mock-registry`, `mock-mcp-forge`, one binary with subcommands
   and fault flags: TC-08.
4. **`mcli-conformance`** `validate-pack`, `validate-plugin`, `validate-telemetry`: TC-09.
   Latency and signature checks are added by plans 06 and 07.
5. **Golden path fixture** `contracts/fixtures/golden/`: one rule, one fix, one TypeScript
   file, expected response and lineage. Every later plan extends it.

Verify after each: `scripts/verify.sh --tier lint,unit,integration,security`.

## As built (2026-12-13)
- Tasks 1-5 done; TC-01..09 pass on Linux (`scripts/verify.sh`, 12/12).
- `contracts/openapi/*.yaml` hold JSON below a comment line, so the Rust loader reads them as is.
- IF-06 `plumbing`, `lineage` and `config` endpoints have no response schema yet; the plan that
  serves each adds it. IF-07 is MCP itself. IF-08 and IF-10 stay with plans 11 and 17.
- Protos compile with `protox` (no `protoc`). TC-07 uses our own `breaking_changes`, not `buf`;
  with no git tag yet it compares nothing against history.
- Mocks: the registry blob is the golden pack manifest and the index is unsigned; plan 07 fixes
  the bundle and signature formats.
- YAML gets a depth pre-scan: the parser alone took 20 s to refuse deep nesting.
- `deny.toml` also allows MIT-0, Zlib and BSD-3-Clause.
- **Open:** macOS and the CI workflow are unverified (no remote).

## Threats
| Risk | Mitigation |
|---|---|
| Contracts frozen too early | `v1` stays `v1alpha` until plan 07 passes the golden path |
| Mocks drift from real peers | real implementations run the same conformance suite |

## Done when
The golden path fixture validates, all three mocks serve it, and `mcli-conformance` passes on
it and fails on each broken variant.
