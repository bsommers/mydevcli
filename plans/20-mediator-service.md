# 20: AICL mediator service

**Depends:** 02, 15 · **Class:** server · **Interfaces:** IF-04

## Goal
A Go implementation of `mcli.mediation.v1.Mediator` that runs pluggable reviewers under a
deadline and returns one decision.

## Contracts
`type Reviewer interface { ID() string; Review(ctx, *MediationRequest) (Verdict, error) }`.
Combination uses README decision severity. Layout `server/mediator`.

## Constraints
G5, G7, G11. Deterministic rule reviewers first. A model-backed reviewer is advisory until
separately approved, and its output can tighten a verdict but not produce `ALLOW` on its own.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 20-TC-01 | Golden escalation from the Rust agent | decision and attestation recorded | system |
| 20-TC-02 | One reviewer hangs or errors | answer within deadline; marked partial | torture |
| 20-TC-03 | No reviewers, or all fail | error, so the agent applies its fallback | integration |
| 20-TC-04 | Unauthenticated or wrong device certificate | refused | security |
| 20-TC-05 | Request text posing as instructions to a model reviewer | verdict not loosened | security |
| 20-TC-06 | Sustained load | p95 under 2 s, bounded memory | stress |

## Tasks
1. **Server, mTLS and combination:** TC-03, 04.
2. **Reviewer host with deadlines:** TC-02, 06.
3. **One rule-based reviewer, end to end:** TC-01, 05.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| "Multi-agent orchestration" in the spec is undefined | ship the reviewer seam and one reviewer; add reviewers only with a named owner |

## Done when
The golden escalation passes against this service and against the mock.
