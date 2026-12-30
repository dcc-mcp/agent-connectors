# Agent Connectors

A Rust-first connector contract for personal agents and creative workflows.

This repository defines the boundary between an agent and an external service.
It is deliberately independent of the agent scheduler, desktop application and
credential store. Providers can be selected and shipped individually rather
than requiring a browser or Node.js runtime in the core.

## Status

This is a development-stage SDK contract with a deterministic in-memory
`SyntheticProvider` fixture for contract verification. It contains no live
providers, OAuth token exchange, credential persistence, account discovery
over a network, or task scheduling. Real OAuth testing and live service
acceptance are separate, explicitly scoped steps tracked in
[issue #1](https://github.com/dcc-mcp/agent-connectors/issues/1).

## Build and use

Rust is pinned in `rust-toolchain.toml`. The core library has no dependencies.
Each feature exposes configuration types for an optional transport/auth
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

See [architecture](docs/architecture.md) for ownership and integration gates.
Report issues in this repository. Do not include credentials or private account
data in reports.

## License

MIT. See [LICENSE](LICENSE).
