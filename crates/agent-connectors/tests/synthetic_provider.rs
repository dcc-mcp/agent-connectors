//! Deterministic synthetic account lifecycle tests for the typed provider contract.

use agent_connectors::{
    redact_sensitive,
    synthetic::{
        CAPABILITY_NOTES_READ, CAPABILITY_NOTES_WRITE, SCOPE_EVENTS_READ, SCOPE_NOTES_READ,
        SCOPE_NOTES_WRITE,
    },
    AccountBinding, ConnectionStatus, Connector, ConnectorError, Effect, ErrorCode,
    EventDisposition, EventEnvelope, Invocation, InvocationPayload, Provider, ReceiptPayload,
    SanitizedError, SyntheticProvider, TypedInvocation,
};

fn binding(
    connection_id: &str,
    account_id: &str,
    tenant_id: &str,
    scopes: &[&str],
    expires_at_epoch_s: Option<u64>,
) -> AccountBinding {
    AccountBinding {
        connection_id: connection_id.into(),
        account_id: account_id.into(),
        tenant_id: tenant_id.into(),
        granted_scopes: scopes.iter().map(|s| (*s).into()).collect(),
        status: ConnectionStatus::Active,
        expires_at_epoch_s,
    }
}

#[test]
fn manifest_and_discovery_respect_bounded_permissions() {
    let provider = SyntheticProvider::new();
    let manifest = provider.manifest();
    assert_eq!(manifest.id, "synthetic.notes");
    assert_eq!(manifest.capabilities.len(), 2);
    assert_eq!(
        manifest.required_scopes_for(CAPABILITY_NOTES_READ),
        Some(&[SCOPE_NOTES_READ.to_string()][..])
    );

    let read_only = binding(
        "conn-ro",
        "acct-a",
        "tenant-1",
        &[SCOPE_NOTES_READ],
        Some(100),
    );
    let discovered = provider.discover(&read_only, 50).unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].id, CAPABILITY_NOTES_READ);
    assert_eq!(discovered[0].effect, Effect::Read);

    let full = binding(
        "conn-rw",
        "acct-a",
        "tenant-1",
        &[SCOPE_NOTES_READ, SCOPE_NOTES_WRITE],
        Some(100),
    );
    let discovered_full = provider.discover(&full, 50).unwrap();
    assert_eq!(discovered_full.len(), 2);
}

#[test]
fn account_and_tenant_isolation_with_typed_receipts() {
    let mut provider = SyntheticProvider::new();
    let acct_a = binding(
        "conn-a",
        "acct-a",
        "tenant-1",
        &[SCOPE_NOTES_READ, SCOPE_NOTES_WRITE],
        Some(200),
    );
    let acct_b = binding(
        "conn-b",
        "acct-b",
        "tenant-1",
        &[SCOPE_NOTES_READ, SCOPE_NOTES_WRITE],
        Some(200),
    );
    let other_tenant = binding(
        "conn-c",
        "acct-a",
        "tenant-2",
        &[SCOPE_NOTES_READ, SCOPE_NOTES_WRITE],
        Some(200),
    );

    let write_a = provider
        .invoke_typed(
            &acct_a,
            TypedInvocation {
                connection_id: "conn-a".into(),
                account_id: "acct-a".into(),
                capability_id: CAPABILITY_NOTES_WRITE.into(),
                request_id: "req-w1".into(),
                payload: InvocationPayload::Write {
                    resource: "daily".into(),
                    content: "account A note".into(),
                },
            },
            100,
        )
        .unwrap();
    assert_eq!(write_a.request_id, "req-w1");
    assert_eq!(write_a.connection_id, "conn-a");
    assert_eq!(write_a.account_id, "acct-a");
    assert_eq!(write_a.effect, Effect::Mutate);
    assert_eq!(
        write_a.payload,
        ReceiptPayload::Write {
            resource: "daily".into(),
            revision: 1,
        }
    );

    let read_a = provider
        .invoke_typed(
            &acct_a,
            TypedInvocation {
                connection_id: "conn-a".into(),
                account_id: "acct-a".into(),
                capability_id: CAPABILITY_NOTES_READ.into(),
                request_id: "req-r1".into(),
                payload: InvocationPayload::Read {
                    resource: "daily".into(),
                },
            },
            101,
        )
        .unwrap();
    assert_eq!(read_a.request_id, "req-r1");
    assert_eq!(
        read_a.payload,
        ReceiptPayload::Read {
            resource: "daily".into(),
            content: "account A note".into(),
            revision: 1,
        }
    );

    // Different account in same tenant cannot see account A's note.
    let err_b = provider
        .invoke_typed(
            &acct_b,
            TypedInvocation {
                connection_id: "conn-b".into(),
                account_id: "acct-b".into(),
                capability_id: CAPABILITY_NOTES_READ.into(),
                request_id: "req-r2".into(),
                payload: InvocationPayload::Read {
                    resource: "daily".into(),
                },
            },
            102,
        )
        .unwrap_err();
    assert_eq!(err_b.code(), ErrorCode::Unavailable);

    // Same account ID in a different tenant is still isolated.
    let err_tenant = provider
        .invoke_typed(
            &other_tenant,
            TypedInvocation {
                connection_id: "conn-c".into(),
                account_id: "acct-a".into(),
                capability_id: CAPABILITY_NOTES_READ.into(),
                request_id: "req-r3".into(),
                payload: InvocationPayload::Read {
                    resource: "daily".into(),
                },
            },
            103,
        )
        .unwrap_err();
    assert_eq!(err_tenant.code(), ErrorCode::Unavailable);

    // Mismatched invocation account/connection is rejected without fallback.
    let mismatch = provider
        .invoke_typed(
            &acct_b,
            TypedInvocation {
                connection_id: "conn-a".into(),
                account_id: "acct-a".into(),
                capability_id: CAPABILITY_NOTES_READ.into(),
                request_id: "req-r4".into(),
                payload: InvocationPayload::Read {
                    resource: "daily".into(),
                },
            },
            104,
        )
        .unwrap_err();
    assert_eq!(mismatch.code(), ErrorCode::AccountMismatch);
}

