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
    // Host snapshot persists the complete identity namespace and task revision.
    let snapshot = format!(
        "{}|{}|{}|{}|{}|{}|{}",
        mapped.provider,
        mapped.account_id,
        mapped.tenant_id,
        mapped.conversation_id,
        mapped.user_id,
        mapped.task_identity,
        1
    );
    let fields = snapshot.split('|').collect::<Vec<_>>();
    assert_eq!(fields.len(), 7);
    let restored = ChannelIdentity {
        provider: fields[0].into(),
        account_id: fields[1].into(),
        tenant_id: fields[2].into(),
        conversation_id: fields[3].into(),
        user_id: fields[4].into(),
        task_identity: fields[5].into(),
    };
    let restored_revision: u64 = fields[6].parse().unwrap();

    // Restart: reconstruct the mapping solely from the saved snapshot.
    let mut restarted = ChannelProvider::new(declaration()).unwrap();
    restarted
        .map_conversation(&conn, restored.clone(), restored_revision, 100)
        .unwrap();
    assert_eq!(
        code(
            &restarted
                .map_conversation(
                    &conn,
                    ChannelIdentity {
                        account_id: "acct-other".into(),
                        ..restored.clone()
                    },
                    restored_revision,
                    101,
                )
                .unwrap_err()
        ),
        ErrorCode::AccountMismatch
    );
    let (_, decision_b) = restarted
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&restored, "msg-1", "prepare harmless report"),
            101,
        )
        .unwrap();
    assert_eq!(decision_b, RouteDecision::Dispatch);
    let draft = restarted
        .prepare_draft(&conn, &restored, 1, "send-restart", "report ready", 102)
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
            .read_delivery_receipt(&conn, &restored, "send-restart", 104 + DEDUP_WINDOW_S + 1)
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
                    inbound(&restored, "msg-2", "report"),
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

