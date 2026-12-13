# ADR 0001: Rust on the workstation, Go for server APIs

**Status:** Rust confirmed 2026-12-13; Go for servers recommended, awaiting confirmation.

**Context.** Hooks have a 10 ms target; the engine needs Tree-sitter, a Wasm sandbox and
SQLite; one static binary serves as daemon, CLI and hook shim. The server side is network
APIs, and the existing scraper is Go and Python.

**Decision.** Rust under `src/`. Go under `server/`, added with the first server plan.
`contracts/` (protos, JSON schemas) is the only shared source; types are generated or checked
against it in both languages.

**Alternative.** Rust everywhere: one toolchain and shared types, but slower for the teams
writing server APIs.
