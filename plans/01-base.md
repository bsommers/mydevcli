# 01: Base

**Depends:** none · **Class:** core · **Interfaces:** none

## Goal
A workspace every later plan builds on: core types, errors, filesystem layout, logging, a CLI
command frame and a CI gate.

## Current → proposed
`src/mcli-cli` with `--version` → `src/mcli-core` (library) + `src/mcli-cli` (binary with a
subcommand tree).

## Contracts
```rust
// mcli-core
pub struct McliHome { /* $MCLI_HOME, else ~/.mcli */ }
impl McliHome {
    pub fn resolve(env: &dyn Env) -> Result<Self, McliError>;
    pub fn socket(&self) -> PathBuf;      // run/mcli.sock
    pub fn cache_db(&self) -> PathBuf;    // cache/mcli.db
    pub fn wal_db(&self) -> PathBuf;      // telemetry/wal.db
    pub fn bootstrap(&self) -> PathBuf;   // bootstrap.yaml
    pub fn ensure(&self) -> Result<(), McliError>; // dirs 0700
}
pub trait Env   { fn var(&self, k: &str) -> Option<OsString>; }
pub trait Clock { fn now(&self) -> SystemTime; }

pub enum Decision { Allow, Patch, Escalate, Deny }  // Ord = severity
pub enum Mode     { Off, Shadow, Warn, Enforce }    // Ord = strictness

pub struct McliError { pub code: ErrorCode, pub message: String, pub hint: Option<String> }
```
CLI exit codes: `0` success, `1` operation failed or action blocked, `2` usage, `3` agent
unavailable. `--json` on every command that prints data.

## Constraints
G7, G10. `mcli-core` has no async runtime and no network dependency.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 01-TC-01 | `MCLI_HOME` set, unset, empty, relative | set wins; unset and empty use `~/.mcli`; relative is an error | unit |
| 01-TC-02 | No `HOME` and no `MCLI_HOME` | error with hint, no panic | unit |
| 01-TC-03 | Socket path longer than the OS `sun_path` limit | error naming the limit | unit |
| 01-TC-04 | `ensure` on a fresh, existing, and world-writable dir | creates 0700; idempotent; refuses world-writable | integration |
| 01-TC-05 | `ensure` where a component is a symlink to another user's dir | refuses | security |
| 01-TC-06 | `max` over every `Decision` and `Mode` pair | follows README ordering | unit |
| 01-TC-07 | Non-UTF-8 argument; unknown subcommand | exit 2, usage on stderr, stdout empty | smoke |

## Tasks
### 1. Core types and errors
**Files:** `src/mcli-core/{Cargo.toml,src/lib.rs,src/error.rs,src/decision.rs}`
- [x] Tests 01-TC-06; implement `Decision`, `Mode`, `McliError`
- [x] Verify: `scripts/verify.sh --quick`

### 2. mcli home
**Files:** `src/mcli-core/src/home.rs`, `tests/integration/home.rs`, `tests/security/home_perms.rs`
**Consumes:** `Env` · **Produces:** `McliHome`
- [x] Tests 01-TC-01..05; implement
- [x] Verify: `scripts/verify.sh --tier unit,integration,security`

### 3. CLI frame and logging
**Files:** `src/mcli-cli/src/{lib.rs,cmd/mod.rs,log.rs}`, `tests/smoke/smoke_cli.rs`
**Produces:** `clap` command tree; structured logs to stderr, level from `MCLI_LOG`
- [x] Tests 01-TC-07; replace the hand-written parser
- [x] Verify: `scripts/verify.sh --quick`

### 4. CI
**Files:** `.github/workflows/verify.yml`, `rust-toolchain.toml`, `deny.toml`
- [ ] Run `scripts/verify.sh` on Linux and macOS (workflow written; not yet run on a remote); pin actions by commit; add a dependency
      license and advisory check
- [x] Verify: the same script passes on a clean copy (Linux)

## As built (2026-12-13)
- Added `mcli paths [--json]`, a read-only command that shows the resolved layout.
- `Env::var` returns `OsString`, so a non-UTF-8 `MCLI_HOME` is honoured.
- `ensure` tightens `run/`, `cache/` and `telemetry/` to 0700; it leaves the root's mode alone
  and refuses it if group or others can write.
- **Open:** macOS is unverified until CI runs.

## Threats
| Risk | Mitigation |
|---|---|
| Another local user plants `~/.mcli` or the socket | ownership and mode checks (TC-04, TC-05) |
| Early crates grow into a catch-all | `mcli-core` holds types and paths only |

## Done when
`scripts/verify.sh` passes on Linux and macOS, and `mcli --help` lists the command tree.
