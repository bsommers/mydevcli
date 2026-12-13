# 12: Scraper/differ adapter and drift hook

**Depends:** 10 · **Class:** optional · **Interfaces:** IF-01, IF-05, IF-07

## Goal
The existing scraping and differencing tool runs behind an adapter that proposes candidate
pack changes with lineage, and a local hook reports schema drift.

The tool is written in Go and Python. **Blocked on O4:** its source location, invocation and
output and lineage format are not yet known. Task 1 resolves that; do not design around guesses. The spec places this in Q1; it can start once 10
is done, or earlier as a standalone MCP server registered in plan 09.

## Contracts
```jsonc
// adapter output: CandidateChange
{ "source":{"url":"..","section":"..","content_sha256":"..","fetched_at":".."},
  "baseline_sha256":"..",
  "changes":[{"kind":"added|removed|changed","breaking":true,"summary":".."}],
  "proposed_diff":"..", "domains":[".."], "prov":{"@graph":[]} }
```
`pub trait SpecDiffer { fn diff(&self, old: &Doc, new: &Doc) -> Result<Vec<Change>, DiffError>; }`
for local OpenAPI, Terraform and database schema drift against a baseline recorded in the lock.

## Constraints
G3, G5, G9. The tool never writes to `mcli.lock`, a workspace or an active pack: output is a
proposal that a human merges. Scraped text is untrusted. Fetching has an allow-list of hosts,
refuses private address ranges, and caps size.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 12-TC-01 | Adapter output on sample documents | validates; lineage complete | integration |
| 12-TC-02 | Formatting-only change | no semantic change | unit |
| 12-TC-03 | Removed field, narrowed type, lowered TLS minimum | flagged breaking | unit |
| 12-TC-04 | Redirect to an internal address; huge or malformed document | refused or bounded | security |
| 12-TC-05 | Document containing instructions to an AI | carried as quoted data only | security |
| 12-TC-06 | Tool crashes or hangs | adapter times out; agent unaffected | torture |
| 12-TC-07 | Drift check on the golden schema | p95 under 10 ms, else moved out of the sync path | perf |

## Tasks
1. **Assessment:** read the tool (checkout under `input/`), record which parts are Go and which Python, licence, inputs,
   outputs, lineage format and network behavior in `docs/scraper-assessment.md`.
2. **Adapter** as a sandboxed subprocess with a capability manifest in `shadow`: TC-01, 06.
3. **Fetch guard:** TC-04, 05.
4. **Drift evaluator** registered with plan 06's host: TC-02, 03, 07.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Auto-generated rules are wrong or hostile | proposals only; human review; signed release as usual |

## Done when
A changed source document yields a reviewable proposal whose lineage names the section it
came from.
