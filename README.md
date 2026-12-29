<p align="center"><img src="docs/assets/banner.svg" alt="mcli" width="100%"></p>

# mcli

**`mcli` is meant to be easy: install it once, keep working as you do now, and hear from it only
when something needs you.**

It is meant to be the front door to software factories: the main way you use them, whether the
factory is dim, dark or something else, at any autonomy level from 1 to 5.

> **Status: early.** Git and Claude Code can be wired to a local agent, but no rules exist yet, so
> every checked request is allowed. Nothing is enforced today.

## The short version

- **Install once** (partly built). `mcli bootstrap` connects git and Claude Code, and
  `mcli uninstall` removes it. Other assistants are not wired.
- **Keep working.** Same editor, same git commands, same assistant. A clean change passes
  without a word.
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
| Works today | `mcli bootstrap`, `uninstall`, `doctor` and the git and Claude Code hooks they install; `mcli check`, the same verdict before you commit, `mcli remediate`, which applies the offered patches to the worktree, and `mcli explain <rule-id>`, why a rule is in force, and `mcli commit` / `mcli push`, which check and then run git, `mcli scan`, which judges every tracked file, `mcli test`, which runs the repository's tests, and `mcli report`, an account of what was observed here ([gaps](plans/24-lifecycle-verbs.md)); the local agent (`mcli agent start\|stop\|status`); local telemetry (`mcli stats`, `mcli telemetry`), sent nowhere unless configured; `mcli config`, which can only tighten rules on a machine or repository, and `mcli org`, a signed organisation bundle that may loosen them and approve MCP servers, Linux only ([gaps](plans/08-config-hot-reload.md)); `mcli pattern inject` and `mcli mcp serve`, the MCP server `bootstrap` registers in Claude Code ([gaps](plans/09-mcp.md)); `mcli lineage <file\|commit>`, from what was observed on this machine ([gaps](plans/13-lineage.md)); a concept registry and versioned contracts; `mcli-conformance` (shape checks, no signatures), `mcli-mock` (stand-in services) |
| Limits | no rules yet, so checked requests are allowed; only Claude Code and git are wired; verified on Linux and in macOS CI, never on a developer's Mac; never run against a live Claude Code session; hooks can be bypassed |
| Planned | rule engine, signed packs, other assistants and IDEs, the other lifecycle verbs |
| Progress | plans 01-05 and part A of 14 are built, of 25; see the [build plan](plans/README.md) |

## How it is put together

![Architecture](docs/diagrams/architecture.svg)

Built and planned parts are explained in [Architecture](docs/architecture.md).

## Getting Started

This builds what exists today. Needs Linux (macOS is untested locally),
[rustup](https://rustup.rs) (the toolchain is pinned in `rust-toolchain.toml`), git 2.31 or newer
and a C linker.

```bash
git clone https://github.com/bsommers/mydevcli && cd mydevcli
scripts/verify.sh --quick
cargo install --locked --path src/mcli-cli
mcli bootstrap --dry-run    # shows what it would change in your git and Claude Code settings
mcli bootstrap && mcli doctor
```

`mcli uninstall` undoes it.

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
