# Checkpoint (2026-12-13)

- **Done:** plans 01 and 02 pushed to public `bsommers/mydevcli`, CI green; licence and docs
  pushed. Reconciled with `spec/forge_ecosystem_build_specification.md` (approved): spec
  corrections D17-D23 in `plans/README.md`, plans updated, new plans 21 (OTel collection),
  22 (console web UI), 23 (VS Code, JetBrains); pack contract extended and `mcp.tool_invoked`
  added. `scripts/verify.sh` 12/12 locally.
- **Also done:** docs refocused on developer experience first, architecture second;
  diagrams from `scripts/render-graphics.py` (hand-laid; keep in step with `architecture.mmd`).
- **Since:** ADR 0005; plan 03 built with parallel subagents, reviewed and fixed. Founding
  principles added to `plans/README.md` (G14, G15); ADR 0007 (proposed, four-tier ontology),
  plan 14 now core, plan 24 (verbs), `docs/harness-support.md`. Committed and pushed.
- **Not done:** owner questions on ontology and verbs; leaked-worker restart; golden fixtures
  need keyed hashes and `actedOnBehalfOf`; collector config; `scripts/examples.sh` not in CI.
- **Next:** plan 14 part A contract fields (before v1 freeze); then plans 04 and 05.
- **Decided:** product `mcli`; "TIP" = AICL; this repo builds workstation and server; scraper is
  Go and Python; LeanIX adapter server side; PostgreSQL; licence Apache-2.0.
- **Open:** Go for server APIs (O2, recommended, unconfirmed); O3, O4, O5 in `plans/README.md`.
