# Developer experience

[← Documentation](README.md)

`mcli` should feel like one quiet tool. Tooling, ontology, extensibility and integrations stay
behind it.

**Status: this page describes the design, and only part of it is built.** `bootstrap`,
`uninstall`, `doctor`, the git and Claude Code hooks, the [agent](running.md#agent-daemon), and
local `stats` and `telemetry` exist. There are no rules yet, so every checked request is allowed
and the Fix and Stop outcomes below cannot happen through rules. Only Claude Code and git are
wired; Linux is verified, macOS is not; nothing has been run against a live Claude Code session.
The links point to the plan for each part.

![The planned developer experience](diagrams/developer-experience.svg)

## A day in the life

1. **Once.** You run the setup step (`bootstrap`, built). It connects git and Claude Code, keeps
   the hooks your repo already had, and backs up what it changes
   ([plan 04](../plans/04-shims-bootstrap.md)).
2. **Morning.** You open a repo and work. There is nothing to start by hand (a hook starts
   the agent); updating rules is planned.
3. **Your assistant writes code.** The same rules apply to its actions as to yours. If it
   writes something a rule can fix, it gets the diff back
   ([plan 06](../plans/06-rule-engine.md)).
4. **You need an approved pattern.** You, or your assistant, ask for it and it is added the
   same way every time ([plan 09](../plans/09-mcp.md)).
5. **You commit.** Usually nothing happens. If a rule objects, the commit is blocked and you
   see why, with a diff where one is safe. You decide whether to apply it.
6. **Later you wonder why.** You ask where a file or finding came from
   ([plan 13](../plans/13-lineage.md)).

## Verbs by role

One small set of verbs follows each role's lifecycle
([plan 24](../plans/24-lifecycle-verbs.md)). **Only `bootstrap` can be run today; the rest are
planned.**
Packs add rules and patterns behind these verbs, not new verbs. Dependency and vulnerability
scanning and waivers are planned as policy-as-code, with manual override where a policy allows
it ([plan 25](../plans/25-policy-as-code.md)).

| Role | Verbs (planned) | Typical use |
|---|---|---|
| Developer | bootstrap (built), check, remediate, test, commit, push, explain | set up once; check and fix a change, then send it |
| Engineer | the developer's, plus scan | the same, and find problems across a whole repo |
| Architect | check, scan, report, explain | see whether code follows the approved patterns |
| Enterprise architect | scan, report, explain | see technology choices and drift, with their sources |
| Security engineer | scan, remediate, check, report, explain | find weaknesses, fix what is safe, keep the evidence |

Publishing and pinning rules (packs, lock, sync), the capability catalog and lineage keep their
own commands.

You or your AI assistant may run any verb, including commit and push. Those run all your repo's
hooks and never use `--no-verify` or force. Hooks and shims never commit or change the git index
on their own, and the history records which agent acted on whose behalf.

## The three outcomes

| What happens | What you see |
|---|---|
| **Pass** | nothing; your command or assistant carries on |
| **Fix** | the reason and a diff. At commit time the commit is blocked; a hook never edits your commit or the git index |
| **Stop** | a refusal with a reason, for example an assistant reading a secrets file or calling an unapproved tool server |

New rules are meant to start by only recording (`shadow`), then warning, before they can block.
Anything skipped, such as a check that could not run, is reported rather than hidden.
Escalating hard cases to an upstream reviewer is optional and comes later
([plan 15](../plans/15-aicl-mediation.md)).

## What is hidden, and where it lives

| You do not manage | Behind the scenes | Plan |
|---|---|---|
| Hook and assistant wiring | thin shims that hold no policy | [04](../plans/04-shims-bootstrap.md) |
| A background service | `mcli-agent` on a local socket | [03](../plans/03-agent-hook-api.md) |
| Code analysis and fixes | Tree-sitter and Wasm rules | [06](../plans/06-rule-engine.md) |
| Getting and trusting rules | signed packs, verified and pinned | [07](../plans/07-packs-and-lock.md) |
| Configuration and reloads | layers that can tighten org rules, never loosen them | [08](../plans/08-config-hot-reload.md) |
| Tool integrations | one local MCP server with approved tools only | [09](../plans/09-mcp.md) |
| Adding capabilities | a registry of versioned capabilities | [10](../plans/10-capability-registry.md) |
| Enterprise architecture and document sources | optional adapters that can be swapped or dropped | [11](../plans/11-ea-mediation.md), [12](../plans/12-ingest-drift.md) |
| Audit history | provenance recorded as you work | [13](../plans/13-lineage.md) |
| Ontologies | compiled into simple rule tables; you see domain words and code | [14](../plans/14-ontology-projection.md) |
| Editor support | thin VS Code and JetBrains extensions | [23](../plans/23-ide-extensions.md) |

The system that carries this is described in [Architecture](architecture.md).

## Escape hatches

Easy also means you can see what it did and get out of the way.

| Need | Way out |
|---|---|
| Skip a check once | planned: set `MCLI_BYPASS_REASON`; git hooks only, only for rules marked bypassable, always recorded |
| See which setting applies | planned: `config explain` |
| Something is broken | `doctor` says what is wrong and which command fixes it |
| The agent is down | a hook tries to start it, then warns or blocks by workspace class (default: warns) |
| See what would leave the machine | `mcli telemetry show`; export is off until configured |
| Remove it | `mcli uninstall` restores your previous configuration, keeping your later edits |

Limits: hooks are guardrails, not a security boundary. `git commit --no-verify`, or an assistant
with hooks turned off, goes around them, so CI needs to run the same rules. A repo that sets its
own `core.hooksPath` is not covered until fixed; `mcli doctor` reports the repository it is run in.
