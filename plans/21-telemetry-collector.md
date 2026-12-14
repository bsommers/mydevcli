# 21: Telemetry collection and lineage store

**Depends:** 02, 05, 13 · **Class:** server · **Interfaces:** IF-05, IF-09

## Goal
Telemetry from many workstations arrives over OpenTelemetry, is stored once, and can be
queried for lineage and rule health. Plan 17 reads from here.

## Contracts
- **OpenTelemetry is the default and only wire.** Agents speak OTLP (HTTP by default, gRPC
  optional) to any OTLP endpoint. No mcli-specific ingest API.
- **Collector:** the stock OpenTelemetry Collector, configured, not forked or rebuilt.
  OTLP receiver, memory limiter, batching, a persistent sending queue and a health check. The
  default sink is a local rotating file, so it works with no backend. Operators forward to
  their own backend by adding an exporter.
- **Envelope mapping:** one `telemetry-envelope.json` document is one log record whose body is
  the envelope as JSON; `trace_id` and `span_id` are also set on the record. Metrics use the
  names in plan 05. Spans carry hook and escalation timing.
- **Store** (`server/lineage`, Go): consumes the collector's log stream; PostgreSQL;
  `type Store interface { Put(events); Trace(ref); RuleStats(ruleID, window) }`.
  Deduplicates on `event_id`.
- Read API: the lineage and rule-health paths of `console-v1.yaml` (plan 22).

## Constraints
G3, G5, G10, G11. Binding beyond loopback requires TLS and client authentication. The server
rejects, and counts, any envelope that fails the schema: it does not trust the agent's
scrubbing. Retention is configurable and pruning is reported.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 21-TC-01 | Golden events from the Rust agent through a real collector | stored; lineage traces to the rule | system |
| 21-TC-02 | Same batch delivered twice | one copy | integration |
| 21-TC-03 | Envelope with an extra path or source field | rejected and counted | security |
| 21-TC-04 | Store down, then back | queued and delivered; queue bounded | torture |
| 21-TC-05 | Collector killed with queued data | survives restart | torture |
| 21-TC-06 | Unauthenticated sender on a non-loopback listener | refused | security |
| 21-TC-07 | Oversize batch or flood | backpressure; bounded memory | stress |
| 21-TC-08 | Any OTLP backend in place of the store | agent unchanged | integration |

## Tasks
1. **Collector configuration** (`server/collector/`), pinned collector version, validated by
   the collector's own `validate` command: TC-05, 06, 07.
2. **Mapping test:** the agent's exporter (plan 05) against that collector: TC-08.
3. **Store and ingest** with schema check and dedupe: TC-01, 02, 03, 04.
4. **Read API** for lineage and rule statistics; health report and metrics.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| A central store of developer activity is sensitive | pseudonymous ids, retention limit, role-gated reads (plan 17) |
| Forged events from a user's own machine | device certificates identify the sender; data is evidence of what was reported, not proof |

## Done when
The golden events reach the store through a stock collector and are traceable, and pointing the
agent at another OTLP backend needs only an endpoint change.
