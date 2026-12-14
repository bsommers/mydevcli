<p align="center"><img src="docs/assets/banner.svg" alt="mcli" width="100%"></p>

# mydevcli

A local-first developer tool that will apply signed security and pattern packs to git and AI
coding assistant actions: a `mcli` CLI and a `mcli-agent` daemon, with optional upstream
services.

**Status: early.** Plans 01 (base) and 02 (contracts) of 20 are built. There is **no daemon,
hook or rule engine yet**, so nothing is checked or blocked today.

## What works today

- `mcli paths`: shows where mcli will keep its state.
- Versioned contracts (JSON Schema, OpenAPI, protobuf) with a golden-path example.
- `mcli-conformance`: checks packs, capability manifests and telemetry events.
- `mcli-mock`: stand-in registry, MCP Forge and mediator with fault injection.

![Architecture: built and planned parts](docs/diagrams/architecture.svg)

## Getting Started

Needs Linux or macOS, [rustup](https://rustup.rs) (the toolchain is pinned in
`rust-toolchain.toml`) and a C linker.

```bash
git clone https://github.com/bsommers/mydevcli && cd mydevcli
scripts/verify.sh --quick
cargo run -q -p mcli-cli -- paths
```

Full steps: [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md).

## Commands

| Command | Does |
|---|---|
| `mcli paths [--json]` | show the state layout |
| `mcli-conformance [--json] validate-pack <dir>` | check a pack directory |
| `mcli-conformance [--json] validate-plugin <file>` | check a capability manifest |
| `mcli-conformance [--json] validate-telemetry <file>` | check a telemetry event |
| `mcli-mock <mediator\|registry\|mcp-forge> [--listen --fault --delay-ms]` | run a stand-in service |

Flags, environment and exit codes: [docs/running.md](docs/running.md).

## Documentation

| Read | For |
|---|---|
| [Documentation hub](docs/README.md) | everything, in reading order |
| [Examples](docs/examples.md) | recipes with real output |
| [User guide](docs/user-guide.md) | tasks, reference, troubleshooting |
| [Architecture](docs/architecture.md) | crates, data flow, limits |
| [Build plan](plans/README.md) | what comes next |

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
