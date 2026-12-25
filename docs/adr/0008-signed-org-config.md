# ADR 0008: Signed organisation configuration, delivered as a pack

Date: 2026-12-15 · Status: accepted

## Context
The `Org` layer exists only inside `merge` (plan 08). Nothing distributes an organisation
document, so no upstream MCP server is approved (plan 09) and nothing can loosen a rule except
the packs' own defaults. The document must arrive through the path that already exists for
packs (plan 07: sources, cache, lock, atomic activation, expiry, downgrade refusal), work
offline (G1), and be checked before use (G4).

What makes it different from a pack is what it can do. It can loosen rules, and it can approve
programs that run on the workstation. The assistant runs as the same user as the owner, so
anything the user can write, the assistant can write (plan 08 threats). Trust therefore cannot
live in a user-writable file.

## Decision

### 1. One document kind, carried by the existing bundle
An org bundle is an ordinary signed `.mcpack` (same envelope, same archive limits, same
`{name, version, digest, expires}` statement) whose manifest has `class: org` and which holds
one file, `org-config.yaml`. A pack of class `org` may carry no rules or patterns, and no other
class may carry `org-config.yaml`. Sync, lock, cache, downgrade refusal and atomic activation
are reused unchanged.

`org-config.yaml` (`deny_unknown_fields`, read by bounded visitors like `mcli_config::parse`,
never into a value tree):

```yaml
apiVersion: mcli/v1
kind: OrgConfig
sequence: 17                 # strictly increasing, set by the publisher
tags: [payments]
rules:                       # same fields as a local override; here they may loosen
  sec-004: {mode: warn, bypassable: true}
require_packs:               # detection and repo files can never remove these (G3)
  - {name: org-security, min_version: 2.1.0}
mcp:
  servers:
    - id: mcp-forge/threat-model-advisor
      transport: {http: {url: "https://forge.example.com/mcp"}}
      tools: [{name: analyze, digest: "sha256:<hex>"}]
      timeout_ms: 10000
      max_output_bytes: 1048576
    - id: org/lint
      transport: {stdio: {command: /opt/org/bin/lint-mcp, args: [], sha256: "sha256:<hex>"}}
      tools: [{name: run, digest: "sha256:<hex>"}]
```

No secrets: tokens are referenced by name and come from the keychain adapter or the token
broker (plan 19), never from the bundle. A stdio server requires `sha256`; a document without it is
rejected. Everything else follows the plan 09 checks
(absolute command, `https` or loopback URL, no credentials, name prefix rules).

### 2. Trust: a separate role, anchored where the assistant cannot write
- A trust entry gets `roles: [packs]` by default; `org` must be named. A key verifies an org
  bundle only with the `org` role, and an `org` key does not verify ordinary packs unless
  `packs` is also listed. A team that signs a domain pack can never approve a server.
- **`org` keys are read only from a system file** (`/etc/mcli/org.yaml` on Linux), which must
  be owned by root, not writable by group or other, in directories root owns. It also names the
  org bundle: `{name, source, min_version, required: true|false}` and the `org` keys. The user
  file `mcli-sources.yaml` and a repo can add nothing here; an `org` role in either is
  rejected with a reason and listed (G6).
- Provisioning the file is the administrator's job (package, MDM, config management).
  `mcli org trust --file org.yaml` installs it and needs root. It does not follow a link, takes
  only a file owned by root, the caller or the `sudo` caller, and reports a parse error by line and
  column without quoting the file. There is no key in the binary.
- The installed file is refused, so the state is strict, unless `/proc/self/uid_map` is the
  identity `0 0 4294967295`: inside a user namespace a user can mount a file of their own that
  looks like root's. Rootless containers therefore get the strict state. No file is still no layer.
  Only Linux has user namespaces, so the check is made only there: elsewhere, such as macOS, the
  file is used when its owner and permissions pass, and there is no map to read.
- Without the file there is no org layer, as today. `mcli doctor` says so.
- The system file also anchors `require_packs` (G3). A required pack counts only if its installed
  bundle verifies, unexpired, with a key in that file holding the `packs` role; the user's trust alone would
  let a self-signed pack of the same name stand in. Otherwise it is in `missing_packs` and the
  configuration is degraded, in the strict state too. Such a key makes no pack trusted: loading
  still needs the key in the configured pack trust. Its rules take precedence over every pack that
  is not so vouched for, which can only make their settings stricter, never replace their body.
  Expiry does not remove that precedence: an expired required pack is stale, not replaceable.

### 3. Delivery through sync
`mcli sync` reads the org source from the system file, fetches the bundle (directory, `https`),
verifies with the `org` keys, then activates atomically into the same cache as packs. The
agent's existing 5 s reload sees the new revision. The user file may list the same bundle; it
changes nothing, since verification uses only the system keys.

### 4. The agent is the only verifier
`mcli mcp serve` does not read the bundle. It asks the daemon (`GET /v1/org/mcp`, local
socket, read-only) for the approved list, so one component decides, and a second reader cannot
disagree. The daemon verifies on every load: signature, `expires`, `sequence` at least the
highest seen and at least `min_version`, then swaps one `Arc` for rules and approvals together.

### 5. Missing, stale, tampered: the strict state
Absence of an org document removes only things the org could grant: loosened rules and
approved servers. The strict state is therefore the safe default.

