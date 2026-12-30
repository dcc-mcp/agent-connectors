check:
    cargo fmt --all -- --check
    cargo test --workspace --locked --no-default-features
    cargo test --workspace --locked --no-default-features --features mcp
    cargo test --workspace --locked --no-default-features --features oauth
    cargo test --workspace --locked --no-default-features --features process-adapter
    cargo test --workspace --locked --all-features
    cargo clippy --workspace --locked --all-features --all-targets -- -D warnings
