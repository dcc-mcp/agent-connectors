//! Optional host-mediated read adapters.
#![forbid(unsafe_code)]
#![cfg(any(
    feature = "github",
    feature = "outlook",
    feature = "gmail",
    feature = "custom-app"
))]

mod app;
mod host;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use agent_connectors::{
    AccountBinding, Capability, CapabilityDeclaration, ConnectionStatus, Connector,
    ConnectorDescriptor, ConnectorError, Effect, ErrorCode, EventDisposition, EventEnvelope,
    EventReceipt, Invocation, InvocationPayload, Provider, ProviderManifest, Receipt,
    ReceiptPayload, SanitizedError, TypedInvocation, TypedReceipt,
};
pub use app::App;
pub use host::*;

const TIMEOUT: Duration = Duration::from_secs(5);
const LIST: &str = "items.list";
const READ: &str = "items.read";
/// The host must persist its own replay history across adapter instances.
pub const MAX_EVENTS: usize = 4096;

fn error(code: ErrorCode) -> SanitizedError {
    SanitizedError::new(code, "read adapter rejected the operation")
}

fn host_error(err: ConnectorError) -> SanitizedError {
    error(match err {
        ConnectorError::Unsupported => ErrorCode::Unsupported,
        ConnectorError::Denied => ErrorCode::Denied,
        ConnectorError::Cancelled => ErrorCode::Cancelled,
        ConnectorError::Unavailable => ErrorCode::Unavailable,
        ConnectorError::InvalidInput => ErrorCode::InvalidInput,
        ConnectorError::Failed => ErrorCode::Failed,
    })
}

fn identifier(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=".contains(&b))
}

fn active(binding: &AccountBinding, now: u64) -> Result<(), SanitizedError> {
    match binding.status {
        ConnectionStatus::Revoked => Err(error(ErrorCode::Revoked)),
        ConnectionStatus::Disabled => Err(error(ErrorCode::Denied)),
        _ if binding.is_expired_at(now) => Err(error(ErrorCode::Expired)),
        _ => Ok(()),
    }
}

/// One host-approved binding and resource selection. Rebind after a change
/// of identity, consent, installation, environment or skill version.
pub struct ReadProvider<H> {
    host: H,
    app: App,
    target: Target,
    manifest: ProviderManifest,
    scope: String,
    collection: String,
    selected: Vec<String>,
    events_allowed: bool,
    revoked: Cell<bool>,
    expiry: Cell<Option<u64>>,
    events: BTreeMap<String, String>,
    changed_at: u64,
}

impl<H: Host> ReadProvider<H> {
    /// Bind a host-approved selection, resolving the installed skill when applicable.
    /// The caller supplies opaque IDs and the authoritative time in Unix seconds.
    pub fn bind(
        host: H,
        app: App,
        binding: &AccountBinding,
        collection: &str,
        selected: &[&str],
        now: u64,
    ) -> Result<Self, SanitizedError> {
        active(binding, now)?;
        if ![
            &binding.account_id,
            &binding.connection_id,
            &binding.tenant_id,
        ]
        .into_iter()
        .all(|id| identifier(id))
            || !app.valid_collection(collection)
            || !(1..=PAGE_SIZE).contains(&selected.len())
            || selected
                .iter()
                .enumerate()
                .any(|(i, id)| !app.valid_id(id) || selected[..i].contains(id))
        {
            return Err(error(ErrorCode::InvalidInput));
        }
        let (id, scope) = app.profile();
        if !binding.has_scope(&scope) {
            return Err(error(ErrorCode::ScopeDenied));
        }
        let target = Target {
            provider_id: id.clone(),
            connection_id: binding.connection_id.clone(),
            account_id: binding.account_id.clone(),
            tenant_id: binding.tenant_id.clone(),
        };
        let (host, version, list, read) = Self::resolve(host, &app, &target)?;
        let capabilities: Vec<_> = [
            (LIST, list, "List selected IDs on the first page"),
            (READ, read, "Read the title of one selected item"),
        ]
        .into_iter()
        .filter(|(_, supported, _)| *supported)
        .map(|(name, _, summary)| CapabilityDeclaration {
            capability: Capability {
                id: name.into(),
                effect: Effect::Read,
            },
            required_scopes: vec![scope.clone()],
            summary: summary.into(),
        })
        .collect();
        let manifest = ProviderManifest {
            descriptor: ConnectorDescriptor {
                id: id.clone(),
                capabilities: capabilities.iter().map(|d| d.capability.clone()).collect(),
            },
            display_name: id.clone(),
            id,
            version,
            capabilities,
        };
        Ok(Self {
            host,
            app,
            target,
            manifest,
            scope,
            collection: collection.into(),
            selected: selected.iter().map(|id| (*id).into()).collect(),
            events_allowed: binding.has_scope("events:read"),
            revoked: Cell::new(false),
            expiry: Cell::new(binding.expires_at_epoch_s),
            events: BTreeMap::new(),
            changed_at: 0,
        })
    }

