# Architecture

## Ownership

| Layer | Responsibility |
| --- | --- |
| Agent application | User consent, policy and identity, context selection, scheduling and execution routing |
| Credential provider | Credential storage, OAuth token issuance/refresh/revocation, redaction and lifecycle |
| Agent Connectors | Provider-neutral capability and invocation contracts and optional transport configuration |
| Service adapter | Service-specific validation and protocol adaptation, under the application's authorization |
| Independent consumer | Presents real capabilities and receipts, never assumes provider availability |

The separate [read adapter package](read-adapters.md) maps these contracts to
official GET requests or typed skills. The host executes them and owns consent.
The core has no network, process launcher, secret storage, runtime discovery or
scheduler. A feature exposes a contract, not a running transport. The host
resolves a connection reference, performs authorization, obtains only
credentials needed by the adapter, and dispatches the approved call.

## Extension contract

A reviewed connector declares a stable identifier, supported capabilities
and whether each capability reads or mutates service state. The capability
declaration is a policy input, never authorization. An independent consumer
must invoke by explicit connection, capability and request identifiers and
verify the matching receipt. A denied, unsupported or failed request returns
an explicit outcome, never a simulated success.

The core is an in-process Rust interface. Optional adapter launch metadata is
separate; no arbitrary command execution or process discovery is included.
A process adapter must be explicitly trusted, isolated and separately tested
before use. Wire formats and compatibility versions are deferred until a real
cross-language provider exists; do not infer them from Rust struct layout.

## Protocol integration

- Use the [Model Context Protocol specification](https://modelcontextprotocol.io/specification)
  for MCP negotiation, discovery and supported transports. Do not invent a
  proprietary replacement. Stdio and Streamable HTTP are the first intended
  transports.
- For authorization, use the provider's documented OAuth flow and the applicable
  [OAuth security best current practice (RFC 9700)](https://www.rfc-editor.org/rfc/rfc9700).
  The credential provider owns browser consent, redirect validation, secret
  handling, token exchange and refresh. No access or refresh tokens appear in
  the connector contract.
- External process adapters are optional provider implementations. The core
  never downloads, launches or installs an adapter just because a manifest
  claims it is available.

## Typed provider boundary

The `Provider` trait builds on the core `Connector` contract with explicit
`ProviderManifest` declarations, token-free `AccountBinding` references,
capability discovery, typed read/write invocations with correlated
`TypedReceipt` values, host-driven lease refresh/revocation, idempotent event
deduplication (`EventEnvelope` / `EventReceipt`), and `SanitizedError`
redaction.

`SyntheticProvider` is a deterministic, in-memory fixture proving this
boundary across a minimal Rust consumer (`examples/minimal_consumer.rs`) and
a second independent client fixture (`tests/second_client.rs`). It performs no
network I/O, OAuth exchange, credential storage, or scheduling. Real OAuth
flows against disposable accounts remain a separate acceptance step owned by
the host credential authority (CueMesh).

## First-provider acceptance

1. Implement one reviewed, scoped provider using documented interfaces.
2. Exercise a real local test service with discovery and a successful read,
   plus denied and unsupported requests. Explicitly distinguish fixture
   results from live account integration.
3. Verify independent consumer integration, correlation, cancellation behavior,
   secret redaction, and consent policy through the application boundary.
4. Add real supported-platform testing and packaging only when a provider
   or executable actually ships. No native macOS package lane is needed for
   the source-only SDK baseline. A caller can opt in to native contract tests
   using `ci:macos` or manual CI.
5. Enable formal publication only after the above evidence is reviewed.
