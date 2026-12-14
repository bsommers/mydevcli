<p align="center"><img src="docs/assets/banner.svg" alt="mcli" width="100%"></p>

# mcli

**`mcli` is meant to be easy: install it once, keep working as you do now, and hear from it only
when something needs you.**

> **Status: early. That experience is mostly planned, not built.** Nothing is checked or blocked today.

## The short version

- **Install once** (planned). One setup step connects git and your AI assistant, and one step
  removes it.
- **Keep working** (planned). Same editor, same git commands, same assistant. A clean change
  passes without a word.
- **Help when needed** (planned). A problem gets a plain reason and, where possible, a fix as a
  diff. A commit is blocked, never edited for you.

**What you should never have to think about:** fetching and verifying rules, keeping them
current, wiring up tools, ontologies, audit history, or which upstream service is involved. It
runs behind `mcli`, and your local checks are designed to work offline.

![The planned developer experience](docs/diagrams/developer-experience.svg)

More: [the developer experience](docs/developer-experience.md).

## Status

| | |
|---|---|
| Works today | `mcli paths`, the local agent daemon (`mcli agent start\|stop\|status`; no rules yet, so it allows everything), versioned contracts, `mcli-conformance` (pack and message shape checks, no signatures), `mcli-mock` (stand-in services) |
| Planned | setup, git and assistant hooks, rule engine, signed packs, everything above |
| Progress | plans 01-03 of 23 are built; see the [build plan](plans/README.md) |

## How it is put together

![Architecture](docs/diagrams/architecture.svg)

Built and planned parts are explained in [Architecture](docs/architecture.md).

## Getting Started

This builds what exists today. Needs Linux or macOS, [rustup](https://rustup.rs) (the toolchain
is pinned in `rust-toolchain.toml`) and a C linker.

```bash
git clone https://github.com/bsommers/mydevcli && cd mydevcli
scripts/verify.sh --quick
cargo run -q -p mcli-cli -- paths
```

Full steps: [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md). Commands, flags and exit codes:
[docs/running.md](docs/running.md).

## Documentation

| Read | For |
|---|---|
| [Developer experience](docs/developer-experience.md) | what using `mcli` should feel like |
| [Architecture](docs/architecture.md) | the system that supports it |
| [Documentation hub](docs/README.md) | reference, examples, user guide, decisions |
| [Build plan](plans/README.md) | what comes next |

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
