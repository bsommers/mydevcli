# How-to

[← Documentation](README.md)

## Run part of the gate

```bash
scripts/verify.sh --quick                 # lint, smoke, unit
scripts/verify.sh --tier security,torture
scripts/verify.sh --only system:conformance
scripts/verify.sh --failed                # last failures only
scripts/verify.sh --list
```

## Add a field to a contract

1. Edit the schema under `contracts/`.
2. Add the field to a `contracts/fixtures/valid/*.full.json` fixture.
3. Add it to the Rust type in `src/mcli-contracts/src/types.rs`.
4. `scripts/verify.sh --tier unit`: the drift test fails if the three disagree.

Within `v1`, changes are additive only.

## Check protos for breaking changes

`cargo test --test proto_compat` compares `contracts/proto` with the last git tag. There is no
tag yet, so only the checker's own tests run.

## Add an integration test

Put it in `tests/<tier>/<name>.rs` and add a `[[test]]` entry to the owning crate.

## CI

`.github/workflows/verify.yml` runs the gate on Linux and macOS, and `cargo deny check`.
In another pipeline, check out with full history (tags) and run `scripts/verify.sh`.

## Debug

```bash
MCLI_LOG=debug cargo run -q -p mcli-cli -- paths
cat target/verify/*/fail.txt
```

`mcli telemetry tail` follows hook events, and `mcli stats` gives totals. The agent log is
`<mcli home>/run/agent.log`.
