# 07: Signed packs, composition, lock

**Depends:** 06 · **Class:** core · **Interfaces:** IF-01, IF-02

## Goal
Packs from several repositories are fetched, verified, merged deterministically and pinned.

## Contracts
```rust
pub trait PackSource { fn fetch(&self, r: &PackRef) -> Result<Bundle, SourceError>; } // dir, https, oci
pub trait Verifier  { fn verify(&self, b: &Bundle, trust: &TrustRoot) -> Result<Signer, VerifyError>; }
pub fn resolve(sources: &[SourceSpec], lock: Option<&Lock>) -> Result<Resolution, ResolveError>;
pub fn compose(packs: &[VerifiedPack]) -> (PolicySnapshot, Vec<Conflict>);   // pure
```
`mcli-sources.yaml`: `packs[{name, source, constraint, pin}]`, `trust[{identity, issuer|key}]`.
CLI: `mcli sync`, `mcli lock [--update <pack>]`, `mcli pack build|sign|verify`.

Merge rules: same rule id → lower priority number wins; equal priority → strictest mode, then
the higher version; a conflict is reported, never silently dropped. A lower-priority pack
cannot weaken `mode`, `bypassable`, `downgradable` or `on_unavailable`.

Floating applies to patch and minor releases of `security` packs; `domain` pattern packs stay
exact. Each floating update rewrites the lock entry and emits `sync.completed`.

## Workspace detection and init
Detect languages from `go.mod`, `package.json`, `pyproject.toml` and the like, and tags from
`.mcli.yaml`; a pack's `targeting` selects against them. Detection can add packs, never remove a
security pack that org configuration requires (G3). `mcli init --stack <type>` writes a starting
`mcli.lock` and tags. The workstation keeps its own lock of floating org packs in the mcli home,
separate from a repo's `mcli.lock`. `mcp_bindings` are carried to plan 09, which may only use
servers the org already approved.

## Constraints
G3, G4, G7. Trust roots come from user or org configuration, never from the repo being
checked. Activation is atomic. A version lower than the highest seen is refused without
`--allow-downgrade`, which a repo file cannot set.

## Test matrix
| ID | Scenario | Expected | Tier |
|---|---|---|---|
| 07-TC-01 | Three packs with overlapping rules, every input order | identical snapshot digest | unit |
| 07-TC-02 | Domain pack tries to set a security rule to `off` | ignored, conflict reported | security |
| 07-TC-03 | Unsigned, wrong signer, altered byte, expired | not loaded; previous stays | security |
| 07-TC-04 | Archive with `..`, absolute paths, symlinks, huge expansion | rejected | security |
| 07-TC-05 | Source offline with warm and cold cache | cached used; cold reports `disconnected` | integration |
| 07-TC-06 | Killed during activation | old or new snapshot, never a mix | torture |
| 07-TC-07 | Lock pins a digest the source now serves differently | hard error naming the pack | integration |
| 07-TC-08 | Older signed release offered | refused | security |
| 07-TC-09 | One pack of three missing | others compose; missing reported | integration |
| 07-TC-10 | Two syncs at once | one lock file result, valid | stress |

## Tasks
1. **Signing spike:** compare a Rust Sigstore library with calling `cosign`, including offline
   verification; record the choice in `docs/adr/0002-signing.md`.
2. **Bundle format and verifier** (`src/mcli-packs`): TC-03, 04.
3. **`compose`:** TC-01, 02.
4. **Sources, cache, resolver, lock:** TC-05, 07, 08, 09.
5. **Atomic activation and `mcli sync`:** TC-06, 10.

Verify: `scripts/verify.sh`.

## Threats
| Risk | Mitigation |
|---|---|
| Stale offline cache misses a revocation | configurable maximum snapshot age; past it, report `degraded` and apply each rule's fallback |
| Signing key compromise | trust roots are replaceable; document rotation |

## Done when
Two signed packs from separate directories compose, pin and reload identically offline, and
every tampering case is refused.

## As built (2026-12-13)

- Crate `mcli-packs`: bundle build, sign and verify, `compose`, sources, cache, lock, atomic
  activation. CLI `sync`, `lock`, `pack`, `init`. The daemon loads verified packs from
  `<mcli home>/mcli-sources.yaml`, reloads every 5 s and limits snapshot age to 7 days.
- Signing is Ed25519 through `ring` (`docs/adr/0002-signing.md`). Keyless identities, `cosign`
  and a transparency log were compared from their documentation only; none is built.
- A pack rejected at startup leaves a warning and does not block (owner).

Not done:
- `oci://` sources; TLS is untested; the registry index signature is ignored.
- `mcli sync --update [PACK]` moves an exact pin in the home lock (all packs when no name is
  given); without it a pin never moves.
- Tampering while the daemon runs is only logged; the warning shows after a restart.
- No per-workspace targeting in the daemon.
- No `sync.completed` event, no metrics or health report (G11), no PROV (G15).
- The `escalate` flag is not carried, concepts are not checked, cached blobs are never
  removed, and there is no `pack keygen`.
- TC-10 runs two syncs as threads, not processes.
