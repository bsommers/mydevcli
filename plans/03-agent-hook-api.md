# 03: Agent daemon and hook API

**Depends:** 02 · **Class:** core · **Interfaces:** IF-06, IF-09

## Goal
`mcli-agent` serves the hook API and health report on `~/.mcli/run/mcli.sock`, with a
pluggable evaluator that initially allows everything.

## Contracts
```rust
pub trait Evaluator: Send + Sync {
    fn id(&self) -> &str;
    fn evaluate(&self, req: &HookEvalRequest, ctx: &EvalContext) -> Result<Vec<Finding>, EvalError>;
    fn health(&self) -> ComponentHealth;
}
pub struct EvalContext { pub deadline: Instant, pub snapshot: Arc<PolicySnapshot> }
pub fn combine(findings: &[Finding], snapshot: &PolicySnapshot) -> HookEvalResponse; // pure
```
CLI: `mcli agent start|stop|status [--foreground]`. The daemon is the same binary as the CLI.

## Constraints
G1, G2, G6, G7, G11, G13. Socket 0600 inside a 0700 dir; the peer's user id must equal ours. An
evaluator that errors, panics or overruns yields its rules' `on_unavailable` result and a
`degraded` entry. No TCP listener in this plan.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 03-TC-01 | Valid request, no rules | `allow`, echoes `request_id` | smoke |
| 03-TC-02 | Bad JSON, wrong `api_version`, relative root, oversize body | 400 or 413, daemon stays up | integration |
| 03-TC-03 | Peer with another user id (faked credential source) | 403 | security |
| 03-TC-04 | Payload path escaping `workspace_root` (`..`, symlink) | rejected | security |
| 03-TC-05 | Two daemons started at once; stale socket file | exactly one serves; stale file replaced | stress |
| 03-TC-06 | Stale pid file pointing at an unrelated process | that process is never signalled | security |
| 03-TC-07 | Evaluator panics; sleeps past deadline | `degraded` set, fallback applied, next request normal | torture |
| 03-TC-08 | 200 concurrent requests | all answered, bounded memory | stress |
| 03-TC-09 | Stop during in-flight requests | they finish or get 503; socket removed | integration |
| 03-TC-10 | `GET /v1/system/plumbing` | validates against IF-09 | integration |
| 03-TC-11 | Same request twice | identical response bytes apart from ids | unit |

## Tasks
1. **`combine` and decision logic** (`src/mcli-domain/src/combine.rs`): pure; TC-11.
2. **Socket server and lifecycle** (`server.rs`, `lifecycle.rs`): single-instance lock held
   on a file lock, not the pid; TC-01, 02, 05, 06, 09.
3. **Peer check and path confinement** (`auth.rs`, `paths.rs`): TC-03, 04.
4. **Evaluator host** (`src/mcli-domain/src/host.rs`, no async runtime): deadlines, panic isolation; TC-07, 08.
5. **Health report and `mcli agent status`**: TC-10.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| A process running as the same user calls the API (including an AI agent) | the API cannot loosen policy (G3); stated as a limit, not solved by the socket |
| Hung evaluator thread cannot be killed | run on a bounded pool; Wasm has fuel limits (plan 06); count leaked workers and restart when over a threshold |

## Done when
The daemon answers the golden request with `allow`, survives every fault row, and `status`
prints the plumbing report.

## As built (2026-12-13)
- TC-01..11 pass on Linux (`scripts/verify.sh`, 18/18). macOS is left to CI.
- Decision logic is in `mcli-domain` (`combine`, `host`, `policy`), adapters in `mcli-agent`
  (ADR 0005). The host uses threads, not an async runtime, so any frontend can call it.
- Added to the plan: a patch verdict with no patch becomes `deny`; an `Instance` lock by `flock`
  plus an `fcntl` lock that lets the kernel name the holder; `GET /v1/system/plumbing` returns
  `{"components": [...]}`.
- Not done: restarting the daemon when leaked evaluator threads pass a threshold (they are only
  counted). Bounded memory under load is limited by design, not measured.