    fn resolve(
        host: H,
        app: &App,
        target: &Target,
    ) -> Result<(H, String, bool, bool), SanitizedError> {
        match (app, target) {
            #[cfg(feature = "custom-app")]
            (App::Skill(id), target) => {
                let mut host = host;
                let deadline = Instant::now() + TIMEOUT;
                let skill = host
                    .resolve_skill(target, id, deadline)
                    .map_err(host_error)?;
                if Instant::now() >= deadline {
                    return Err(error(ErrorCode::Unavailable));
                }
                if skill.id != *id || !identifier(&skill.version) {
                    return Err(error(ErrorCode::Failed));
                }
                if !skill.read && !skill.list {
                    return Err(error(ErrorCode::Unsupported));
                }
                Ok((host, skill.version, skill.list, skill.read))
            }
            #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
            _ => Ok((host, env!("CARGO_PKG_VERSION").into(), true, true)),
        }
    }

    fn check_target(&self, binding: &AccountBinding) -> Result<(), SanitizedError> {
        if binding.tenant_id != self.target.tenant_id
            || binding.connection_id != self.target.connection_id
            || binding.account_id != self.target.account_id
        {
            return Err(error(ErrorCode::AccountMismatch));
        }
        if self.revoked.get() || binding.status == ConnectionStatus::Revoked {
            self.revoked.set(true);
            return Err(error(ErrorCode::Revoked));
        }
        Ok(())
    }

    fn check_active(&self, binding: &AccountBinding, now: u64) -> Result<(), SanitizedError> {
        self.check_target(binding)?;
        active(binding, now)?;
        if self.expiry.get().is_some_and(|expiry| expiry <= now) {
            return Err(error(ErrorCode::Expired));
        }
        Ok(())
    }

    fn authorize(
        &self,
        binding: &AccountBinding,
        connection_id: &str,
        account_id: &str,
        now: u64,
    ) -> Result<(), SanitizedError> {
        self.check_active(binding, now)?;
        if connection_id != binding.connection_id || account_id != binding.account_id {
            return Err(error(ErrorCode::AccountMismatch));
        }
        if !binding.has_scope(&self.scope) {
            return Err(error(ErrorCode::ScopeDenied));
        }
        Ok(())
    }

    /// Prepare local text only. This does not select a recipient or create a service draft.
    #[cfg(any(feature = "outlook", feature = "gmail"))]
    pub fn prepare_reply(
        &self,
        binding: &AccountBinding,
        message_id: &str,
        text: &str,
        now: u64,
    ) -> Result<LocalReply, SanitizedError> {
        self.authorize(binding, &binding.connection_id, &binding.account_id, now)?;
        match self.app {
            #[cfg(feature = "outlook")]
            App::Outlook => {}
            #[cfg(feature = "gmail")]
            App::Gmail => {}
            #[cfg(any(feature = "github", feature = "custom-app"))]
            _ => return Err(error(ErrorCode::Unsupported)),
        }
        if !self.selected.iter().any(|id| id == message_id) {
            return Err(error(ErrorCode::Denied));
        }
        if text.len() > 8192 || text.trim().is_empty() {
            return Err(error(ErrorCode::InvalidInput));
        }
        Ok(LocalReply {
            target: self.target.clone(),
            message_id: message_id.into(),
            text: text.into(),
        })
    }

    fn read(
        &mut self,
        request_id: &str,
        operation: Operation,
        now: u64,
    ) -> Result<(String, u64), SanitizedError> {
        let request = Request {
            target: self.target.clone(),
            request_id: request_id.into(),
            collection: self.collection.clone(),
            route: self
                .app
                .route(&self.collection, &operation, &self.manifest.version),
            operation,
        };
        let deadline = Instant::now() + TIMEOUT;
        let result = self.host.execute(&request, deadline).map_err(host_error)?;
        if Instant::now() >= deadline {
            return Err(error(ErrorCode::Unavailable));
        }
        if result.request != request
            || result.body.len() > MAX_BODY_BYTES
            || result.observed_at_epoch_s > now
        {
            return Err(error(ErrorCode::Failed));
        }
        if result.observed_at_epoch_s < self.changed_at {
            return Err(error(ErrorCode::Unavailable));
        }
        match (&request.route, result.status) {
            #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
            (Route::Get(_), 200) => {}
            #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
            (Route::Get(_), 401 | 403) => return Err(error(ErrorCode::Denied)),
            #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
            (Route::Get(_), 404 | 429 | 500..=599) => return Err(error(ErrorCode::Unavailable)),
            #[cfg(feature = "custom-app")]
            (Route::Skill { .. }, 0) => {}
            _ => return Err(error(ErrorCode::Failed)),
        }
        let content = self.app.decode(
            &result.body,
            result.source,
            &self.collection,
            &self.selected,
            &request.operation,
        )?;
        Ok((content, result.observed_at_epoch_s))
    }
}

