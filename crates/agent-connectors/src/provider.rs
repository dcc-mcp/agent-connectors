//! Typed provider manifest, account binding, event deduplication, and sanitized error contracts.
//!
//! These types define the host-facing provider boundary without storing credentials,
//! performing network I/O, or duplicating the host scheduler.

use std::fmt;

use crate::{Capability, ConnectorDescriptor, ConnectorError, Effect};

/// Explicit capability metadata paired with bounded scope requirements.
///
/// Declarations are policy inputs for the host, never authorization grants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityDeclaration {
    pub capability: Capability,
    pub required_scopes: Vec<String>,
    pub summary: String,
}

/// Explicit manifest describing a connector provider and its declared capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderManifest {
    pub id: String,
    pub version: String,
    pub display_name: String,
    pub descriptor: ConnectorDescriptor,
    pub capabilities: Vec<CapabilityDeclaration>,
}

impl ProviderManifest {
    /// Returns the declaration for a capability identifier, if supported.
    pub fn capability(&self, capability_id: &str) -> Option<&CapabilityDeclaration> {
        self.capabilities
            .iter()
            .find(|decl| decl.capability.id == capability_id)
    }

    /// Returns the required scopes for a capability identifier, if supported.
    pub fn required_scopes_for(&self, capability_id: &str) -> Option<&[String]> {
        self.capability(capability_id)
            .map(|decl| decl.required_scopes.as_slice())
    }
}

/// Lifecycle state of an opaque account binding managed by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Active,
    Expired,
    Revoked,
    Disabled,
}

/// Token-free account binding reference passed by the authorizing host.
///
/// Raw access tokens, refresh tokens, passwords, and secrets never appear here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBinding {
    pub connection_id: String,
    pub account_id: String,
    pub tenant_id: String,
    pub granted_scopes: Vec<String>,
    pub status: ConnectionStatus,
    pub expires_at_epoch_s: Option<u64>,
}

impl AccountBinding {
    /// Returns whether the binding explicitly includes the requested scope.
    pub fn has_scope(&self, scope: &str) -> bool {
        self.granted_scopes.iter().any(|s| s == scope)
    }

    /// Returns whether the binding is expired at the given UNIX epoch timestamp.
    pub fn is_expired_at(&self, now_epoch_s: u64) -> bool {
        self.status == ConnectionStatus::Expired
            || self
                .expires_at_epoch_s
                .is_some_and(|exp| exp <= now_epoch_s)
    }
}

/// Typed operation payload for deterministic read and write invocations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvocationPayload {
    Read { resource: String },
    Write { resource: String, content: String },
}

/// Typed invocation bound explicitly to a connection, account, capability, and request ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedInvocation {
    pub connection_id: String,
    pub account_id: String,
    pub capability_id: String,
    pub request_id: String,
    pub payload: InvocationPayload,
}

/// Typed operation outcome returned in a correlated receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiptPayload {
    Read {
        resource: String,
        content: String,
        revision: u64,
    },
    Write {
        resource: String,
        revision: u64,
    },
}

/// Correlated receipt verifying the target connection, account, capability, and request ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedReceipt {
    pub request_id: String,
    pub connection_id: String,
    pub account_id: String,
    pub capability_id: String,
    pub effect: Effect,
    pub payload: ReceiptPayload,
}

/// Event delivery envelope scoped to a connection and account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventEnvelope {
    pub event_id: String,
    pub connection_id: String,
    pub account_id: String,
    pub kind: String,
    pub payload: String,
}

/// Idempotent event handling outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventDisposition {
    Accepted,
    Duplicate,
}

/// Receipt emitted after evaluating an event delivery for deduplication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventReceipt {
    pub event_id: String,
    pub disposition: EventDisposition,
}

/// Stable, machine-readable error categories for the typed provider boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    Unsupported,
    Denied,
    Expired,
    Revoked,
    ScopeDenied,
    AccountMismatch,
    Cancelled,
    Unavailable,
    InvalidInput,
    Conflict,
    Failed,
}

