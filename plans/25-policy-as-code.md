# 25: Policy-as-code: dependencies, vulnerabilities, waivers

**Depends:** 06, 07, 14 part A, 24 · **Class:** core · **Interfaces:** IF-01, IF-02

## Goal
Dependency scanning, vulnerability scanning and waivers are handled by policy-as-code, with
manual override as each policy allows. The policies themselves are specified later and can be
changed without changing `mcli`. Each policy is a tier 4 artifact informed by tier 3 domain
ontologies (`docs/adr/0007-ontology-grounding.md`). **Nothing here is built.**

## Contracts
The policy language is open (O-25.1), so these fix only what any language must give. New
schemas go in `contracts/`, versioned (G10).

| Thing | Carries |
|---|---|
| Policy | id, version, concepts (G14), what it checks, severity and mode, whether manual override is allowed and on what conditions |
| Dependency | ecosystem, name, version, the manifest or lock file it came from |
| Finding | a plan 24 finding, plus policy id and version, the dependency and, if any, the advisory |
| Waiver | policy and finding it overrides, reason, agent and on whose behalf, anything else the policy requires |

```rust
pub trait PolicyEngine { fn evaluate(&self, input: &PolicyInput) -> Result<Vec<Finding>, PolicyError>; }
```
The port lives in `mcli-domain` (G13). Policies arrive signed, like packs (plan 07, G4).

## Behaviour
- Findings appear through the plan 24 verbs (`check`, `scan`, `explain`, `report`). No new verb.
- A waiver applies only if the signed policy allows override and every condition is met.
  Otherwise the finding stands and the reason is reported. A repo or local file cannot widen
  what a policy allows (G3).
- A waived finding stays visible, marked as waived, with its waiver.
- Missing or stale vulnerability data, an unreadable manifest or an unsupported ecosystem is
  listed in `degraded` (G6), never reported as clean.
- Hook decisions use local data only (G1). Source and paths do not leave the machine (G5).

## Constraints
G1, G3, G4, G5, G6, G7, G9, G12, G13, G14, G15. Each evaluation and each waiver is a PROV-O
record naming the policy version, the data used, and the agent and on whose behalf.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 25-TC-01 | Same inputs, policies and data, twice | byte-identical findings | unit |
| 25-TC-02 | Changed signed policy, same binary | new decision, new policy version recorded | integration |
| 25-TC-03 | Unsigned or tampered policy | not applied; last good stays; reported | security |
| 25-TC-04 | Waiver where the policy allows it and conditions hold | finding marked waived, does not block | system |
| 25-TC-05 | Waiver where override is not allowed or a condition fails | finding stands, reason shown | security |
| 25-TC-06 | Repo file or local config tries to widen override | ignored and reported | security |
| 25-TC-07 | Same content through `check`, `scan` and a hook | same findings and decision | system |
| 25-TC-08 | No or stale vulnerability data; bad manifest; unknown ecosystem | `degraded`, not clean | integration |
| 25-TC-09 | Very large or hostile lock file | bounded memory and time; reported | torture |
| 25-TC-10 | `report --json` after a waiver | finding, waiver, both agents; no paths or raw identities | security |

## Tasks
1. **Settle O-25.1 and O-25.2**, recorded as an ADR.
2. **Contracts** and fixtures.
3. **`PolicyEngine` port** and signed policy loading: TC-01..03.
4. **Dependency inventory** from manifests and lock files: TC-09.
5. **Vulnerability matching** against local data: TC-08.
6. **Waivers**: TC-04..06, 10.
7. **Wire into the verbs:** TC-07.

New test files go in `tests/<tier>/` with a `[[test]]` entry. Verify: `scripts/verify.sh`.

## Open questions
| # | Question | Needed by |
|---|---|---|
| O-25.1 | Which policy language? | task 2 |
| O-25.2 | Where does vulnerability data come from, and how does it reach the workstation? | task 5 |
| O-25.3 | How is a waiver entered and where is it kept? Does "manual" override need a person, or may an assistant apply it for them where the policy allows? | task 6 |

The policies themselves are to be specified later.

## Threats
| Risk | Mitigation |
|---|---|
| Waivers used to silence real findings | only as the signed policy allows; visible and attributed |
| Stale data read as "no vulnerabilities" | data age reported; `degraded` |
| Clean result read as "secure" | output lists the policies that ran and what was skipped |

## Done when
A signed policy, changed without a new `mcli` build, changes what `check` and `scan` report; a
permitted waiver works and a forbidden one does not; both are in the provenance record.