| Situation | Result |
|---|---|
| No system file | no org layer; as today |
| File says `required`, bundle missing, unreadable, expired or failing verification | org layer drops to the strict state: no loosening, no upstream server, `require_packs` still enforced from the last verified copy if there is one; `degraded: org-config`; `config.rejected` event |
| `required: false`, no bundle ever accepted under that name | no org layer |
| `required: false`, an accepted bundle then missing or unusable | the strict state, as above: `required` excuses never having had one, not losing it |
| The org layer goes out of force altogether (system file removed or renamed) | `config.rejected` event naming the bundle lost |
| Bundle replaced by an older signed one | refused: lower `sequence` or below `min_version`; replay is bounded by `expires` (publisher should use 30 days or less) |
| Bundle deleted from the cache | same as missing; next `sync` restores |
| Bad document in a new version | last good revision stays; error shown (08-TC-04 behaviour), but only until it expires |

The highest `sequence` seen is kept in the user's home, so a same-user process can lower it.
The system file's `min_version` and the expiry are the defence the assistant cannot edit.

The record of what was accepted is there too. The kept `require_packs` is therefore the union of
the recorded list and the lists of the cached bundles (the recorded digest and the installed one)
that an `org` key signed, expired or not, so editing the record removes nothing. A process that
deletes both the record and the cached bundle, then restarts the daemon, leaves a machine that
looks never synced: strict with no requirements when `required`, no org layer when not. Only
`required: true` and `min_version` hold against that.

### 6. Visibility
`config.applied` and `config.rejected` carry bundle digest, sequence and signer identity,
never content. Lineage records the digest as a PROV node (G15). `mcli config explain` shows
`org` as the layer for each value; `mcli org status` shows source, version, sequence, signer,
expiry and the approved servers.

### 7. Relation to plan 16
The management node's signed stream will fill the same `Org` layer with the same document and
the same verifier. The bundle is the offline and air-gapped carrier. Both use `sequence`, so a
node cannot go behind a bundle or the reverse.

## Publisher side
`mcli org init`, `mcli org build` (validates, and with `--probe` connects to each server in the
publisher's environment to record tool digests), `mcli org sign` (reuses `pack sign`),
`mcli org verify`. Rotation follows ADR 0002: add the new key under the same identity, publish,
then remove the old one from the system file.

## Alternatives
- **Org keys in the user's `mcli-sources.yaml`.** Rejected: the assistant can add its own key.
- **A separate file format and fetch path.** Rejected: duplicates verification, caching and
  downgrade handling that are already tested.
- **Sign the document inside the `Org` merge only.** Rejected: nothing would fetch it.
- **M-of-N signatures.** Valuable, since this bundle can approve code execution, but the
  envelope holds one signature. Deferred; see question 4.

## Test matrix (to add to plan 08, tier in brackets)
| ID | Scenario | Expected |
|---|---|---|
| 08-TC-09 | Org bundle signed by a `packs`-only key | refused, reason names the role (security) |
| 08-TC-10 | `org` role in the user file or a repo file | rejected and listed; nothing verified by it (security) |
| 08-TC-11 | System file writable by group, or not root-owned | not used; `degraded` (security) |
| 08-TC-12 | Older `sequence`, version below `min_version`, expired | refused; strict state while required (security) |
| 08-TC-13 | Bundle missing or deleted while required | no loosening, no upstream server, `require_packs` kept (torture) |
| 08-TC-14 | Tampered archive, swapped statement, truncated envelope | refused, last good kept (torture) |
| 08-TC-15 | Org loosens a rule; repo and local then try to loosen it further | org applies; the others tighten only (unit) |
| 08-TC-16 | Org approves a server; `mcli mcp serve` lists its allowed tools only | approved tools appear; tool changed after approval is withheld (integration) |
| 08-TC-17 | Hostile document: aliases, huge lists, unknown keys, bad URL, relative command | bounded rejection (security) |
| 08-TC-18 | Sync, reload, expiry across daemon restart | same revision; no mixed revision under load (stress) |

## Tasks (parallelisable after step 1)
1. **Contract:** `PackClass::Org`, `roles` on trust entries, `OrgConfig` schema and fixtures
   (`mcli-contracts`, `contracts/`).
2. **Trust:** system file loader with ownership checks, role filtering in the verifier
   (`mcli-packs`). TC-09, 10, 11.
3. **Document and merge:** `mcli_config::parse_org`, `Org` applied before repo and local;
   `require_packs`. TC-15, 17.
4. **Agent:** load, expiry, sequence, strict state, `GET /v1/org/mcp`, events, lineage node.
   TC-12, 13, 14, 18.
5. **MCP:** read the approved list from the daemon instead of the empty default. TC-16.
6. **CLI:** `mcli org init|build|sign|verify|status|trust`. Docs, plan 08 and 09 gaps updated.

## Not covered
Windows and macOS system paths (Linux first), M-of-N signing, keyless identities (ADR 0002),
the keychain adapter for tokens, revocation faster than `expires`, clock tampering (expiry uses
the local clock, as for packs).

## Owner answers (2026-12-15: recommendations accepted)
1. The root-owned system file is the only anchor, also on a single-user machine.
2. Every stdio server requires `sha256`; there is no `unpinned` option.
3. The agent refuses an org bundle whose `expires` is more than 30 days ahead, or absent.
4. M-of-N signing is deferred until an organisation uses this.
