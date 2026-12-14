# Mocks and conformance

[← Documentation](README.md) · recipes: [examples.md](examples.md)

## mcli-mock

| Service | Serves |
|---|---|
| `registry` | `GET /v1/index`, `GET /v1/blobs/{digest}`, `POST /v1/packs` (accepted, discarded) |
| `mcp-forge` | `GET /v1/catalog`, `POST /v1/tokens`, `POST /mcp` |
| `mediator` | gRPC `mcli.mediation.v1.Mediator/Mediate` |

| `--fault` | HTTP | gRPC |
|---|---|---|
| `normal` | golden data | golden patch |
| `delay` | late answer | late answer |
| `error` | 500 | `UNAVAILABLE` |
| `malformed` | 200 with cut-off JSON | oversized frame header |

The index is unsigned, the blob is the pack manifest alone and the token is not a secret.

## mcli-conformance

Checks schema, pack rules and, for packs, that every referenced file exists inside the pack, and that concepts it names are registered.
It does not check signatures or latency (plans 07, 06).
