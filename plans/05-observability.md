# 05: Events, telemetry, stats

**Depends:** 03 · **Class:** core · **Interfaces:** IF-05, IF-09

## Goal
Every action produces a scrubbed, locally stored event; `mcli stats` reads them; export to an
OTLP endpoint is optional.

## Contracts
```rust
pub trait EventSink { fn emit(&self, e: Event); }          // never blocks, never fails caller
pub fn scrub(raw: RawEvent) -> TelemetryEnvelope;           // allow-list, not deny-list
pub trait Exporter { fn export(&self, batch: &[TelemetryEnvelope]) -> Result<(), ExportError>; }
```
WAL: SQLite at `telemetry/wal.db`, default cap 50 MiB, drop-oldest, encrypted with a key from
the OS keychain, or a 0600 key file when there is no keychain (reported as `degraded`).
`developer_id` = HMAC-SHA256(local or org key, git identity). Flush every 30-60 s with jitter.
Metric names: the table below.
CLI: `mcli stats`, `mcli telemetry show [--last N]` (exactly what would be sent),
`mcli telemetry off`,
`mcli telemetry tail`.

## Metric names
This table replaces the spec's `forge.*` list.

| Area | Instruments |
|---|---|
| Agent | `mcli.agent.active_heartbeats`, `.version_distribution`, `.offline_mode_ratio` |
| Hooks | `mcli.hook.evaluations_total`, `.duration_ms`, `.decisions_total` |
| Packs | `mcli.pack.sync_duration_ms`, `.signature_failures_total`; `mcli.lock.drift_repos_total` |
| Ontology | `mcli.ontology.compile_duration_ms`, `.projected_rules_count`, `.resolution_errors_total` |
| MCP | `mcli.mcp.tool_calls_total`, `.upstream_errors_total`, `.unapproved_blocks_total` |
| Mediation | `mcli.mediation.escalations_total`, `.duration_ms`, `.directives_pushed_total` |
| EA | `mcli.ea.queries_total`, `.cache_hit_ratio`, `.radar_violations_total` |
| Ingest | `mcli.ingest.docs_scraped_total`, `.semantic_diffs_detected`, `.prov_edges_emitted` |
| Telemetry | `mcli.telemetry.wal_queue_depth`, `.export_failures_total`; `mcli.prov.graph_ingest_lag_ms` |

Export is OTLP, the default and only format. The envelope mapping is in plan 21. `mcli telemetry
tail [--json]` follows events as they are written.

## Constraints
G2, G5, G6, G11. Export is off until an endpoint is configured. No metric label with
unbounded cardinality: `trace_id` belongs on spans, not metrics (the spec lists it on both).

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 05-TC-01 | Canary strings in code, prompt, path, email, env | none appear in WAL or export | security |
| 05-TC-02 | New field added to `RawEvent` without an allow rule | not exported | unit |
| 05-TC-03 | WAL at cap | oldest dropped, `dropped_events_total` rises | integration |
| 05-TC-04 | Disk full, WAL corrupt, key unavailable | hooks unaffected; status `degraded` | torture |
| 05-TC-05 | Collector down for a long run, then back | backoff; buffered events delivered in order | integration |
| 05-TC-06 | Crash between send and acknowledge | resent; `event_id` lets the server dedupe | torture |
| 05-TC-07 | Hook latency with and without telemetry | difference under 1 ms p95 | perf |
| 05-TC-08 | No endpoint configured | no outbound connection attempted | security |

## Tasks
1. **Scrubber** (`src/mcli-telemetry/src/scrub.rs`): TC-01, 02.
2. **WAL and sink** behind a bounded channel: TC-03, 04, 07.
3. **OTLP exporter** against a local test collector: TC-05, 06, 08.
4. **`stats`, `telemetry show|off`**, WAL health in plumbing.
5. **Baseline:** record hook p50/p95/p99 from the perf tier in `docs/benchmarks.md` with the
   machine and method; replace the targets in G2 if measurement disagrees.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Rule ids or domain tags themselves reveal something | org review of pack metadata; documented |
| Content hashes of small files are guessable | use keyed hashes for content leaving the machine |

## Done when
The canary suite passes, `mcli telemetry show` matches what the test collector received, and
a measured baseline is committed.