/// Error value whose message is redacted at construction to prevent secret leakage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanitizedError {
    code: ErrorCode,
    message: String,
}

impl SanitizedError {
    /// Creates a sanitized error, redacting common credential patterns from `message`.
    pub fn new(code: ErrorCode, message: impl AsRef<str>) -> Self {
        Self {
            code,
            message: redact_sensitive(message.as_ref()),
        }
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Maps the typed provider error back to the minimal core `ConnectorError`.
    pub fn to_connector_error(&self) -> ConnectorError {
        match self.code {
            ErrorCode::Unsupported => ConnectorError::Unsupported,
            ErrorCode::Denied
            | ErrorCode::Expired
            | ErrorCode::Revoked
            | ErrorCode::ScopeDenied
            | ErrorCode::AccountMismatch
            | ErrorCode::Conflict => ConnectorError::Denied,
            ErrorCode::Cancelled => ConnectorError::Cancelled,
            ErrorCode::Unavailable => ConnectorError::Unavailable,
            ErrorCode::InvalidInput => ConnectorError::InvalidInput,
            ErrorCode::Failed => ConnectorError::Failed,
        }
    }
}

impl fmt::Display for SanitizedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for SanitizedError {}

/// Scrubs common bearer and key-value secret patterns from diagnostic text.
pub fn redact_sensitive(input: &str) -> String {
    const BEARER_PREFIX: &str = "bearer ";
    const KV_KEYS: &[&str] = &[
        "access_token=",
        "refresh_token=",
        "api_key=",
        "token=",
        "secret=",
        "password=",
    ];

    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let lower = rest.to_ascii_lowercase();

        if lower.starts_with(BEARER_PREFIX) {
            out.push_str(&rest[..BEARER_PREFIX.len()]);
            out.push_str("[REDACTED]");
            let after_prefix = &rest[BEARER_PREFIX.len()..];
            let skip = after_prefix
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\''))
                .unwrap_or(after_prefix.len());
            rest = &after_prefix[skip..];
            continue;
        }

        if let Some(key) = KV_KEYS.iter().find(|k| lower.starts_with(*k)) {
            out.push_str(&rest[..key.len()]);
            out.push_str("[REDACTED]");
            let after_key = &rest[key.len()..];
            let skip = after_key
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\''))
                .unwrap_or(after_key.len());
            rest = &after_key[skip..];
            continue;
        }

        let ch = rest.chars().next().expect("non-empty slice");
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }

    out
}

/// Typed provider boundary for discovery, isolated read/write invocation,
/// host-driven lease refresh/revocation, and idempotent event handling.
///
/// Implementing this trait grants no authorization; callers must pass an
/// explicitly approved [`AccountBinding`] owned by the host runtime.
pub trait Provider {
    fn manifest(&self) -> &ProviderManifest;

    /// Lists capabilities available to the given binding after checking lifecycle state.
    fn discover(
        &self,
        connection: &AccountBinding,
        now_epoch_s: u64,
    ) -> Result<Vec<Capability>, SanitizedError>;

    /// Executes a typed read or write invocation for the bound account.
    fn invoke_typed(
        &mut self,
        connection: &AccountBinding,
        invocation: TypedInvocation,
        now_epoch_s: u64,
    ) -> Result<TypedReceipt, SanitizedError>;

    /// Advances the binding lease expiration when the host reports a refresh.
    ///
    /// Revoked or disabled bindings cannot be reactivated by refresh.
    fn refresh_lease(
        &self,
        connection: &mut AccountBinding,
        new_expires_at_epoch_s: u64,
        now_epoch_s: u64,
    ) -> Result<(), SanitizedError>;

    /// Marks the binding revoked so subsequent calls fail explicitly with no fallback.
    fn revoke(&self, connection: &mut AccountBinding) -> Result<(), SanitizedError>;

    /// Processes an account-scoped event idempotently, deduplicating repeated event IDs.
    fn handle_event(
        &mut self,
        connection: &AccountBinding,
        event: EventEnvelope,
        now_epoch_s: u64,
    ) -> Result<EventReceipt, SanitizedError>;
}
