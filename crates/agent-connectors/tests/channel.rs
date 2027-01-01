//! Contract fixtures for official messaging channels and the same-task handoff.
//!
//! All cases run against the deterministic in-memory fixture; live official
//! provider integration requires separate scoped authorization and acceptance.

use agent_connectors::{
    channel::{
        DEDUP_WINDOW_S, MAX_EVENTS, SCOPE_CHANNEL_DRAFT, SCOPE_CHANNEL_EVENTS,
        SCOPE_CHANNEL_MESSAGES, SCOPE_CHANNEL_RECEIPT, SCOPE_CHANNEL_SEND,
    },
    AccountBinding, ChannelCapability, ChannelDeclaration, ChannelIdentity, ChannelProvider,
    ConnectionStatus, DeliveryStatus, ErrorCode, EventDisposition, InboundMessage, RouteDecision,
    SanitizedError,
};

const ALL_CAPABILITIES: [ChannelCapability; 5] = [
    ChannelCapability::InboundEvent,
    ChannelCapability::ListRead,
    ChannelCapability::Draft,
    ChannelCapability::Send,
    ChannelCapability::DeliveryReceipt,
];

fn all_scopes() -> Vec<String> {
    vec![
        SCOPE_CHANNEL_EVENTS.into(),
        SCOPE_CHANNEL_MESSAGES.into(),
        SCOPE_CHANNEL_DRAFT.into(),
        SCOPE_CHANNEL_SEND.into(),
        SCOPE_CHANNEL_RECEIPT.into(),
    ]
}

fn binding(scopes: &[String]) -> AccountBinding {
    AccountBinding {
        connection_id: "conn-1".into(),
        account_id: "acct-1".into(),
        tenant_id: "tenant-1".into(),
        granted_scopes: scopes.to_vec(),
        status: ConnectionStatus::Active,
        expires_at_epoch_s: Some(1000),
    }
}

fn identity(conversation_id: &str, task_identity: &str) -> ChannelIdentity {
    ChannelIdentity {
        provider: "official-chat".into(),
        account_id: "acct-1".into(),
        tenant_id: "tenant-1".into(),
        conversation_id: conversation_id.into(),
        user_id: "user-1".into(),
        task_identity: task_identity.into(),
    }
}

fn declaration() -> ChannelDeclaration {
    ChannelDeclaration {
        provider: "official-chat".into(),
        capabilities: ALL_CAPABILITIES.to_vec(),
        unsupported: Vec::new(),
        dedup_window_s: Some(DEDUP_WINDOW_S),
    }
}

fn inbound(conversation: &ChannelIdentity, message_id: &str, text: &str) -> InboundMessage {
    InboundMessage {
        conversation: conversation.clone(),
        message_id: message_id.into(),
        text: text.into(),
    }
}

fn code(err: &SanitizedError) -> ErrorCode {
    err.code()
}

