# 08: Layered configuration and hot reload

**Depends:** 04, 07 · **Class:** core · **Interfaces:** IF-06 (`/v1/config`)

## Goal
One validated configuration model, changed by file, CLI or API, applied without restarting.
The management-node source arrives in plan 16 as one more layer.

## Contracts
```rust
pub enum Layer { Builtin, Org, Repo, Local }          // applied in this order
pub fn merge(layers: &[(Layer, ConfigDoc)]) -> Result<Effective, Vec<Rejection>>;  // pure
pub trait ConfigSource { fn watch(&self) -> Receiver<LayerUpdate>; }
```
Precedence (answers the spec's closing question): a later layer overrides an earlier one,
except that any field the `Org` layer marks `locked`, and every security-class rule field, can
only be made stricter. A rejected override is listed in `Effective` with the reason.

`Repo` (`.mcli.yaml`) is untrusted input from a clone. It may add domain tags, choose packs
already trusted, and tighten modes. It may not add trust roots, endpoints, MCP servers,
transports or commands.

Bypass: `MCLI_BYPASS_REASON` (non-empty) applies to git hooks only, only for `bypassable`
rules, and always emits `hook.bypassed`.

CLI: `mcli config get|explain|set --local|unset|apply -f|validate`. `explain` shows which
layer set each value.

## Constraints
G3, G4, G7. Reload swaps one `Arc<PolicySnapshot>`; an in-flight request finishes on the old
one. An invalid document leaves the last good revision active and visible as an error.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 08-TC-01 | Property test: any repo and local layers over any org layer | effective is never looser on locked or security fields | unit |
| 08-TC-02 | Repo file adds trust root, endpoint or command | rejected with reason | security |
| 08-TC-03 | Bypass on a non-bypassable rule; bypass from an AI hook | still blocked | security |
| 08-TC-04 | Invalid, half-written, deleted config file | last good kept | torture |
| 08-TC-05 | Editor save by rename; symlinked file | reload happens once | integration |
| 08-TC-06 | 1,000 reloads under request load | no errors, no mixed revisions, memory flat | stress |
| 08-TC-07 | Two concurrent `config set` | both applied or one conflict error; file valid | integration |
| 08-TC-08 | Change to socket path | reported as needing restart | unit |

## Tasks
1. **Model and `merge`** (`src/mcli-config`): TC-01, 02.
2. **File watcher and atomic swap:** TC-04, 05, 06.
3. **`/v1/config` and `mcli config`:** TC-07, 08.
4. **Bypass handling:** TC-03.

MCP administration tools are added in plan 09 over the same API.
Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| The assistant edits `.mcli.yaml` to relax checks | tighten-only rule makes it useless |
| The assistant edits `~/.mcli` directly (same user) | cannot be prevented locally; signed org layer re-verified on load, and changes are evented |

## Done when
Editing a mode takes effect on the next hook without restart, and no repo or local input can
loosen a security rule.

## As built (2026-12-13)

- `src/mcli-config`: `merge(base, layers)` over the pack snapshot, and the file handling.
- **Differs from Contracts above:** repo and local layers may only tighten *every* rule field,
  not just locked and security-class ones (G3, and `PUT /v1/config/local/{key}`). There is
  therefore no `locked` list. Only a signed org document may loosen.
- Local file `<home>/config.yaml`, read on every request, so an edit applies to the next hook.
  There is no watcher thread. An invalid file keeps the last good one; a missing or empty file
  changes nothing (`{}` clears it).
- Repo file `.mcli.yaml`, applied per request to that repository only.
- `mcli config get|explain|set --local|unset|apply -f|validate`; IF-06 `GET /v1/config`,
  `PUT` and `DELETE /v1/config/local/{key}`.
- `MCLI_BYPASS_REASON` on a git hook sends a header; bypassable rules only record, and
  `hook.bypassed` names them.
- Tests: TC-01 `tests/unit/config_merge.rs`, TC-02 `tests/security/config_repo.rs`, TC-03
  `tests/security/config_bypass.rs`, TC-04 and 05 `tests/integration/config_reload.rs`, TC-06
  `tests/stress/config_swap.rs`, TC-07 `tests/integration/config_files.rs`.

Gaps:

- No org configuration document is distributed, so the `Org` layer is only in `merge`. Design:
  [ADR 0008](../docs/adr/0008-signed-org-config.md) (proposed).
- TC-08 is not done: there is no socket path setting to change.
- `.mcli.yaml` cannot choose packs; its `tags` are still read only by workspace detection.
- The bypass reason is neither recorded nor sent. With the agent unreachable there is no bypass.
- No `config` health component or metrics (G11).
- A file rewritten in place and read halfway can apply if the half still parses.
- The last good document is not kept across a restart: an unusable file then leaves only the
  signed rules, marked `local-config`.
- `detect_workspace` (`mcli-packs`) still reads `.mcli.yaml` into a value tree, so YAML aliases
  can expand there. It is not on the daemon's hook path.
