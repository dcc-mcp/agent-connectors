//! Minimal Rust consumer demonstrating the provider-neutral contract.

use agent_connectors::{
    AccountBinding, ConnectionStatus, InvocationPayload, Provider, SyntheticProvider,
    TypedInvocation,
};

fn main() {
    let mut provider = SyntheticProvider::new();
    let mut binding = AccountBinding {
        connection_id: "demo-conn".into(),
        account_id: "demo-acct".into(),
        tenant_id: "demo-tenant".into(),
        granted_scopes: vec![
            "notes:read".into(),
            "notes:write".into(),
            "events:read".into(),
        ],
        status: ConnectionStatus::Active,
        expires_at_epoch_s: Some(1_000),
    };

    let caps = provider.discover(&binding, 100).expect("discover caps");
    println!("provider={} caps={}", provider.manifest().id, caps.len());

    let receipt = provider
        .invoke_typed(
            &binding,
            TypedInvocation {
                connection_id: binding.connection_id.clone(),
                account_id: binding.account_id.clone(),
                capability_id: "notes.write".into(),
                request_id: "demo-req-1".into(),
                payload: InvocationPayload::Write {
                    resource: "welcome".into(),
                    content: "synthetic hello".into(),
                },
            },
            100,
        )
        .expect("typed write");
    println!(
        "receipt request_id={} effect={:?}",
        receipt.request_id, receipt.effect
    );

    provider.revoke(&mut binding).expect("revoke");
    println!("status={:?}", binding.status);
}
