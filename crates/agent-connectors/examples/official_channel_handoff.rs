//! Independent consumer of the deterministic official messaging channel fixture.
//!
//! This client uses only the public contract and a host-provided fixture; it
//! performs no network I/O and sends no live user messages.

use agent_connectors::{
    channel::{
        DEDUP_WINDOW_S, SCOPE_CHANNEL_DRAFT, SCOPE_CHANNEL_EVENTS, SCOPE_CHANNEL_MESSAGES,
        SCOPE_CHANNEL_RECEIPT, SCOPE_CHANNEL_SEND,
    },
    AccountBinding, ChannelCapability, ChannelDeclaration, ChannelIdentity, ChannelProvider,
    ConnectionStatus, DeliveryStatus, EventDisposition, InboundMessage, RouteDecision,
};

fn execute_handoff(provider: &mut ChannelProvider, binding: &AccountBinding, now: u64) {
    let mapped = ChannelIdentity {
        provider: "official-chat".into(),
        account_id: binding.account_id.clone(),
        tenant_id: binding.tenant_id.clone(),
        conversation_id: "conv-42".into(),
        user_id: "user-7".into(),
        task_identity: "task-report-1".into(),
    };
    provider
        .map_conversation(binding, mapped.clone(), 1, now)
        .unwrap();

    let inbound = InboundMessage {
        conversation: mapped.clone(),
        message_id: "msg-1".into(),
        text: "prepare harmless report".into(),
    };
    let (event, decision) = provider
        .receive_inbound(binding, "evt-1", inbound.clone(), now)
        .unwrap();
    assert_eq!(event.disposition, EventDisposition::Accepted);
    assert_eq!(decision, RouteDecision::Dispatch);

    let (repeat, repeat_decision) = provider
        .receive_inbound(binding, "evt-1", inbound, now + 1)
        .unwrap();
    assert_eq!(repeat.disposition, EventDisposition::Duplicate);
    assert_eq!(repeat_decision, RouteDecision::Duplicate);

    let draft = provider
        .prepare_draft(binding, &mapped, 1, "send-1", "report ready", now + 2)
        .unwrap();
    let receipt = provider
        .send(
            binding,
            draft.clone(),
            "delivery-1",
            DeliveryStatus::Confirmed,
            now + 3,
        )
        .unwrap();
    let retry = provider
        .send(
            binding,
            draft,
            "delivery-retry",
            DeliveryStatus::Confirmed,
            now + 4,
        )
        .unwrap();
    assert_eq!(retry, receipt);
    assert_eq!(provider.send_count(), 1);

    let readback = provider
        .read_delivery_receipt(binding, &mapped, "send-1", now + 5)
        .unwrap();
    assert_eq!(readback.conversation.task_identity, "task-report-1");
    assert_eq!(
        provider.list_read(binding, &mapped, now + 6).unwrap().len(),
        1
    );
}

fn main() {
    let declaration = ChannelDeclaration {
        provider: "official-chat".into(),
        capabilities: vec![
            ChannelCapability::InboundEvent,
            ChannelCapability::ListRead,
            ChannelCapability::Draft,
            ChannelCapability::Send,
            ChannelCapability::DeliveryReceipt,
        ],
        unsupported: Vec::new(),
        dedup_window_s: Some(DEDUP_WINDOW_S),
    };
    let binding = AccountBinding {
        connection_id: "conn-42".into(),
        account_id: "acct-42".into(),
        tenant_id: "tenant-42".into(),
        granted_scopes: vec![
            SCOPE_CHANNEL_EVENTS.into(),
            SCOPE_CHANNEL_MESSAGES.into(),
            SCOPE_CHANNEL_DRAFT.into(),
            SCOPE_CHANNEL_SEND.into(),
            SCOPE_CHANNEL_RECEIPT.into(),
        ],
        status: ConnectionStatus::Active,
        expires_at_epoch_s: Some(1000),
    };

    let mut first_client = ChannelProvider::new(declaration.clone()).unwrap();
    execute_handoff(&mut first_client, &binding, 100);

    // Service restart with a second independent client instance.
    let mut second_client = ChannelProvider::new(declaration).unwrap();
    execute_handoff(&mut second_client, &binding, 200);
    assert_eq!(first_client.send_count(), 1);
    assert_eq!(second_client.send_count(), 1);

    let limited = ChannelProvider::new(ChannelDeclaration {
        provider: "official-chat".into(),
        capabilities: vec![ChannelCapability::InboundEvent],
        unsupported: vec![(
            ChannelCapability::Send,
            "official API requires a separate send grant".into(),
        )],
        dedup_window_s: None,
    })
    .unwrap();
    assert!(limited
        .manifest()
        .capability(ChannelCapability::Send.id())
        .is_none());
}