#[test]
fn expiration_refresh_and_revocation_lifecycle() {
    let provider = SyntheticProvider::new();
    let mut conn = binding(
        "conn-life",
        "acct-life",
        "tenant-1",
        &[SCOPE_NOTES_READ, SCOPE_NOTES_WRITE],
        Some(100),
    );

    // Expired at t=100.
    let err = provider.discover(&conn, 100).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Expired);
    assert_eq!(err.to_connector_error(), ConnectorError::Denied);

    // Refresh into the past fails.
    assert_eq!(
        provider
            .refresh_lease(&mut conn, 90, 100)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidInput
    );

    // Refresh into the future restores Active status.
    provider.refresh_lease(&mut conn, 250, 100).unwrap();
    assert_eq!(conn.status, ConnectionStatus::Active);
    assert_eq!(provider.discover(&conn, 150).unwrap().len(), 2);

    // Revocation blocks calls and cannot be undone by refresh.
    provider.revoke(&mut conn).unwrap();
    assert_eq!(conn.status, ConnectionStatus::Revoked);
    assert_eq!(
        provider.discover(&conn, 151).unwrap_err().code(),
        ErrorCode::Revoked
    );
    assert_eq!(
        provider
            .refresh_lease(&mut conn, 400, 151)
            .unwrap_err()
            .code(),
        ErrorCode::Revoked
    );
}

#[test]
fn read_only_binding_cannot_mutate_and_direct_connector_invoke_is_denied() {
    let mut provider = SyntheticProvider::new();
    let ro = binding(
        "conn-ro",
        "acct-ro",
        "tenant-1",
        &[SCOPE_NOTES_READ],
        Some(200),
    );

    let err = provider
        .invoke_typed(
            &ro,
            TypedInvocation {
                connection_id: "conn-ro".into(),
                account_id: "acct-ro".into(),
                capability_id: CAPABILITY_NOTES_WRITE.into(),
                request_id: "req-deny".into(),
                payload: InvocationPayload::Write {
                    resource: "note".into(),
                    content: "blocked".into(),
                },
            },
            100,
        )
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::ScopeDenied);

    let low_level = provider.invoke(Invocation {
        connection_id: "conn-ro".into(),
        capability_id: CAPABILITY_NOTES_READ.into(),
        request_id: "req-raw".into(),
        input: "note".into(),
    });
    assert_eq!(low_level, Err(ConnectorError::Denied));
}

#[test]
fn idempotent_events_are_deduplicated_per_account() {
    let mut provider = SyntheticProvider::new();
    let acct_a = binding(
        "conn-a",
        "acct-a",
        "tenant-1",
        &[SCOPE_EVENTS_READ],
        Some(200),
    );
    let acct_b = binding(
        "conn-b",
        "acct-b",
        "tenant-1",
        &[SCOPE_EVENTS_READ],
        Some(200),
    );

    let make_event = |conn: &str, acct: &str, id: &str| EventEnvelope {
        event_id: id.into(),
        connection_id: conn.into(),
        account_id: acct.into(),
        kind: "note.updated".into(),
        payload: "synthetic".into(),
    };

    let first = provider
        .handle_event(&acct_a, make_event("conn-a", "acct-a", "evt-1"), 100)
        .unwrap();
    assert_eq!(first.disposition, EventDisposition::Accepted);

    let dup = provider
        .handle_event(&acct_a, make_event("conn-a", "acct-a", "evt-1"), 101)
        .unwrap();
    assert_eq!(dup.disposition, EventDisposition::Duplicate);

    // Same event ID for a distinct isolated account is accepted independently.
    let other = provider
        .handle_event(&acct_b, make_event("conn-b", "acct-b", "evt-1"), 102)
        .unwrap();
    assert_eq!(other.disposition, EventDisposition::Accepted);
}

#[test]
fn sanitized_errors_redact_credential_patterns() {
    let raw = "auth failed: Bearer fake_jwt_123&token=tok_abc secret=sec_xyz";
    let err = SanitizedError::new(ErrorCode::Denied, raw);
    assert!(!err.message().contains("fake_jwt_123"));
    assert!(!err.message().contains("tok_abc"));
    assert!(!err.message().contains("sec_xyz"));
    assert_eq!(
        redact_sensitive("access_token=demo_val, password=pw_val"),
        "access_token=[REDACTED], password=[REDACTED]"
    );
}
