# Agent notes

- Plans in `plans/` are the contract; `spec/mcli.md` is history where the two differ.
- Gate: `scripts/verify.sh --quick` while working, `scripts/verify.sh` before finishing a task.
- New integration tests go in `tests/<tier>/<name>.rs` with a matching `[[test]]` entry.
- Keep build output off `/tmp` (set `CARGO_TARGET_DIR` if `/tmp` or the repo disk is tight).
