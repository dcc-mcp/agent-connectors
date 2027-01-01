//! Optional official messaging channel contract and deterministic vertical fixture.
//!
//! The host owns authorization, signed event verification, delivery retries and
//! scheduling. This module only validates provider-advertised capabilities,
//! stable external-to-task identity mapping and single-send receipt correlation.
//! No network I/O, unofficial personal-account automation, or channel fallback
//! occurs here. The fixture does not represent live provider integration.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::{
    AccountBinding, Capability, CapabilityDeclaration, ConnectionStatus, ConnectorDescriptor,
    Effect, ErrorCode, EventDisposition, EventReceipt, ProviderManifest, SanitizedError,
};

pub const CAPABILITY_INBOUND_EVENT: &str = "channel.inbound_event";
pub const CAPABILITY_LIST_READ: &str = "channel.list_read";
pub const CAPABILITY_DRAFT: &str = "channel.draft";
pub const CAPABILITY_SEND: &str = "channel.send";
pub const CAPABILITY_DELIVERY_RECEIPT: &str = "channel.delivery_receipt";

pub const SCOPE_CHANNEL_EVENTS: &str = "channel:events:read";
pub const SCOPE_CHANNEL_MESSAGES: &str = "channel:messages:read";
pub const SCOPE_CHANNEL_DRAFT: &str = "channel:draft:write";
pub const SCOPE_CHANNEL_SEND: &str = "channel:send:write";
pub const SCOPE_CHANNEL_RECEIPT: &str = "channel:receipts:read";

/// Maximum number of event-ID entries before the host must reconcile replay state.
pub const MAX_EVENTS: usize = 4096;
/// Bounded provider deduplication window for event IDs and send keys.
pub const DEDUP_WINDOW_S: u64 = 600;

/// Five-field external identity namespace for mapping and replay keys.
/// `task_identity` is the mapped target and never part of the namespace.
type ReplayKey = (String, String, String, String, String);

fn identity_replay_key(identity: &ChannelIdentity) -> ReplayKey {
    (
        identity.provider.clone(),
        identity.account_id.clone(),
        identity.tenant_id.clone(),
        identity.conversation_id.clone(),
        identity.user_id.clone(),
    )
}

fn event_replay_key(namespace: &ReplayKey, id: &str) -> (ReplayKey, String) {
    (namespace.clone(), id.into())
}

/// Capabilities a messaging provider can independently advertise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelCapability {
    InboundEvent,
    ListRead,
    Draft,
    Send,
    DeliveryReceipt,
}

impl ChannelCapability {
    pub fn id(self) -> &'static str {
        match self {
            Self::InboundEvent => CAPABILITY_INBOUND_EVENT,
            Self::ListRead => CAPABILITY_LIST_READ,
            Self::Draft => CAPABILITY_DRAFT,
            Self::Send => CAPABILITY_SEND,
            Self::DeliveryReceipt => CAPABILITY_DELIVERY_RECEIPT,
        }
    }

    pub fn effect(self) -> Effect {
        match self {
            Self::Draft | Self::Send => Effect::Mutate,
            Self::InboundEvent | Self::ListRead | Self::DeliveryReceipt => Effect::Read,
        }
    }

    pub fn required_scope(self) -> &'static str {
        match self {
            Self::InboundEvent => SCOPE_CHANNEL_EVENTS,
            Self::ListRead => SCOPE_CHANNEL_MESSAGES,
            Self::Draft => SCOPE_CHANNEL_DRAFT,
            Self::Send => SCOPE_CHANNEL_SEND,
            Self::DeliveryReceipt => SCOPE_CHANNEL_RECEIPT,
        }
    }
}

/// Explicit, stable mapping from an external channel conversation to an
/// authorized assistant task. Similar titles never establish a mapping.
///
/// All five fields form one external identity namespace; replay keys always
/// include the complete namespace so distinct bindings cannot collide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelIdentity {
    pub provider: String,
    pub account_id: String,
    pub tenant_id: String,
    pub conversation_id: String,
    pub user_id: String,
    pub task_identity: String,
}

impl ChannelIdentity {
    pub fn is_well_formed(&self) -> bool {
        [
            &self.provider,
            &self.account_id,
            &self.tenant_id,
            &self.conversation_id,
            &self.user_id,
            &self.task_identity,
        ]
        .iter()
        .all(|v| !v.trim().is_empty())
    }
}

