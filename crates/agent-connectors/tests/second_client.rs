//! Second independent client fixture exercising only the `&mut dyn Provider` boundary.
//!
//! This client has no dependency on `SyntheticProvider` internals or Node.js.

use agent_connectors::{
    AccountBinding, ConnectionStatus, ErrorCode, EventDisposition, EventEnvelope,
    InvocationPayload, Provider, ReceiptPayload, SyntheticProvider, TypedInvocation,
};

struct IndependentClient;

impl IndependentClient {
    fn sync_and_verify(
        provider: &mut dyn Provider,
        connection: &mut AccountBinding,
        resource: &str,
        content: &str,
        now_epoch_s: u64,
    ) -> Result<String, ErrorCode> {
        let _manifest_id = provider.manifest().id.as_str();
        let caps = provider
            .discover(connection, now_epoch_s)
            .map_err(|e| e.code())?;
        if !caps.iter().any(|c| c.id == "notes.write") {
            return Err(ErrorCode::ScopeDenied);
        }

        let write_receipt = provider
            .invoke_typed(
                connection,
                TypedInvocation {
                    connection_id: connection.connection_id.clone(),
                    account_id: connection.account_id.clone(),
                    capability_id: "notes.write".into(),
                    request_id: "client2-write".into(),
                    payload: InvocationPayload::Write {
                        resource: resource.into(),
                        content: content.into(),
                    },
                },
                now_epoch_s,
            )
            .map_err(|e| e.code())?;
        assert_eq!(write_receipt.request_id, "client2-write");

        let read_receipt = provider
            .invoke_typed(
                connection,
                TypedInvocation {
                    connection_id: connection.connection_id.clone(),
                    account_id: connection.account_id.clone(),
                    capability_id: "notes.read".into(),
                    request_id: "client2-read".into(),
                    payload: InvocationPayload::Read {
                        resource: resource.into(),
                    },
                },
                now_epoch_s,
            )
            .map_err(|e| e.code())?;
        assert_eq!(read_receipt.request_id, "client2-read");

        let evt1 = provider
            .handle_event(
                connection,
                EventEnvelope {
                    event_id: "client2-evt-1".into(),
                    connection_id: connection.connection_id.clone(),
                    account_id: connection.account_id.clone(),
                    kind: "sync".into(),
                    payload: "ok".into(),
                },
                now_epoch_s,
            )
            .map_err(|e| e.code())?;
        assert_eq!(evt1.disposition, EventDisposition::Accepted);

        let evt2 = provider
            .handle_event(
                connection,
                EventEnvelope {
                    event_id: "client2-evt-1".into(),
                    connection_id: connection.connection_id.clone(),
                    account_id: connection.account_id.clone(),
                    kind: "sync".into(),
                    payload: "ok".into(),
                },
                now_epoch_s,
            )
            .map_err(|e| e.code())?;
        assert_eq!(evt2.disposition, EventDisposition::Duplicate);

        match read_receipt.payload {
            ReceiptPayload::Read { content, .. } => Ok(content),
            ReceiptPayload::Write { .. } => Err(ErrorCode::Failed),
        }
    }
}

#[test]
fn second_independent_client_reuses_provider_trait_boundary() {
    let mut provider = SyntheticProvider::new();
    let mut binding = AccountBinding {
        connection_id: "c2-conn".into(),
        account_id: "c2-acct".into(),
        tenant_id: "c2-tenant".into(),
        granted_scopes: vec![
            "notes:read".into(),
            "notes:write".into(),
            "events:read".into(),
        ],
        status: ConnectionStatus::Active,
        expires_at_epoch_s: Some(500),
    };

    let result = IndependentClient::sync_and_verify(
        &mut provider,
        &mut binding,
        "summary",
        "verified by second client",
        100,
    )
    .unwrap();
    assert_eq!(result, "verified by second client");

    // Once revoked, the same client observes explicit Revoked with no fallback.
    provider.revoke(&mut binding).unwrap();
    let err = IndependentClient::sync_and_verify(
        &mut provider,
        &mut binding,
        "summary",
        "should fail",
        101,
    )
    .unwrap_err();
    assert_eq!(err, ErrorCode::Revoked);
}
