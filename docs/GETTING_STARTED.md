# Getting Started

[← Documentation](README.md)

## 1. Prerequisites

| Need | Check |
|---|---|
| Linux (macOS untested) | `uname -s` |
| git 2.31 or newer | `git --version` |
| rustup | `rustup --version` |
| a C linker | `cc --version` |

`protoc` is not needed.

## 2. Setup

```bash
git clone https://github.com/bsommers/mydevcli && cd mydevcli
rustup show          # installs the pinned toolchain
cargo build
```

To put `mcli` on your `PATH` (under `~/.cargo/bin`, or `--root <prefix>` elsewhere):

```bash
cargo install --locked --path src/mcli-cli
```

## 3. Verify

```bash
scripts/verify.sh
```

Expected: one line, `PASS <n>/<n> <seconds>s`. On `FAIL`, read `target/verify/<stage>/fail.txt`.

## 4. First run

```console
$ cargo run -q -p mcli-cli -- paths
home       /home/you/.mcli
socket     /home/you/.mcli/run/mcli.sock
cache_db   /home/you/.mcli/cache/mcli.db
wal_db     /home/you/.mcli/telemetry/wal.db
bootstrap  /home/you/.mcli/bootstrap.yaml
```

This only reports the layout; it creates nothing.

Optionally, try the [agent daemon](running.md#agent-daemon):

```bash
cargo run -q -p mcli-cli -- agent start
cargo run -q -p mcli-cli -- agent status
cargo run -q -p mcli-cli -- agent stop
```

## 5. Wire git and Claude Code (optional)

This changes your global git config and Claude Code settings. Install `mcli` first (step 2),
because the hooks run the binary you bootstrap with.

```bash
mcli bootstrap --dry-run
mcli bootstrap
mcli doctor
mcli uninstall      # to undo it
```

No rules exist yet, so checked commits and tool calls are allowed. See
[hooks](running.md#hooks).

## 6. Next

Try the [examples](examples.md). If something fails, see
[troubleshooting](user-guide.md#troubleshooting--faq).
