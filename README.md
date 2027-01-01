# Agent Connectors

A Rust-first connector contract for personal agents and creative workflows.

This repository defines the boundary between an agent and an external service.
It is deliberately independent of the agent scheduler, desktop application and
credential store. Providers can be selected and shipped individually rather
than requiring a browser or Node.js runtime in the core.

## Status

The core SDK includes a deterministic in-memory `SyntheticProvider`.
The optional `agent-connectors-providers` package adds read adapters for
GitHub pull requests, Outlook and Gmail message metadata, and registered
application skills. The host supplies authorized transport and verified
events. Only offline fixtures have been exercised. Live service acceptance
requires separate authorization and a disposable account.

## Build and use

Rust is pinned in `rust-toolchain.toml`. The core library has no dependencies.
Each core feature exposes configuration types for an optional transport/auth
extension; enabling one does not install or start an external service.

| Feature | Scope |
| --- | --- |
| Default (none) | Provider-neutral descriptor, capability and request/receipt contracts |
| `mcp` | MCP stdio and Streamable HTTP transport configuration |
| `oauth` | OAuth authorization requirement metadata, no token handling |
| `process-adapter` | Optional externally launched adapter configuration |

```toml
[dependencies]
agent-connectors = { path = "crates/agent-connectors", default-features = false, features = ["mcp"] }
```

```sh
vx just check
```

## Messaging channels

The `channel` module provides an optional, provider-neutral contract and an
offline vertical fixture for official messaging adapters: independent
capability advertising with exact unsupported limitations, stable
external-conversation-to-task identity mapping, bounded event deduplication,
explicit send authorization, one delivery receipt mapped back to the same
conversation, and uncertain-delivery readback. The [channel guide](docs/channels.md)
documents the host boundary and acceptance limitations. Live provider
integration requires separate scoped authorization and a disposable test
account.

## Select a read adapter

Enable only the applications used by the host. All provider features are off by default.

```toml
[dependencies]
agent-connectors = { path = "crates/agent-connectors" }
agent-connectors-providers = { path = "crates/agent-connectors-providers", features = ["github"] }
```

Run the offline reader with all four adapters using
`vx cargo run -p agent-connectors-providers --all-features --example selected_reader`.
The [provider guide](docs/read-adapters.md) covers scopes, supported results
and the host interface. See [architecture](docs/architecture.md) for ownership and integration gates.
Report issues in this repository. Do not include credentials or private account
data in reports.

## License

MIT. See [LICENSE](LICENSE).
