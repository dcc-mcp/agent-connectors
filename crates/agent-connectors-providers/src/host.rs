//! Boundary for the trusted account, environment and execution registry.

use std::time::Instant;

use agent_connectors::ConnectorError;

pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const PAGE_SIZE: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub provider_id: String,
    pub connection_id: String,
    pub tenant_id: String,
    pub account_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    List,
    Read(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
    Get(String),
    #[cfg(feature = "custom-app")]
    Skill { id: String, version: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub target: Target,
    pub request_id: String,
    pub collection: String,
    pub operation: Operation,
    pub route: Route,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Fixture,
    Service,
}

/// Unsent reply text. It is neither an invocation nor a service receipt.
#[cfg(any(feature = "outlook", feature = "gmail"))]
pub struct LocalReply {
    pub target: Target,
    pub message_id: String,
    pub text: String,
}

/// The host attests to the resolved target and exact request that produced this result.
pub struct Response {
    pub request: Request,
    pub source: Source,
    /// Observation time of the snapshot, in the same clock domain as the invocation.
    pub observed_at_epoch_s: u64,
    /// HTTP response status for GET or verified exit code for a typed skill.
    pub status: i32,
    pub body: Vec<u8>,
}

#[cfg(feature = "custom-app")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillManifest {
    pub id: String,
    pub version: String,
    pub list: bool,
    pub read: bool,
}

/// Implemented by an authorized host. Stop work at the deadline, cap response
/// bytes while streaming and never follow redirects or substitute an identity.
/// A skill must still match its approved environment, version and operation at
/// execution. The SDK cannot interrupt a synchronous host or confer consent.
pub trait Host {
    #[cfg(feature = "custom-app")]
    fn resolve_skill(
        &mut self,
        _target: &Target,
        _id: &str,
        _deadline: Instant,
    ) -> Result<SkillManifest, ConnectorError> {
        Err(ConnectorError::Unsupported)
    }

    fn execute(&mut self, request: &Request, deadline: Instant)
        -> Result<Response, ConnectorError>;
}