/// An inbound external message bound to a stable channel identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboundMessage {
    pub conversation: ChannelIdentity,
    pub message_id: String,
    pub text: String,
}

/// Result of evaluating an inbound message against a mapped task identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    Dispatch,
    Duplicate,
}

/// Outbound text prepared for an authorized task and conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub conversation: ChannelIdentity,
    pub task_identity: String,
    pub task_revision: u64,
    pub send_key: String,
    pub text: String,
}

/// Confirmation that one prepared draft was sent at most once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub conversation: ChannelIdentity,
    pub send_key: String,
    pub delivery_id: String,
    pub status: DeliveryStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryStatus {
    Confirmed,
    /// Provider could not confirm final delivery; readback is required.
    Uncertain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SentMessage {
    conversation: ChannelIdentity,
    text: String,
    task_revision: u64,
    delivery_id: String,
    status: DeliveryStatus,
    sent_at: u64,
}

/// Provider capability and limitation declaration for an official messaging surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelDeclaration {
    pub provider: String,
    pub capabilities: Vec<ChannelCapability>,
    /// Capabilities unavailable for legal, API or authorization reasons.
    pub unsupported: Vec<(ChannelCapability, String)>,
    /// Documented provider deduplication window, if any.
    pub dedup_window_s: Option<u64>,
}

impl ChannelDeclaration {
    pub fn supports(&self, capability: ChannelCapability) -> bool {
        self.capabilities.contains(&capability)
    }

    pub fn limitation(&self, capability: ChannelCapability) -> Option<&str> {
        self.unsupported
            .iter()
            .find(|(cap, _)| *cap == capability)
            .map(|(_, reason)| reason.as_str())
    }
}

/// Official-provider adapter fixture that implements the independent capability
/// advertiser, stable identity mapping, deduplication and one-receipt handoff.
///
/// All state is in memory and scoped to the explicit mapping recorded by the host.
/// Unsupported capabilities are rejected with `ErrorCode::Unsupported` and the
/// exact documented limitation. No live user messages are sent by this fixture.
#[derive(Debug)]
pub struct ChannelProvider {
    manifest: ProviderManifest,
    declaration: ChannelDeclaration,
    mappings: BTreeMap<ReplayKey, ChannelIdentity>,
    messages: BTreeMap<(ReplayKey, String), InboundMessage>,
    events: BTreeMap<(ReplayKey, String), u64>,
    task_revisions: BTreeMap<String, u64>,
    sends: BTreeMap<(ReplayKey, String), SentMessage>,
    deliveries: BTreeMap<(ReplayKey, String), DeliveryReceipt>,
}

