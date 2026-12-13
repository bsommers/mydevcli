# mydevcli

A local-first developer tool that applies signed security and pattern packs to git and AI
coding assistant workflows: a `mcli` CLI and a `mcli-agent` daemon, with optional upstream
services. Source design: `spec/mcli.md`. Build plan: `plans/`.

**Status:** plan 01 (base) built: core types, the `~/.mcli` layout, and `mcli paths`. No daemon or hooks yet.

## Layout

| Path | Holds |
|---|---|
| `spec/` | original design export (input to the plans) |
| `plans/` | refined, numbered build plan; start at `plans/README.md` |
| `src/` | Rust workspace crates |
| `tests/` | test tiers, wired into crates through `[[test]]` entries |
| `scripts/verify.sh` | test runner; reports land in `target/verify/` |
| `docs/` | getting started and architecture decisions |
| `input/`, `output/` | untracked source material and generated artifacts |

## Getting Started

Needs a stable Rust toolchain with `rustfmt` and `clippy`.

```bash
scripts/verify.sh --quick
cargo run -q -p mcli-cli -- paths
```
