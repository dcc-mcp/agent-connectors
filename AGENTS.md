# AGENTS.md

- Keep the connector contract provider-neutral and independent of product UI.
- Delegate execution policy, consent, scheduling, persistence and credentials to the owning host; do not implement a second scheduler or vault.
- Use official service and protocol specifications. Add native Rust providers or opt-in out-of-process adapters; never require Node.js for the core.
- Declare only capabilities actually implemented and validated. Transport configuration is not an operational connector.
- Never add credentials, private account data, captured logs or machine-dependent paths to source or public reports.
- Add positive and negative contract fixtures and an independent consuming application before claiming integration support.
- Follow the organization repository and CI resource policy. Use `vx just check`, keep `vx.toml` version-only, and preserve opt-in macOS native lanes when introduced.
- Release preparation is manual. The first published release requires independent acceptance and normal CI gates; do not create tags, packages or release assets from unverified fixtures.
