# ADR 0002: Packs are signed with Ed25519 keys, verified in process

**Status:** accepted for plan 07, 2026-12-13.

**Context.** Packs must be verified on the workstation with no network (G1, G4). Trust roots
are `{identity, issuer|key}`, set by user or org configuration.

**Options.** Compared on their documented behaviour; neither Sigstore option was built or
measured.

| Option | For | Against |
|---|---|---|
| `sigstore` Rust crate | keyless (issuer) identities, transparency log | large async dependency tree; offline use needs a bundle with log proof and a trusted root that must itself be kept current |
| run `cosign` | the reference implementation | an extra binary to install and pin; a subprocess on the trust path; offline flags are easy to get wrong |
| Ed25519 with `ring` | a few hundred lines to audit; `ring` already in the build; fully offline | public keys only; our own envelope |

**Decision.** Ed25519 with `ring`. The signature covers a context string and a statement
`{name, version, digest, expires?}`; `digest` is the SHA-256 of the pack archive, so
re-signing does not change what the lock pins. A trust entry's `key` is `ed25519:<hex>` or an
Ed25519 `PUBLIC KEY` PEM. Private keys are PKCS#8 PEM. The identity reported and locked is
that of the trust entry whose key verified, never a claim inside the bundle.

**Not covered.**

- Keyless (`issuer`) identities. Such an entry verifies nothing, is listed as unsupported, and
  an entry with both `issuer` and `key` is treated the same way.
- Transparency log, certificate chains, hardware or KMS signing, `cosign` compatibility.
- Revocation beyond removing a key from the trust root, signature expiry, and the maximum
  snapshot age. A removed key takes effect at the next load.
- Per-pack trust: any configured key may sign any configured pack.
- Expiry and age are judged by the local clock.

**Rotation.** Add the new key under the same identity, publish releases signed with it, then
remove the old key.

**Revisit** when an organisation requires keyless signing: add a second `Verifier`.
