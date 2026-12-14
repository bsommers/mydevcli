# 15: Escalation to AICL

**Depends:** 05, 06 · **Class:** optional · **Interfaces:** IF-04

The build specification calls this layer TIP.

## Goal
Rules marked `escalate` send a scrubbed summary to a mediator, wait at most 2 s, and fall back
predictably.

## Contracts
`mcli.mediation.v1` from plan 02.
```rust
pub trait MediatorClient { async fn mediate(&self, r: MediationRequest, deadline: Duration)
  -> Result<MediationResponse, MediationError>; }
pub fn summarize(req: &HookEvalRequest, ast: &Parsed) -> ContextSummary;  // allow-list
```
mTLS with a device certificate plus user OIDC token. Triggers: rule `escalate: true`, a new
cross-service data flow, or a change to a regulated entity schema (both expressed as rules).
Fallback per rule: `warn` (standard) or `fail_closed` (critical).

## Constraints
G1, G5, G9. No endpoint configured means no connection. A returned patch passes the same
checks as a local one (plan 06) and is never applied automatically. A remote `allow` cannot
override a local `deny` unless signed org policy says that rule is mediator-decidable.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 15-TC-01 | Mock returns allow, patch, deny | mapped correctly; attestation recorded | integration |
| 15-TC-02 | Timeout, refused, malformed, unspecified decision | fallback within 2 s; `degraded` | torture |
| 15-TC-03 | Canary strings in source | absent from the captured request | security |
| 15-TC-04 | Wrong server certificate; expired device certificate | refused | security |
| 15-TC-05 | Mediator allows a locally denied, non-decidable rule | stays denied | security |
| 15-TC-06 | Patch for different content or outside workspace | discarded | security |
| 15-TC-07 | Mediator down under load | circuit opens; later requests skip the wait | stress |
| 15-TC-08 | Escalation not configured | behavior identical to plan 06 | smoke |

## Tasks
1. **Summarizer:** TC-03.
2. **Client with deadline and circuit breaker** against `mock-mediator`: TC-01, 02, 07, 08.
3. **Device enrollment and certificate storage:** `docs/adr/0004-identity.md` first; TC-04.
4. **Response validation:** TC-05, 06.

This plan ships the client, the contract and the mock. The mediator service is plan 20.
Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Symbol names in the summary reveal design | org-configurable node-kind-only mode; documented |
| Assistant hook timeouts shorter than 2 s | per-surface deadline below the host's limit |

## Done when
The golden escalation works against the mock and the same repo behaves correctly with the
mock stopped.