#[test]
fn capabilities_advertise_and_fail_independently_with_exact_limitations() {
    let mut decl = declaration();
    decl.capabilities = vec![
        ChannelCapability::InboundEvent,
        ChannelCapability::ListRead,
        ChannelCapability::Draft,
        ChannelCapability::DeliveryReceipt,
    ];
    decl.unsupported = vec![(
        ChannelCapability::Send,
        "official API requires a separate send grant and approved destination".into(),
    )];
    let mut provider = ChannelProvider::new(decl).unwrap();
    let conn = binding(&all_scopes());
    let mapped = identity("conv-1", "task-1");
    provider
        .map_conversation(&conn, mapped.clone(), 1, 100)
        .unwrap();

    let manifest = provider.manifest();
    assert_eq!(manifest.capabilities.len(), 4);
    assert!(manifest.capability(ChannelCapability::Send.id()).is_none());
    assert_eq!(
        manifest.required_scopes_for(ChannelCapability::Draft.id()),
        Some(&[SCOPE_CHANNEL_DRAFT.to_string()][..])
    );
    let draft = provider
        .prepare_draft(&conn, &mapped, 1, "key-1", "result", 100)
        .unwrap();
    assert_eq!(draft.task_identity, "task-1");
    let err = provider
        .send(&conn, draft, "delivery-1", DeliveryStatus::Confirmed, 101)
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Unsupported);
    assert!(err
        .message()
        .contains("separate send grant and approved destination"));
    assert_eq!(provider.send_count(), 0);

    // Scope omission fails closed even when capability is declared.
    let read_only = binding(&[SCOPE_CHANNEL_EVENTS.into()]);
    let err = provider.list_read(&read_only, &mapped, 100).unwrap_err();
    assert_eq!(code(&err), ErrorCode::ScopeDenied);

    // Conflicting declaration (supported and unsupported) is rejected at construction.
    let mut conflicting = declaration();
    conflicting
        .unsupported
        .push((ChannelCapability::Send, "unavailable in this region".into()));
    assert_eq!(
        code(&ChannelProvider::new(conflicting).unwrap_err()),
        ErrorCode::InvalidInput
    );
    let mut duplicate = declaration();
    duplicate.capabilities.push(ChannelCapability::Send);
    assert_eq!(
        code(&ChannelProvider::new(duplicate).unwrap_err()),
        ErrorCode::InvalidInput
    );
}

#[test]
fn first_vertical_fixture_receives_routes_drafts_and_maps_one_receipt_back() {
    let mut provider = ChannelProvider::new(declaration()).unwrap();
    let conn = binding(&all_scopes());
    let mapped = identity("conv-1", "task-alpha");
    provider
        .map_conversation(&conn, mapped.clone(), 1, 100)
        .unwrap();

    let (event, decision) = provider
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&mapped, "msg-1", "prepare harmless report"),
            100,
        )
        .unwrap();
    assert_eq!(event.disposition, EventDisposition::Accepted);
    assert_eq!(decision, RouteDecision::Dispatch);
    assert_eq!(provider.list_read(&conn, &mapped, 100).unwrap().len(), 1);

    let draft = provider
        .prepare_draft(&conn, &mapped, 1, "send-1", "report ready", 101)
        .unwrap();
    assert_eq!(draft.task_identity, "task-alpha");
    assert_eq!(provider.send_count(), 0);

    let receipt = provider
        .send(
            &conn,
            draft.clone(),
            "delivery-1",
            DeliveryStatus::Confirmed,
            102,
        )
        .unwrap();
    assert_eq!(receipt.delivery_id, "delivery-1");
    assert_eq!(receipt.status, DeliveryStatus::Confirmed);
    assert_eq!(receipt.conversation, mapped);
    assert_eq!(provider.send_count(), 1);

    // Duplicate event, redelivered message and send retry never dispatch or send again.
    let (dup_event, dup_decision) = provider
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&mapped, "msg-1", "prepare harmless report"),
            103,
        )
        .unwrap();
    assert_eq!(dup_event.disposition, EventDisposition::Duplicate);
    assert_eq!(dup_decision, RouteDecision::Duplicate);
    let (new_event_id, dup_msg) = provider
        .receive_inbound(
            &conn,
            "evt-2",
            inbound(&mapped, "msg-1", "prepare harmless report"),
            104,
        )
        .unwrap();
    assert_eq!(new_event_id.disposition, EventDisposition::Accepted);
    assert_eq!(dup_msg, RouteDecision::Duplicate);
    let retry = provider
        .send(&conn, draft, "delivery-2", DeliveryStatus::Confirmed, 105)
        .unwrap();
    assert_eq!(retry, receipt);
    assert_eq!(provider.send_count(), 1);
    assert_eq!(
        provider
            .read_delivery_receipt(&conn, &mapped, "send-1", 106)
            .unwrap(),
        receipt
    );
}