impl ChannelProvider {
    pub fn new(declaration: ChannelDeclaration) -> Result<Self, SanitizedError> {
        if declaration.provider.trim().is_empty()
            || declaration
                .dedup_window_s
                .is_some_and(|window| window == 0 || window > DEDUP_WINDOW_S)
        {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "invalid channel declaration",
            ));
        }
        let mut seen = Vec::new();
        let mut capabilities = Vec::new();
        let mut declarations = Vec::new();
        for cap in &declaration.capabilities {
            if declaration.limitation(*cap).is_some() || seen.contains(cap) {
                return Err(SanitizedError::new(
                    ErrorCode::InvalidInput,
                    "conflicting or duplicate channel capability declaration",
                ));
            }
            seen.push(*cap);
            let capability = Capability {
                id: cap.id().into(),
                effect: cap.effect(),
            };
            declarations.push(CapabilityDeclaration {
                capability: capability.clone(),
                required_scopes: vec![cap.required_scope().into()],
                summary: format!("Official channel capability: {}", cap.id()),
            });
            capabilities.push(capability);
        }
        let manifest = ProviderManifest {
            id: format!("channel.{}", declaration.provider),
            version: "0.1.0".into(),
            display_name: declaration.provider.clone(),
            descriptor: ConnectorDescriptor {
                id: format!("channel.{}", declaration.provider),
                capabilities,
            },
            capabilities: declarations,
        };
        Ok(Self {
            manifest,
            declaration,
            mappings: BTreeMap::new(),
            messages: BTreeMap::new(),
            events: BTreeMap::new(),
            task_revisions: BTreeMap::new(),
            sends: BTreeMap::new(),
            deliveries: BTreeMap::new(),
        })
    }

    pub fn manifest(&self) -> &ProviderManifest {
        &self.manifest
    }

    pub fn declaration(&self) -> &ChannelDeclaration {
        &self.declaration
    }

    /// Records the host-verified mapping between one external conversation and
    /// one authorized assistant task identity.
    pub fn map_conversation(
        &mut self,
        connection: &AccountBinding,
        identity: ChannelIdentity,
        task_revision: u64,
        now: u64,
    ) -> Result<(), SanitizedError> {
        active(connection, now)?;
        if connection.account_id != identity.account_id
            || connection.tenant_id != identity.tenant_id
            || self.declaration.provider != identity.provider
            || !identity.is_well_formed()
        {
            return Err(SanitizedError::new(
                ErrorCode::AccountMismatch,
                "channel identity does not match the bound account",
            ));
        }
        let key = identity_replay_key(&identity);
        if let Some(existing) = self.mappings.get(&key) {
            return if existing.task_identity == identity.task_identity {
                Ok(())
            } else {
                Err(SanitizedError::new(
                    ErrorCode::Conflict,
                    "conversation is mapped to a different task identity",
                ))
            };
        }
        if let Some(&current) = self.task_revisions.get(&identity.task_identity) {
            if current != task_revision {
                return Err(SanitizedError::new(
                    ErrorCode::Conflict,
                    "task revision does not match the current authorized revision",
                ));
            }
        } else {
            self.task_revisions
                .insert(identity.task_identity.clone(), task_revision);
        }
        self.mappings.insert(key, identity);
        Ok(())
    }

    fn require_capability(
        &self,
        cap: ChannelCapability,
        connection: &AccountBinding,
    ) -> Result<(), SanitizedError> {
        if !self.declaration.supports(cap) {
            let message = self
                .declaration
                .limitation(cap)
                .unwrap_or("capability is unavailable");
            return Err(SanitizedError::new(ErrorCode::Unsupported, message));
        }
        self.require_scope(cap.required_scope(), connection)
    }

    fn require_scope(
        &self,
        scope: &str,
        connection: &AccountBinding,
    ) -> Result<(), SanitizedError> {
        if !connection.has_scope(scope) {
            return Err(SanitizedError::new(
                ErrorCode::ScopeDenied,
                format!("missing required scope: {scope}"),
            ));
        }
        Ok(())
    }

    fn mapped(
        &self,
        connection: &AccountBinding,
        identity: &ChannelIdentity,
    ) -> Result<(), SanitizedError> {
        if self.declaration.provider != identity.provider {
            return Err(SanitizedError::new(
                ErrorCode::AccountMismatch,
                "channel identity does not belong to this provider",
            ));
        }
        if connection.account_id != identity.account_id
            || connection.tenant_id != identity.tenant_id
        {
            return Err(SanitizedError::new(
                ErrorCode::AccountMismatch,
                "channel identity does not match the bound account and tenant",
            ));
        }
        let key = identity_replay_key(identity);
        match self.mappings.get(&key) {
            Some(mapped) if mapped == identity => Ok(()),
            _ => Err(SanitizedError::new(
                ErrorCode::Denied,
                "no stable mapping for this channel conversation and user",
            )),
        }
    }

    /// Evaluates a signed, host-verified inbound event for its mapped task.
    pub fn receive_inbound(
        &mut self,
        connection: &AccountBinding,
        event_id: &str,
        message: InboundMessage,
        now: u64,
    ) -> Result<(EventReceipt, RouteDecision), SanitizedError> {
        active(connection, now)?;
        self.require_capability(ChannelCapability::InboundEvent, connection)?;
        if event_id.trim().is_empty() || message.message_id.trim().is_empty() {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "event and message identifiers must not be empty",
            ));
        }
        if self.declaration.provider != message.conversation.provider {
            return Err(SanitizedError::new(
                ErrorCode::AccountMismatch,
                "message does not belong to this provider",
            ));
        }
        self.mapped(connection, &message.conversation)?;

        let namespace = identity_replay_key(&message.conversation);
        let event_key = event_replay_key(&namespace, event_id);
        let message_key = event_replay_key(&namespace, &message.message_id);
        let dedup_window = self.declaration.dedup_window_s.unwrap_or(DEDUP_WINDOW_S);
        self.prune_events(now, dedup_window);
        if self.events.contains_key(&event_key) {
            return Ok((
                EventReceipt {
                    event_id: event_id.into(),
                    disposition: EventDisposition::Duplicate,
                },
                RouteDecision::Duplicate,
            ));
        }
        if self.events.len() >= MAX_EVENTS {
            return Err(SanitizedError::new(
                ErrorCode::Unavailable,
                "event replay capacity exhausted; reconcile with host history",
            ));
        }
        if self.messages.contains_key(&message_key) {
            self.events.insert(event_key, now);
            return Ok((
                EventReceipt {
                    event_id: event_id.into(),
                    disposition: EventDisposition::Accepted,
                },
                RouteDecision::Duplicate,
            ));
        }
        self.events.insert(event_key, now);
        self.messages.insert(message_key, message);
        Ok((
            EventReceipt {
                event_id: event_id.into(),
                disposition: EventDisposition::Accepted,
            },
            RouteDecision::Dispatch,
        ))
    }

    fn prune_events(&mut self, now: u64, window: u64) {
        self.events
            .retain(|_, seen| now.saturating_sub(*seen) <= window);
    }

    /// Lists the first page of read messages for one mapped conversation.
    pub fn list_read(
        &self,
        connection: &AccountBinding,
        conversation: &ChannelIdentity,
        now: u64,
    ) -> Result<Vec<InboundMessage>, SanitizedError> {
        active(connection, now)?;
        self.require_capability(ChannelCapability::ListRead, connection)?;
        self.mapped(connection, conversation)?;
        Ok(self
            .messages
            .values()
            .filter(|m| &m.conversation == conversation)
            .take(20)
            .cloned()
            .collect())
    }

    /// Prepares unsent result text for one mapped task conversation at an exact
    /// task revision. Explicit send authorization is still required.
    pub fn prepare_draft(
        &self,
        connection: &AccountBinding,
        conversation: &ChannelIdentity,
        task_revision: u64,
        send_key: &str,
        text: &str,
        now: u64,
    ) -> Result<Draft, SanitizedError> {
        active(connection, now)?;
        self.require_capability(ChannelCapability::Draft, connection)?;
        self.mapped(connection, conversation)?;
        if send_key.trim().is_empty() || text.trim().is_empty() || text.len() > 8192 {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "invalid send key or draft text",
            ));
        }
        let current = self
            .task_revisions
            .get(&conversation.task_identity)
            .copied()
            .ok_or_else(|| {
                SanitizedError::new(ErrorCode::Denied, "task revision is unavailable")
            })?;
        if task_revision != current {
            return Err(SanitizedError::new(
                ErrorCode::Conflict,
                "stale task revision",
            ));
        }
        Ok(Draft {
            conversation: conversation.clone(),
            task_identity: conversation.task_identity.clone(),
            task_revision,
            send_key: send_key.into(),
            text: text.into(),
        })
    }

    /// Sends one approved draft at most once and records its delivery receipt.
    pub fn send(
        &mut self,
        connection: &AccountBinding,
        draft: Draft,
        delivery_id: &str,
        status: DeliveryStatus,
        now: u64,
    ) -> Result<DeliveryReceipt, SanitizedError> {
        active(connection, now)?;
        self.require_capability(ChannelCapability::Send, connection)?;
        let namespace = identity_replay_key(&draft.conversation);
        let mapped_identity = self.mappings.get(&namespace).ok_or_else(|| {
            SanitizedError::new(
                ErrorCode::Denied,
                "no stable mapping for this channel conversation and user",
            )
        })?;
        self.mapped(connection, mapped_identity)?;
        if draft.task_identity != mapped_identity.task_identity {
            return Err(SanitizedError::new(
                ErrorCode::Denied,
                "draft task identity does not match the mapped conversation",
            ));
        }
        if delivery_id.trim().is_empty() {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "delivery identifier must not be empty",
            ));
        }
        let current = self
            .task_revisions
            .get(&mapped_identity.task_identity)
            .copied()
            .ok_or_else(|| {
                SanitizedError::new(ErrorCode::Denied, "task revision is unavailable")
            })?;
        if draft.task_revision != current {
            return Err(SanitizedError::new(
                ErrorCode::Conflict,
                "stale task revision",
            ));
        }
        let send_key = event_replay_key(&namespace, &draft.send_key);
        let window = self.declaration.dedup_window_s.unwrap_or(DEDUP_WINDOW_S);
        if let Some(previous) = self.sends.get(&send_key) {
            return if now.saturating_sub(previous.sent_at) > window {
                Err(SanitizedError::new(
                    ErrorCode::Conflict,
                    "send key replay window expired; reconcile before retrying",
                ))
            } else if previous.conversation == draft.conversation
                && previous.text == draft.text
                && previous.task_revision == draft.task_revision
            {
                let receipt = self
                    .deliveries
                    .get(&send_key)
                    .expect("sent draft has a receipt")
                    .clone();
                Ok(receipt)
            } else {
                Err(SanitizedError::new(
                    ErrorCode::Conflict,
                    "send key reused with different content",
                ))
            };
        }
        let receipt = DeliveryReceipt {
            conversation: draft.conversation.clone(),
            send_key: draft.send_key.clone(),
            delivery_id: delivery_id.into(),
            status,
        };
        self.sends.insert(
            send_key.clone(),
            SentMessage {
                conversation: draft.conversation.clone(),
                text: draft.text,
                task_revision: draft.task_revision,
                delivery_id: receipt.delivery_id.clone(),
                status: receipt.status,
                sent_at: now,
            },
        );
        self.deliveries.insert(send_key, receipt.clone());
        Ok(receipt)
    }

    /// Reads back the delivery receipt for a sent key, including uncertain deliveries.
    pub fn read_delivery_receipt(
        &self,
        connection: &AccountBinding,
        conversation: &ChannelIdentity,
        send_key: &str,
        now: u64,
    ) -> Result<DeliveryReceipt, SanitizedError> {
        active(connection, now)?;
        self.require_capability(ChannelCapability::DeliveryReceipt, connection)?;
        self.mapped(connection, conversation)?;
        let key = event_replay_key(&identity_replay_key(conversation), send_key);
        self.deliveries.get(&key).cloned().ok_or_else(|| {
            SanitizedError::new(ErrorCode::Unavailable, "delivery receipt not found")
        })
    }

    /// Simulates the host advancing an authorized task to a new revision.
    pub fn advance_task_revision(
        &mut self,
        connection: &AccountBinding,
        conversation: &ChannelIdentity,
        new_revision: u64,
        now: u64,
    ) -> Result<(), SanitizedError> {
        active(connection, now)?;
        self.mapped(connection, conversation)?;
        let current = self
            .task_revisions
            .get(&conversation.task_identity)
            .copied()
            .unwrap_or(0);
        if new_revision <= current {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "task revision must advance",
            ));
        }
        self.task_revisions
            .insert(conversation.task_identity.clone(), new_revision);
        Ok(())
    }

    /// Marks the bound connection revoked in the host's account binding.
    pub fn revoke(&self, connection: &mut AccountBinding) -> Result<(), SanitizedError> {
        connection.status = ConnectionStatus::Revoked;
        connection.expires_at_epoch_s = None;
        Ok(())
    }

    /// Returns the number of real sends recorded (deduplicated retries excluded).
    pub fn send_count(&self) -> usize {
        self.sends.len()
    }

    /// Removes expired event replay entries when the provider window lapses.
    pub fn prune_replay_state(&mut self, now: u64) {
        let window = self.declaration.dedup_window_s.unwrap_or(DEDUP_WINDOW_S);
        self.prune_events(now, window);
    }
}

fn active(connection: &AccountBinding, now: u64) -> Result<(), SanitizedError> {
    match connection.status {
        ConnectionStatus::Revoked => Err(SanitizedError::new(
            ErrorCode::Revoked,
            "channel connection has been revoked",
        )),
        ConnectionStatus::Disabled => Err(SanitizedError::new(
            ErrorCode::Denied,
            "channel connection is disabled",
        )),
        ConnectionStatus::Expired => Err(SanitizedError::new(
            ErrorCode::Expired,
            "channel connection lease has expired",
        )),
        ConnectionStatus::Active if connection.is_expired_at(now) => Err(SanitizedError::new(
            ErrorCode::Expired,
            "channel connection lease has expired",
        )),
        ConnectionStatus::Active => Ok(()),
    }
}

/// Bounded replay window for an official messaging provider.
pub fn dedup_window() -> Duration {
    Duration::from_secs(DEDUP_WINDOW_S)
}
