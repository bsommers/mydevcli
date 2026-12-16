# mcli User Guide

[← Project README](../README.md)

## Table of Contents
- [Getting Started](#getting-started)
- [Examples & Visual Walkthroughs](#examples--visual-walkthroughs)
- [Reference](#reference)
- [Troubleshooting & FAQ](#troubleshooting--faq)

## Getting Started

Follow [GETTING_STARTED.md](GETTING_STARTED.md): prerequisites, build, verify, first run.

## Examples & Visual Walkthroughs

[examples.md](examples.md) has six recipes. `scripts/examples.sh` runs them all.

| I want to | Recipe |
|---|---|
| see where state lives | [1](examples.md#1-where-state-lives) |
| check a pack I wrote | [2](examples.md#2-validate-a-pack), [3](examples.md#3-read-the-findings) |
| check what a telemetry event may contain | [4](examples.md#4-telemetry-cannot-carry-paths) |
| develop against a missing service | [5](examples.md#5-run-a-mock-registry), [6](examples.md#6-inject-faults) |

## Reference

- Flags, environment variables, exit codes: [running.md](running.md)
- Starting and stopping the agent: [running.md](running.md#agent-daemon)
- Git and Claude Code hooks: [running.md](running.md#hooks)
- Local telemetry: [running.md](running.md#telemetry)
- Organisation configuration, for publishers, administrators and developers:
  [running.md](running.md#organisation-configuration)
- Pack and lock formats: [contracts.md](contracts.md)

## Troubleshooting & FAQ

| Message | Cause | Remedy |
|---|---|---|
| `MCLI_HOME must be an absolute path` | relative `MCLI_HOME` or `HOME` | use an absolute path |
| `cannot locate the mcli home directory` | `HOME` unset | set `MCLI_HOME` |
| `socket path is N bytes; the limit is ...` | Unix sockets allow 107 bytes (103 on macOS) | set a shorter `MCLI_HOME` |
| `mcli agent status` exits 3 | the agent is not running | `mcli agent start`; see `<mcli home>/run/agent.log` |
| `mocks listen on loopback only` | `--listen` is not loopback | use `127.0.0.1` |
| `is missing or outside the pack` | a referenced file is absent or a symlink leaves the pack | keep files inside the pack |

**Something is wrong with the hooks.** Run `mcli doctor`; each failure names the fix.

**Does mcli block my commits?** Not on a rule: none exist yet. After `mcli bootstrap`, a hook can
still block if it fails itself, or cannot get an answer in a workspace classed as critical.

**Does anything leave my machine?** Not unless you configure telemetry export
([telemetry](running.md#telemetry)). Otherwise `mcli`, the agent and `mcli-conformance` make no
network calls.
