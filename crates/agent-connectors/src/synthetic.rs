//! Deterministic synthetic provider fixture for contract verification.
//!
//! This implementation keeps state strictly in memory for synthetic accounts.
//! It does not perform network requests, OAuth flows, credential persistence,
//! or scheduling, and must not be treated as live service integration.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    AccountBinding, Capability, CapabilityDeclaration, ConnectionStatus, Connector,
    ConnectorDescriptor, ConnectorError, Effect, ErrorCode, EventDisposition, EventEnvelope,
    EventReceipt, Invocation, InvocationPayload, Provider, ProviderManifest, Receipt,
    ReceiptPayload, SanitizedError, TypedInvocation, TypedReceipt,
};

pub const CAPABILITY_NOTES_READ: &str = "notes.read";
pub const CAPABILITY_NOTES_WRITE: &str = "notes.write";

pub const SCOPE_NOTES_READ: &str = "notes:read";
pub const SCOPE_NOTES_WRITE: &str = "notes:write";
pub const SCOPE_EVENTS_READ: &str = "events:read";

#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredNote {
    content: String,
    revision: u64,
}

type ResourceKey = (String, String, String);
type EventKey = (String, String, String);

/// In-memory synthetic provider implementing both [`Connector`] and [`Provider`].
///
/// Accounts and tenants are strictly isolated by `(tenant_id, account_id)`.
/// Direct unauthenticated calls through [`Connector::invoke`] are always denied.
pub struct SyntheticProvider {
    manifest: ProviderManifest,
    notes: BTreeMap<ResourceKey, StoredNote>,
    seen_events: BTreeSet<EventKey>,
}

impl SyntheticProvider {
    /// Creates a new synthetic provider with empty isolated storage.
    pub fn new() -> Self {
        let capabilities = vec![
            Capability {
                id: CAPABILITY_NOTES_READ.into(),
                effect: Effect::Read,
            },
            Capability {
                id: CAPABILITY_NOTES_WRITE.into(),
                effect: Effect::Mutate,
            },
        ];
        let manifest = ProviderManifest {
            id: "synthetic.notes".into(),
            version: "0.1.0".into(),
            display_name: "Synthetic Notes Provider".into(),
            descriptor: ConnectorDescriptor {
                id: "synthetic.notes".into(),
                capabilities: capabilities.clone(),
            },
            capabilities: vec![
                CapabilityDeclaration {
                    capability: capabilities[0].clone(),
                    required_scopes: vec![SCOPE_NOTES_READ.into()],
                    summary: "Read a synthetic note scoped to the bound account".into(),
                },
                CapabilityDeclaration {
                    capability: capabilities[1].clone(),
                    required_scopes: vec![SCOPE_NOTES_WRITE.into()],
                    summary: "Write a synthetic note scoped to the bound account".into(),
                },
            ],
        };
        Self {
            manifest,
            notes: BTreeMap::new(),
            seen_events: BTreeSet::new(),
        }
    }

    fn ensure_active(
        &self,
        connection: &AccountBinding,
        now_epoch_s: u64,
    ) -> Result<(), SanitizedError> {
        match connection.status {
            ConnectionStatus::Revoked => Err(SanitizedError::new(
                ErrorCode::Revoked,
                "connection has been revoked",
            )),
            ConnectionStatus::Disabled => Err(SanitizedError::new(
                ErrorCode::Denied,
                "connection is disabled",
            )),
            ConnectionStatus::Expired => Err(SanitizedError::new(
                ErrorCode::Expired,
                "connection lease has expired",
            )),
            ConnectionStatus::Active => {
                if connection.is_expired_at(now_epoch_s) {
                    Err(SanitizedError::new(
                        ErrorCode::Expired,
                        "connection lease has expired",
                    ))
                } else {
                    Ok(())
                }
            }
        }
    }

    fn ensure_binding_matches(
        &self,
        connection: &AccountBinding,
        connection_id: &str,
        account_id: &str,
    ) -> Result<(), SanitizedError> {
        if connection.connection_id != connection_id || connection.account_id != account_id {
            return Err(SanitizedError::new(
                ErrorCode::AccountMismatch,
                "invocation does not match the bound connection and account",
            ));
        }
        Ok(())
    }

    fn ensure_scopes(
        &self,
        connection: &AccountBinding,
        required: &[String],
    ) -> Result<(), SanitizedError> {
        for scope in required {
            if !connection.has_scope(scope) {
                return Err(SanitizedError::new(
                    ErrorCode::ScopeDenied,
                    format!("missing required scope: {scope}"),
                ));
            }
        }
        Ok(())
    }
}

impl Default for SyntheticProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Connector for SyntheticProvider {
    fn descriptor(&self) -> &ConnectorDescriptor {
        &self.manifest.descriptor
    }

    fn invoke(&self, _invocation: Invocation) -> Result<Receipt, ConnectorError> {
        // The low-level Connector trait carries no host-verified AccountBinding.
        // Callers must dispatch authorized operations through Provider::invoke_typed.
        Err(ConnectorError::Denied)
    }
}

impl Provider for SyntheticProvider {
    fn manifest(&self) -> &ProviderManifest {
        &self.manifest
    }

