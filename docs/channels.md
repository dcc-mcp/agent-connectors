# Official messaging channels

The `channel` module in `agent-connectors` adds an optional, provider-neutral
contract for official enterprise messaging surfaces. It is a deterministic,
in-memory fixture for contract verification, not a live messaging integration.

## Capability advertising

A `ChannelDeclaration` advertises each capability independently:

| Capability | Effect | Required scope |
| --- | --- | --- |
| `channel.inbound_event` | Read | `channel:events:read` |
| `channel.list_read` | Read | `channel:messages:read` |
| `channel.draft` | Mutate | `channel:draft:write` |
| `channel.send` | Mutate | `channel:send:write` |
| `channel.delivery_receipt` | Read | `channel:receipts:read` |

Capabilities that an official API does not legally or reliably expose must be
listed in `unsupported` with the exact limitation. Unsupported capabilities fail
with `ErrorCode::Unsupported` and that documented message instead of a fallback.
Declaring the same capability as both supported and unsupported is rejected.

## Stable task identity

`ChannelIdentity` maps `(provider, account_id, tenant_id, conversation_id,
user_id)` to one `task_identity`. The host supplies and verifies this mapping.
A similar thread title, a different conversation, a different user, or a
different bound account never continues an existing assistant task. All calls
fail closed with `ErrorCode::AccountMismatch` or `ErrorCode::Denied`.

## Same-task handoff fixture

1. `receive_inbound` verifies the signed, host-verified event ID and the mapped
   identity, returns `EventDisposition` and `RouteDecision`, and deduplicates
   repeated event IDs and message IDs.
2. `list_read` returns the first page of messages for the mapped conversation.
3. `prepare_draft` produces unsent text at an exact task revision. No recipient
   is selected and no service draft is created.
4. `send` requires a separate explicit authorization and a stable `send_key`,
   sends at most once within the provider dedup window, and returns a
   `DeliveryReceipt` mapped back to the same `ChannelIdentity`.
5. `read_delivery_receipt` reads back the mapped receipt, distinguishing
   `Confirmed` from `Uncertain` delivery instead of simulating success.

`advance_task_revision` makes previous drafts and sends fail with
`ErrorCode::Conflict`. Duplicate events, redelivered messages and send retries
never dispatch or send a second time. All replay keys include the complete
provider-defined identity namespace, so distinct accounts, tenants,
conversations and users do not collide.

`MAX_EVENTS` (4096) bounds only the `events` map holding event-ID entries, and
`DEDUP_WINDOW_S` (600) governs pruning of those entries. Message IDs, send
records and receipt records are not bounded by these constants and may
accumulate across windows in this in-memory fixture. The host owns durable
replay history, lifecycle cleanup and reconciliation after the provider dedup
window lapses; do not rely on unlimited provider-side deduplication.

## Host ownership and acceptance boundary

The host owns OAuth/scoped grants, signature verification, replay history,
reconnect, consent, retries and scheduling. This crate performs no network I/O,
credential storage or channel fallback. Only official provider APIs with an
isolated fixture or test bot may be used; no unofficial personal-account
automation or platform restriction workaround is supported.

Run the offline two-client and restart fixture with
`vx cargo run -p agent-connectors --example official_channel_handoff`.
Live provider integration, real delivery confirmation and multi-client
production handoff require separate scoped authorization and acceptance.
