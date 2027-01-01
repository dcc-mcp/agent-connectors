//! Provider-neutral connector contract. No network or process execution occurs here.

#![forbid(unsafe_code)]

pub mod channel;
pub mod provider;
pub mod synthetic;

pub use channel::{
    ChannelCapability, ChannelDeclaration, ChannelIdentity, ChannelProvider, DeliveryReceipt,
    DeliveryStatus, Draft, InboundMessage, RouteDecision,
};
pub use provider::{
    redact_sensitive, AccountBinding, CapabilityDeclaration, ConnectionStatus, ErrorCode,
    EventDisposition, EventEnvelope, EventReceipt, InvocationPayload, Provider, ProviderManifest,
    ReceiptPayload, SanitizedError, TypedInvocation, TypedReceipt,
};
pub use synthetic::SyntheticProvider;

/// A capability's declared service-side effect. The application owns authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Read,
    Mutate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability {
    pub id: String,
    pub effect: Effect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorDescriptor {
    pub id: String,
    pub capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// The host assigns and resolves this opaque connection reference.
    pub connection_id: String,
    pub capability_id: String,
    pub request_id: String,
    /// Provider-defined input text; the adapter validates its own schema.
    pub input: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub request_id: String,
    pub output: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorError {
    Unsupported,
    Denied,
    Cancelled,
    Unavailable,
    InvalidInput,
    Failed,
}

/// A provider implementation. The caller must authorize and resolve the
/// invocation before dispatch; implementing this trait grants no authority.
pub trait Connector {
    fn descriptor(&self) -> &ConnectorDescriptor;
    fn invoke(&self, invocation: Invocation) -> Result<Receipt, ConnectorError>;
}

#[cfg(feature = "mcp")]
pub mod mcp {
    use std::path::PathBuf;

    /// Intended standard MCP transport metadata; not a transport implementation.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Transport {
        Stdio {
            executable: PathBuf,
            args: Vec<String>,
        },
        StreamableHttp {
            endpoint: String,
        },
    }
}

#[cfg(feature = "oauth")]
pub mod oauth {
    /// Public authorization metadata only. The credential provider owns
    /// token issuance, redirect validation, refresh, revocation and secrets.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Requirement {
        pub issuer: String,
        pub resource: String,
        pub scopes: Vec<String>,
    }
}

#[cfg(feature = "process-adapter")]
pub mod process_adapter {
    use std::path::PathBuf;

    /// Host-approved executable configuration. No process is launched here.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Adapter {
        pub executable: PathBuf,
        pub args: Vec<String>,
    }
}
