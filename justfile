check:
    cargo fmt --all -- --check
    cargo test --workspace --locked --no-default-features
    cargo test --workspace --locked --no-default-features --features mcp
    cargo test --workspace --locked --no-default-features --features oauth
    cargo test --workspace --locked --no-default-features --features process-adapter
    cargo test -p agent-connectors-providers --locked --no-default-features --features github
    cargo test -p agent-connectors-providers --locked --no-default-features --features outlook
    cargo test -p agent-connectors-providers --locked --no-default-features --features gmail
    cargo test -p agent-connectors-providers --locked --no-default-features --features custom-app
    cargo test --workspace --locked --all-features
    cargo clippy --workspace --locked --all-features --all-targets -- -D warnings
