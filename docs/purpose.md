# Purpose

[← Documentation](README.md)

## Problem

AI coding assistants and developers change code faster than review can apply an
organization's security and design rules. `mcli` is meant to apply those rules where the
change happens, on the workstation, before it lands, and to keep working offline.

It has two aims, in this order:

1. **[One easy developer experience](developer-experience.md).** Install once, keep working as
   before, get help only when needed. Tooling, ontology, extensibility and integration stay
   behind the scenes.
2. **[An architecture that supports it](architecture.md).** A thin local surface and one agent,
   with optional parts and upstream services that can be added or dropped.

Both are largely design today; see the status in each.

This rests on the design input in `spec/mcli.md`. No measurements of the problem exist yet.

## Goals

These are design constraints from [the build plan](../plans/README.md#global-constraints).

| Goal | Enforced today? |
|---|---|
| No hook decision waits on the network | no hooks yet |
| Repo files and local settings can only tighten signed org rules | no (plans 07, 08) |
| Unsigned packs are never loaded | no (plan 07) |
| Source code, paths and raw identities stay out of telemetry | schema rejects them; no emitter yet |
| Same inputs give byte-identical decisions | no engine yet |
| mcli never commits or edits the git index | no git integration yet |

## Security boundaries today

| Threat | Control | Where |
|---|---|---|
| Another local user plants `~/.mcli` | ownership and mode checks, `0700` state directories | `mcli-core` |
| Hostile document exhausts memory or CPU | 8 MiB size limit, depth 64, pre-parse depth scan | `mcli-contracts` |
| Pack reads files outside itself | relative paths only, no `..`; symlinks resolved and checked | `mcli-contracts`, `mcli-conformance` |
| Test services reachable from the network | mocks refuse non-loopback addresses | `mcli-mocks` |

`mcli-conformance` checks the shape of a pack. It does **not** verify signatures, and passing
it does not make a pack trustworthy.
