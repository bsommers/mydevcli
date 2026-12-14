# 17: Console, rule health, release

**Depends:** 05, 16, 21 (local console needs only 05) · **Class:** optional · **Interfaces:** IF-10

## Goal
Fleet and local visibility, a guarded rule-health breaker, and installable releases.

## Contracts
The aggregation API and breaker are Go (`server/console`); the local console is Rust.

- `GET /v1/console/topology`, `/fleet/summary`, `/rules/{rule_id}/health`,
  `/lineage/{ref}`, `/capabilities`.
- `mcli console --local`: read-only page on `127.0.0.1` over `/v1/system/plumbing` and
  `/v1/lineage/*`, with a one-time token and `Host`/`Origin` checks.
- `pub fn breaker(stats: &RuleStats, policy: &BreakerPolicy) -> Option<ModeProposal>;` uses
  bypass rate and p95 with a minimum sample and distinct-developer count.

The web user interface is plan 22; this plan serves the API and, locally, plan 22's bundle.
Fleet data comes from plan 21's store. API responses: p95 under 250 ms.

Breaker defaults, all configurable: bypass or revert rate over 15%, or p95 latency over 50 ms.
A revert is an applied patch whose change is undone in a later evaluation of the same file.
Releases include signed self-update of the agent, verified before it replaces the binary.

## Constraints
G3, G5, G10. The breaker acts only on `downgradable` rules; for others it raises an alert for
a human. Console actions go through the plan 16 mutation API with its authorization.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 17-TC-01 | One developer generates thousands of bypasses | no downgrade | security |
| 17-TC-02 | Broad spike on a downgradable and a non-downgradable rule | proposal to shadow / alert only | unit |
| 17-TC-03 | Local console from a cross-origin page or rebinding host | refused | security |
| 17-TC-04 | Fleet API without role | refused; no per-developer data to unauthorized roles | security |
| 17-TC-05 | Upgrade daemon with requests and an MCP session open | drained; no lost decisions | torture |
| 17-TC-06 | Install, upgrade, rollback, uninstall from release artifacts | each passes `doctor` | system |
| 17-TC-07 | Tampered release artifact | installer refuses | security |

## Tasks
1. **Local console:** TC-03.
2. **Aggregation backend** over the collector's data: TC-04.
3. **Breaker:** TC-01, 02.
4. **Release:** signed binaries for Linux and macOS (x86-64, arm64), SBOM, installer,
   graceful upgrade: TC-05, 06, 07.
5. **Docs:** getting started, running offline, writing a pack, adding a provider, what is and
   is not enforced.

Verify: `scripts/verify.sh`, plus the release checklist in `docs/release.md`.

## Threats
| Risk | Mitigation |
|---|---|
| Console used to rank individual developers | aggregate by rule and repo; pseudonymous ids; role-gated detail |

## Done when
A new user installs from a release, bootstraps, and sees their hooks in the local console.