impl<H: Host> Connector for ReadProvider<H> {
    fn descriptor(&self) -> &ConnectorDescriptor {
        &self.manifest.descriptor
    }

    fn invoke(&self, _: Invocation) -> Result<Receipt, ConnectorError> {
        Err(ConnectorError::Denied)
    }
}

impl<H: Host> Provider for ReadProvider<H> {
    fn manifest(&self) -> &ProviderManifest {
        &self.manifest
    }

    fn discover(
        &self,
        binding: &AccountBinding,
        now: u64,
    ) -> Result<Vec<Capability>, SanitizedError> {
        self.check_active(binding, now)?;
        if binding.has_scope(&self.scope) {
            Ok(self.manifest.descriptor.capabilities.clone())
        } else {
            Ok(Vec::new())
        }
    }

    fn invoke_typed(
        &mut self,
        binding: &AccountBinding,
        call: TypedInvocation,
        now: u64,
    ) -> Result<TypedReceipt, SanitizedError> {
        self.authorize(binding, &call.connection_id, &call.account_id, now)?;
        if self.manifest.capability(&call.capability_id).is_none() {
            return Err(error(ErrorCode::Unsupported));
        }
        let InvocationPayload::Read { resource } = call.payload else {
            return Err(error(ErrorCode::Unsupported));
        };
        if !identifier(&call.request_id) || resource.is_empty() {
            return Err(error(ErrorCode::InvalidInput));
        }
        let operation = match call.capability_id.as_str() {
            LIST if resource == self.collection => Operation::List,
            READ if self.selected.contains(&resource) => Operation::Read(resource.clone()),
            _ => return Err(error(ErrorCode::Denied)),
        };
        let (content, revision) = self.read(&call.request_id, operation, now)?;
        Ok(TypedReceipt {
            request_id: call.request_id,
            account_id: call.account_id,
            connection_id: call.connection_id,
            capability_id: call.capability_id,
            effect: Effect::Read,
            payload: ReceiptPayload::Read {
                resource,
                content,
                revision,
            },
        })
    }

    fn refresh_lease(
        &self,
        binding: &mut AccountBinding,
        expires: u64,
        now: u64,
    ) -> Result<(), SanitizedError> {
        self.check_target(binding)?;
        if binding.status == ConnectionStatus::Disabled {
            return Err(error(ErrorCode::Denied));
        }
        if expires <= now || self.expiry.get().is_some_and(|old| expires <= old) {
            return Err(error(ErrorCode::InvalidInput));
        }
        self.expiry.set(Some(expires));
        binding.expires_at_epoch_s = Some(expires);
        binding.status = ConnectionStatus::Active;
        Ok(())
    }

    fn revoke(&self, binding: &mut AccountBinding) -> Result<(), SanitizedError> {
        self.check_target(binding)?;
        self.revoked.set(true);
        binding.status = ConnectionStatus::Revoked;
        binding.expires_at_epoch_s = None;
        Ok(())
    }

    fn handle_event(
        &mut self,
        binding: &AccountBinding,
        event: EventEnvelope,
        now: u64,
    ) -> Result<EventReceipt, SanitizedError> {
        self.authorize(binding, &event.connection_id, &event.account_id, now)?;
        if !self.events_allowed || !binding.has_scope("events:read") {
            return Err(error(ErrorCode::ScopeDenied));
        }
        if event.kind != "item.changed" {
            return Err(error(ErrorCode::Unsupported));
        }
        if !identifier(&event.event_id) {
            return Err(error(ErrorCode::InvalidInput));
        }
        if !self.selected.contains(&event.payload) {
            return Err(error(ErrorCode::Denied));
        }
        let disposition = match self.events.get(&event.event_id) {
            Some(previous) if *previous == event.payload => EventDisposition::Duplicate,
            Some(_) => return Err(error(ErrorCode::InvalidInput)),
            None if self.events.len() >= MAX_EVENTS => return Err(error(ErrorCode::Unavailable)),
            None => {
                self.events.insert(event.event_id.clone(), event.payload);
                self.changed_at = self.changed_at.max(now);
                EventDisposition::Accepted
            }
        };
        Ok(EventReceipt {
            event_id: event.event_id,
            disposition,
        })
    }
}