    fn discover(
        &self,
        connection: &AccountBinding,
        now_epoch_s: u64,
    ) -> Result<Vec<Capability>, SanitizedError> {
        self.ensure_active(connection, now_epoch_s)?;
        let caps = self
            .manifest
            .capabilities
            .iter()
            .filter(|decl| {
                decl.required_scopes
                    .iter()
                    .all(|scope| connection.has_scope(scope))
            })
            .map(|decl| decl.capability.clone())
            .collect();
        Ok(caps)
    }

    fn invoke_typed(
        &mut self,
        connection: &AccountBinding,
        invocation: TypedInvocation,
        now_epoch_s: u64,
    ) -> Result<TypedReceipt, SanitizedError> {
        self.ensure_active(connection, now_epoch_s)?;
        self.ensure_binding_matches(
            connection,
            &invocation.connection_id,
            &invocation.account_id,
        )?;

        let decl = self
            .manifest
            .capability(&invocation.capability_id)
            .ok_or_else(|| {
                SanitizedError::new(
                    ErrorCode::Unsupported,
                    format!("unsupported capability: {}", invocation.capability_id),
                )
            })?
            .clone();

        self.ensure_scopes(connection, &decl.required_scopes)?;

        let payload = match (invocation.capability_id.as_str(), invocation.payload) {
            (CAPABILITY_NOTES_READ, InvocationPayload::Read { resource }) => {
                if resource.trim().is_empty() {
                    return Err(SanitizedError::new(
                        ErrorCode::InvalidInput,
                        "resource identifier must not be empty",
                    ));
                }
                let key = (
                    connection.tenant_id.clone(),
                    connection.account_id.clone(),
                    resource.clone(),
                );
                let note = self.notes.get(&key).ok_or_else(|| {
                    SanitizedError::new(ErrorCode::Unavailable, "resource not found for account")
                })?;
                ReceiptPayload::Read {
                    resource,
                    content: note.content.clone(),
                    revision: note.revision,
                }
            }
            (CAPABILITY_NOTES_WRITE, InvocationPayload::Write { resource, content }) => {
                if resource.trim().is_empty() {
                    return Err(SanitizedError::new(
                        ErrorCode::InvalidInput,
                        "resource identifier must not be empty",
                    ));
                }
                let key = (
                    connection.tenant_id.clone(),
                    connection.account_id.clone(),
                    resource.clone(),
                );
                let next_rev = self.notes.get(&key).map_or(1, |n| n.revision + 1);
                self.notes.insert(
                    key,
                    StoredNote {
                        content,
                        revision: next_rev,
                    },
                );
                ReceiptPayload::Write {
                    resource,
                    revision: next_rev,
                }
            }
            _ => {
                return Err(SanitizedError::new(
                    ErrorCode::InvalidInput,
                    "invocation payload does not match capability",
                ));
            }
        };

        Ok(TypedReceipt {
            request_id: invocation.request_id,
            connection_id: connection.connection_id.clone(),
            account_id: connection.account_id.clone(),
            capability_id: invocation.capability_id,
            effect: decl.capability.effect,
            payload,
        })
    }

    fn refresh_lease(
        &self,
        connection: &mut AccountBinding,
        new_expires_at_epoch_s: u64,
        now_epoch_s: u64,
    ) -> Result<(), SanitizedError> {
        match connection.status {
            ConnectionStatus::Revoked => {
                return Err(SanitizedError::new(
                    ErrorCode::Revoked,
                    "cannot refresh a revoked connection",
                ));
            }
            ConnectionStatus::Disabled => {
                return Err(SanitizedError::new(
                    ErrorCode::Denied,
                    "cannot refresh a disabled connection",
                ));
            }
            ConnectionStatus::Active | ConnectionStatus::Expired => {}
        }
        if new_expires_at_epoch_s <= now_epoch_s {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "new expiration timestamp must be in the future",
            ));
        }
        connection.expires_at_epoch_s = Some(new_expires_at_epoch_s);
        connection.status = ConnectionStatus::Active;
        Ok(())
    }

    fn revoke(&self, connection: &mut AccountBinding) -> Result<(), SanitizedError> {
        connection.status = ConnectionStatus::Revoked;
        connection.expires_at_epoch_s = None;
        Ok(())
    }

    fn handle_event(
        &mut self,
        connection: &AccountBinding,
        event: EventEnvelope,
        now_epoch_s: u64,
    ) -> Result<EventReceipt, SanitizedError> {
        self.ensure_active(connection, now_epoch_s)?;
        self.ensure_binding_matches(connection, &event.connection_id, &event.account_id)?;
        if !connection.has_scope(SCOPE_EVENTS_READ) {
            return Err(SanitizedError::new(
                ErrorCode::ScopeDenied,
                format!("missing required scope: {SCOPE_EVENTS_READ}"),
            ));
        }
        if event.event_id.trim().is_empty() {
            return Err(SanitizedError::new(
                ErrorCode::InvalidInput,
                "event identifier must not be empty",
            ));
        }
        let key = (
            connection.tenant_id.clone(),
            connection.account_id.clone(),
            event.event_id.clone(),
        );
        let disposition = if self.seen_events.insert(key) {
            EventDisposition::Accepted
        } else {
            EventDisposition::Duplicate
        };
        Ok(EventReceipt {
            event_id: event.event_id,
            disposition,
        })
    }
}
