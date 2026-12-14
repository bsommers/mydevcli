# ADR 0005: Ports and adapters (hexagonal architecture)

Date: 2026-12-13 · Status: accepted

## Context
The build specification (section 2.1) asks for one engine with four frontends: the CLI, the
local daemon API, the MCP server and headless JSON mode. IDE extensions add a fifth caller.
Behind the engine, providers must be swappable: rule engines, pack sources, verifiers,
architecture (EA) providers, the mediator, telemetry exporters. The developer should get the
same verdict whichever way they ask. The plans already used traits for many of these seams but
never said which way dependencies must point.

## Decision
- **The domain** is the `mcli-domain` crate: policy types, the ports (traits such as
  `Evaluator`), combining findings, and the evaluation use case with its deadlines and failure
  isolation. Later decision logic (composition, config merge, breaker) is pure in the same way.
- **Driving adapters** call the domain: the socket server, CLI, MCP server. They translate a
  protocol into a domain call and hold no policy.
- **Driven adapters** implement the domain's ports: Tree-sitter and Wasm evaluators, pack
  sources, EA providers, exporters.
- **Dependencies point inward.** Adapters depend on the domain; the domain depends on no
  adapter and on no server, client, async runtime or database library. A test fails if
  `mcli-domain` gains a dependency outside its allow-list.
- **A port needs a reason:** two real implementations, or a test that must fake it (clock,
  peer credentials). No trait for its own sake.

## Consequences
- Every frontend shares one engine, so verdicts cannot drift between CLI, hook and IDE.
- The domain is tested without a socket or runtime, including its fault cases.
- An optional provider can be removed by deleting its adapter (G9).
- Cost: one more crate, and some translation at the edges.
- **Compromise:** the domain speaks the contract types from `mcli-contracts` instead of a
  parallel set of its own. That crate also carries generated gRPC code, so the build still
  pulls it in. A second model would cost more than it protects today; if contract versions
  diverge, add the translation in the adapters.

## Alternatives
- **Modules inside one crate:** less ceremony, but nothing stops the domain reaching into the
  server. Rejected.
- **A crate per layer and port:** more boundaries than the code has so far. Rejected.
