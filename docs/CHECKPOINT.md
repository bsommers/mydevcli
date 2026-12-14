# Checkpoint (2026-12-13)

- **Done:** plans 01 and 02 pushed to public `bsommers/mydevcli`, CI green; licence and docs
  pushed. Reconciled with `spec/forge_ecosystem_build_specification.md` (approved): spec
  corrections D17-D23 in `plans/README.md`, plans updated, new plans 21 (OTel collection),
  22 (console web UI), 23 (VS Code, JetBrains); pack contract extended and `mcp.tool_invoked`
  added. `scripts/verify.sh` 12/12 locally.
- **Also done:** docs refocused on developer experience first, architecture second;
  diagrams from `scripts/render-graphics.py` (hand-laid; keep in step with `architecture.mmd`).
- **Not done:** an uncommitted plan 03 skeleton is in the working tree (`src/mcli-agent/`, four
  test stubs, `Cargo.toml`, `Cargo.lock`); it was never built. No collector config. `scripts/examples.sh` is not in CI.
- **Next:** plan 03: build the skeleton, then parallel subagents for combine, server and
  lifecycle, auth and paths, evaluator host; health report and `mcli agent` commands last.
- **Decided:** product `mcli`; "TIP" = AICL; this repo builds workstation and server; scraper is
  Go and Python; LeanIX adapter server side; PostgreSQL; licence Apache-2.0.
- **Open:** Go for server APIs (O2, recommended, unconfirmed); O3, O4, O5 in `plans/README.md`.