#[test]
fn wrong_account_similar_title_stale_revision_and_uncertain_delivery_fail_closed() {
    let mut provider = ChannelProvider::new(declaration()).unwrap();
    let conn = binding(&all_scopes());
    let mapped = identity("conv-1", "task-alpha");
    provider
        .map_conversation(&conn, mapped.clone(), 2, 100)
        .unwrap();

    let other_account = ChannelIdentity {
        account_id: "acct-other".into(),
        ..mapped.clone()
    };
    assert_eq!(
        code(
            &provider
                .receive_inbound(
                    &conn,
                    "evt-wrong",
                    inbound(&other_account, "msg-wrong", "prepare harmless report"),
                    101,
                )
                .unwrap_err()
        ),
        ErrorCode::AccountMismatch
    );

    // Same title, different conversation and user must not continue the task.
    let similar_title = identity("conv-2", "task-alpha");
    assert_eq!(
        code(
            &provider
                .receive_inbound(
                    &conn,
                    "evt-similar",
                    inbound(&similar_title, "msg-similar", "prepare harmless report"),
                    101,
                )
                .unwrap_err()
        ),
        ErrorCode::Denied
    );
    let wrong_user = ChannelIdentity {
        user_id: "user-other".into(),
        ..mapped.clone()
    };
    assert_eq!(
        code(
            &provider
                .prepare_draft(&conn, &wrong_user, 2, "key-wrong", "report", 101)
                .unwrap_err()
        ),
        ErrorCode::Denied
    );

    // Stale task revision is rejected for both draft and send.
    assert_eq!(
        code(
            &provider
                .prepare_draft(&conn, &mapped, 1, "key-stale", "report", 101)
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    let valid_draft = provider
        .prepare_draft(&conn, &mapped, 2, "key-ok", "report ready", 101)
        .unwrap();
    provider
        .advance_task_revision(&conn, &mapped, 3, 102)
        .unwrap();
    assert_eq!(
        code(
            &provider
                .send(
                    &conn,
                    valid_draft,
                    "delivery-stale",
                    DeliveryStatus::Confirmed,
                    103
                )
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    assert_eq!(provider.send_count(), 0);

    // Uncertain delivery is visible via readback instead of simulated success.
    let fresh_draft = provider
        .prepare_draft(&conn, &mapped, 3, "key-uncertain", "report ready", 104)
        .unwrap();
    let uncertain = provider
        .send(
            &conn,
            fresh_draft,
            "delivery-u",
            DeliveryStatus::Uncertain,
            105,
        )
        .unwrap();
    assert_eq!(uncertain.status, DeliveryStatus::Uncertain);
    assert_eq!(
        provider
            .read_delivery_receipt(&conn, &mapped, "key-uncertain", 106)
            .unwrap()
            .status,
        DeliveryStatus::Uncertain
    );
    assert_eq!(
        code(
            &provider
                .read_delivery_receipt(&conn, &mapped, "missing-key", 106)
                .unwrap_err()
        ),
        ErrorCode::Unavailable
    );
}

#[test]
fn two_clients_service_restart_and_bounded_dedup_windows_preserve_contract() {
    let mut provider = ChannelProvider::new(declaration()).unwrap();
    let conn = binding(&all_scopes());
    let mapped = identity("conv-1", "task-alpha");
    provider
        .map_conversation(&conn, mapped.clone(), 1, 100)
        .unwrap();

    // Client A receives the request; client B sees the same mapped task after restart.
    let (_, decision_a) = provider
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&mapped, "msg-1", "prepare harmless report"),
            100,
        )
        .unwrap();
    assert_eq!(decision_a, RouteDecision::Dispatch);
    let serialized = format!(
        "{}|{}|{}",
        mapped.provider, mapped.conversation_id, mapped.task_identity
    );
    let restored = serialized.split('|').collect::<Vec<_>>();
    assert_eq!(restored, ["official-chat", "conv-1", "task-alpha"]);

    // Restart: reconstructed host mapping must not silently change identity.
    let mut restarted = ChannelProvider::new(declaration()).unwrap();
    restarted
        .map_conversation(&conn, mapped.clone(), 1, 100)
        .unwrap();
    assert_eq!(
        code(
            &restarted
                .map_conversation(&conn, identity("conv-1", "task-beta"), 1, 101)
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    let (_, decision_b) = restarted
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&mapped, "msg-1", "prepare harmless report"),
            101,
        )
        .unwrap();
    assert_eq!(decision_b, RouteDecision::Dispatch);
    let draft = restarted
        .prepare_draft(&conn, &mapped, 1, "send-restart", "report ready", 102)
        .unwrap();
    let receipt = restarted
        .send(
            &conn,
            draft.clone(),
            "delivery-restart",
            DeliveryStatus::Confirmed,
            103,
        )
        .unwrap();
    assert_eq!(restarted.send_count(), 1);

    // Replay state is bounded: beyond the provider window, duplicate protection lapses
    // and the host must reconcile rather than assume unlimited provider dedupe.
    assert_eq!(
        code(
            &restarted
                .send(
                    &conn,
                    draft,
                    "delivery-late",
                    DeliveryStatus::Confirmed,
                    104 + DEDUP_WINDOW_S + 1,
                )
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    restarted.prune_replay_state(104 + DEDUP_WINDOW_S + 1);
    assert_eq!(
        restarted
            .read_delivery_receipt(&conn, &mapped, "send-restart", 104 + DEDUP_WINDOW_S + 1)
            .unwrap(),
        receipt
    );

    // Revocation fails closed with no channel fallback.
    let mut revoked = conn.clone();
    provider.revoke(&mut revoked).unwrap();
    assert_eq!(
        code(
            &provider
                .receive_inbound(
                    &revoked,
                    "evt-after-revoke",
                    inbound(&mapped, "msg-2", "report"),
                    105,
                )
                .unwrap_err()
        ),
        ErrorCode::Revoked
    );
}

#[test]
fn empty_and_malformed_inputs_and_capacity_limits_are_rejected() {
    let mut decl = declaration();
    decl.dedup_window_s = Some(0);
    assert_eq!(
        code(&ChannelProvider::new(decl).unwrap_err()),
        ErrorCode::InvalidInput
    );
    let mut provider = ChannelProvider::new(declaration()).unwrap();
    let conn = binding(&all_scopes());
    let mapped = identity("conv-1", "task-alpha");
    assert_eq!(
        code(
            &provider
                .map_conversation(&conn, identity("conv-1", " "), 1, 100)
                .unwrap_err()
        ),
        ErrorCode::AccountMismatch
    );
    provider
        .map_conversation(&conn, mapped.clone(), 1, 100)
        .unwrap();
    assert_eq!(
        code(
            &provider
                .receive_inbound(&conn, "", inbound(&mapped, "msg-1", "hello"), 100)
                .unwrap_err()
        ),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(
            &provider
                .prepare_draft(&conn, &mapped, 1, " ", "hello", 100)
                .unwrap_err()
        ),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(
            &provider
                .advance_task_revision(&conn, &mapped, 0, 100)
                .unwrap_err()
        ),
        ErrorCode::InvalidInput
    );

    // Event capacity is bounded and requires host reconciliation.
    for i in 0..MAX_EVENTS {
        provider
            .receive_inbound(
                &conn,
                &format!("evt-{i}"),
                inbound(&mapped, &format!("msg-{i}"), "hello"),
                100,
            )
            .unwrap();
    }
    assert_eq!(
        code(
            &provider
                .receive_inbound(
                    &conn,
                    "evt-overflow",
                    inbound(&mapped, "msg-overflow", "hello"),
                    100,
                )
                .unwrap_err()
        ),
        ErrorCode::Unavailable
    );

    let expired = AccountBinding {
        expires_at_epoch_s: Some(99),
        ..conn
    };
    assert_eq!(
        code(&provider.list_read(&expired, &mapped, 100).unwrap_err()),
        ErrorCode::Expired
    );
}
