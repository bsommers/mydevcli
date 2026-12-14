# 22: Web console user interface

**Depends:** 17 (API) or its mock; can start once task 1 is done · **Class:** optional ·
**Interfaces:** IF-10 (client), IF-09

## Goal
A modern web UI over the console API that a platform or frontend team can restyle or replace
without touching any backend.

## The replacement boundary
The only contract is `contracts/openapi/console-v1.yaml`. The UI is a static bundle in
`web/console/`. No endpoint exists only for this UI, no server renders HTML, and no business
rule (health, breaker, authorization) lives in the browser. A different UI that passes the
acceptance suite is a full replacement.

## Stack (the default, replaceable)
TypeScript, React, Vite; shadcn/ui components on Tailwind CSS, copied into the repo so they can
be edited or swapped; TanStack Router, Query and Table; shadcn charts (Recharts); React Flow
for the topology and lineage graphs; an API client generated from the OpenAPI file. Pin current
major versions at implementation time.

## Design and platform guidance
As researched 2026-12-13; re-check at implementation.

- **Modern Web Guidance** (Chrome for Developers, 1.0 announced 2026-11-10): install with
  `npx modern-web-guidance@latest install` and follow its guides; prefer platform HTML and CSS
  over custom JavaScript, and Baseline features.
- **Material Design 3** as design guidance only: color roles, type scale, spacing, motion and
  window size classes for adaptive layout, mapped onto the shadcn CSS variables. Google's
  Material Web library is reported to be in maintenance mode, so it is not the component
  library.
- **Core Web Vitals**, 75th percentile: LCP 2.5 s or less, INP 200 ms or less, CLS 0.1 or less.
- **Accessibility:** WCAG 2.2 AA, full keyboard use, light and dark, reduced motion. Status is
  never shown by color alone.

All color, radius, type and spacing tokens live in one theme file.

## Screens
| Screen | Data | Actions |
|---|---|---|
| Fleet | `/fleet/summary` | filter by version, status |
| Topology | `/topology` | inspect a link's health |
| Rules | `/rules`, `/rules/{id}/health` | propose a mode change (through plan 16's API) |
| Capabilities | `/capabilities` | view lifecycle and ownership |
| Lineage | `/lineage/{ref}` | walk the graph; table view of the same data |
| Plumbing | `/v1/system/plumbing` | local mode: this machine only |

The same bundle serves `mcli console --local` (plan 17) with the screens its API lacks hidden.

## Constraints
G3, G5, G10. No third-party scripts, fonts or analytics at runtime; strict Content Security
Policy. All strings from the API are rendered as text. Sign-in is the organization's OIDC; the
server enforces roles.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 22-TC-01 | Every screen against the mock: data, empty, error, slow | each state shown | integration |
| 22-TC-02 | Acceptance journeys, located by role and name | pass on this or a replacement UI | system |
| 22-TC-03 | Automated accessibility scan and keyboard-only journeys | no serious violations | system |
| 22-TC-04 | Rule message containing markup or script | shown as text | security |
| 22-TC-05 | Viewer without the role | no action controls; server refuses anyway | security |
| 22-TC-06 | 5,000 rows and a 1,000-node graph | vitals budget held | perf |
| 22-TC-07 | Network capture of a full session | only the console origin and the identity provider | security |
| 22-TC-08 | Build from a clean checkout with the lockfile | reproducible; no network in tests | integration |

## Tasks
1. **`console-v1.yaml`** and a mock in `mcli-mocks`, shared with plan 17: TC-01.
2. **Shell:** theme tokens, navigation, adaptive layout, auth: TC-03, 05.
3. **Screens**, one at a time, Plumbing and Rules first: TC-01, 02, 04.
4. **Graphs** with table equivalents: TC-06.
5. **Gate:** typecheck, lint, unit and Playwright stages in `scripts/verify.sh`, skipped with a
   visible notice when Node is absent: TC-07, 08.
6. **`web/console/README.md`:** how to re-theme, swap components, or replace the whole app.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| npm supply chain | lockfile, few dependencies, audit in CI, no install scripts |
| Dashboard used to rank developers | aggregate by rule and repo (plan 17) |

## Done when
The journeys pass against the mock and the real API, and changing the theme file alone
re-brands the UI.