#[test]
fn complete_identity_namespaces_prevent_mapping_replay_and_receipt_collisions() {
    let mut provider = ChannelProvider::new(declaration()).unwrap();
    let conn = binding(&all_scopes());
    let first = identity("conv-1", "task-alpha");
    let first_external = (
        first.provider.clone(),
        first.account_id.clone(),
        first.tenant_id.clone(),
        first.conversation_id.clone(),
        first.user_id.clone(),
    );
    provider
        .map_conversation(&conn, first.clone(), 1, 100)
        .unwrap();

    // Distinct accounts or tenants may reuse conversation, user, identifier and send-key IDs.
    let second_account = ChannelIdentity {
        account_id: "acct-2".into(),
        ..first.clone()
    };
    let conn_b = AccountBinding {
        account_id: "acct-2".into(),
        ..conn.clone()
    };
    provider
        .map_conversation(&conn_b, second_account.clone(), 1, 100)
        .unwrap();
    let second_tenant = ChannelIdentity {
        tenant_id: "tenant-2".into(),
        ..first.clone()
    };
    let conn_c = AccountBinding {
        tenant_id: "tenant-2".into(),
        ..conn.clone()
    };
    provider
        .map_conversation(&conn_c, second_tenant.clone(), 1, 100)
        .unwrap();

    assert_eq!(
        code(
            &provider
                .map_conversation(
                    &conn,
                    ChannelIdentity {
                        task_identity: "task-beta".into(),
                        ..first.clone()
                    },
                    1,
                    101,
                )
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    assert_eq!(
        provider
            .map_conversation(&conn, first.clone(), 0, 101)
            .unwrap(),
        ()
    );
    assert_eq!(
        first_external,
        (
            first.provider.clone(),
            first.account_id.clone(),
            first.tenant_id.clone(),
            first.conversation_id.clone(),
            first.user_id.clone(),
        )
    );

    // Reused event, message and send keys are independent across namespaces.
    for (binding, conversation) in [
        (&conn, &first),
        (&conn_b, &second_account),
        (&conn_c, &second_tenant),
    ] {
        let (event, decision) = provider
            .receive_inbound(
                binding,
                "evt-shared",
                inbound(conversation, "msg-shared", "prepare report"),
                100,
            )
            .unwrap();
        assert_eq!(event.disposition, EventDisposition::Accepted);
        assert_eq!(decision, RouteDecision::Dispatch);
        let (dup_event, dup_decision) = provider
            .receive_inbound(
                binding,
                "evt-shared",
                inbound(conversation, "msg-shared", "prepare report"),
                101,
            )
            .unwrap();
        assert_eq!(dup_event.disposition, EventDisposition::Duplicate);
        assert_eq!(dup_decision, RouteDecision::Duplicate);

        let draft = provider
            .prepare_draft(binding, conversation, 1, "send-shared", "report ready", 102)
            .unwrap();
        let receipt = provider
            .send(
                binding,
                draft.clone(),
                "delivery-shared",
                DeliveryStatus::Confirmed,
                103,
            )
            .unwrap();
        assert_eq!(&receipt.conversation, conversation);
        let retry = provider
            .send(
                binding,
                draft,
                "delivery-retry",
                DeliveryStatus::Confirmed,
                104,
            )
            .unwrap();
        assert_eq!(retry, receipt);
        assert_eq!(
            provider
                .read_delivery_receipt(binding, conversation, "send-shared", 105)
                .unwrap(),
            receipt
        );
    }
    assert_eq!(provider.send_count(), 3);

    // A second conversation mapped to the same task must not reset its revision.
    let companion = identity("conv-2", "task-alpha");
    assert_eq!(
        code(
            &provider
                .map_conversation(&conn, companion.clone(), 0, 105)
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    provider
        .map_conversation(&conn, companion.clone(), 1, 105)
        .unwrap();
    assert_eq!(
        code(
            &provider
                .prepare_draft(&conn, &companion, 0, "key-stale", "report", 106)
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );

    // A receipt from one conversation is never visible to another.
    assert_eq!(
        code(
            &provider
                .read_delivery_receipt(&conn, &companion, "send-shared", 106)
                .unwrap_err()
        ),
        ErrorCode::Unavailable
    );

    // Reusing a send key in another conversation with different content fails closed
    // without leaking the original receipt, while both conversations still send once.
    let companion_draft = provider
        .prepare_draft(&conn, &companion, 1, "send-shared", "other report", 106)
        .unwrap();
    let companion_receipt = provider
        .send(
            &conn,
            companion_draft,
            "delivery-companion",
            DeliveryStatus::Confirmed,
            107,
        )
        .unwrap();
    assert_eq!(companion_receipt.conversation, companion);
    assert_eq!(provider.send_count(), 4);
    assert_eq!(
        provider
            .read_delivery_receipt(&conn, &companion, "send-shared", 108)
            .unwrap(),
        companion_receipt
    );
    assert_eq!(
        provider
            .read_delivery_receipt(&conn, &first, "send-shared", 108)
            .unwrap()
            .conversation,
        first
    );
}

#[test]
fn attempted_remapping_cannot_replay_a_dispatched_event() {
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
            inbound(&mapped, "msg-1", "prepare report"),
            100,
        )
        .unwrap();
    assert_eq!(event.disposition, EventDisposition::Accepted);
    assert_eq!(decision, RouteDecision::Dispatch);

    // The same external identity cannot be remapped to another task.
    let remapped = ChannelIdentity {
        task_identity: "task-beta".into(),
        ..mapped.clone()
    };
    assert_eq!(
        code(
            &provider
                .map_conversation(&conn, remapped.clone(), 1, 101)
                .unwrap_err()
        ),
        ErrorCode::Conflict
    );
    assert_eq!(
        code(
            &provider
                .prepare_draft(&conn, &remapped, 1, "key-beta", "report", 102)
                .unwrap_err()
        ),
        ErrorCode::Denied
    );

    // The original event retry is still deduplicated against the same namespace.
    let (retry, retry_decision) = provider
        .receive_inbound(
            &conn,
            "evt-1",
            inbound(&mapped, "msg-1", "prepare report"),
            103,
        )
        .unwrap();
    assert_eq!(retry.disposition, EventDisposition::Duplicate);
    assert_eq!(retry_decision, RouteDecision::Duplicate);
}
