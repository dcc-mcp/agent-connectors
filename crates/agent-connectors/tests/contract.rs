//! Independent fixture provider exercising the public contract only.
use agent_connectors::*;

struct Fixture {
    descriptor: ConnectorDescriptor,
}

impl Connector for Fixture {
    fn descriptor(&self) -> &ConnectorDescriptor {
        &self.descriptor
    }

    fn invoke(&self, request: Invocation) -> Result<Receipt, ConnectorError> {
        if request.connection_id != "fixture-connection" {
            return Err(ConnectorError::Denied);
        }
        match request.capability_id.as_str() {
            "read" => Ok(Receipt {
                request_id: request.request_id,
                output: request.input,
            }),
            "mutate" => Err(ConnectorError::Denied),
            _ => Err(ConnectorError::Unsupported),
        }
    }
}

#[test]
fn provider_fixture_correlates_read_and_rejects_unapproved_calls() {
    let connector = Fixture {
        descriptor: ConnectorDescriptor {
            id: "fixture".into(),
            capabilities: vec![
                Capability {
                    id: "read".into(),
                    effect: Effect::Read,
                },
                Capability {
                    id: "mutate".into(),
                    effect: Effect::Mutate,
                },
            ],
        },
    };
    let invocation = |connection: &str, capability: &str, id: &str| Invocation {
        connection_id: connection.into(),
        capability_id: capability.into(),
        request_id: id.into(),
        input: "fixture".into(),
    };
    assert_eq!(connector.descriptor().capabilities.len(), 2);
    for id in ["r1", "r2"] {
        let result = connector
            .invoke(invocation("fixture-connection", "read", id))
            .unwrap();
        assert_eq!(result.request_id, id);
        assert_eq!(result.output, "fixture");
    }
    assert_eq!(
        connector.invoke(invocation("fixture-connection", "missing", "r3")),
        Err(ConnectorError::Unsupported)
    );
    assert_eq!(
        connector.invoke(invocation("fixture-connection", "mutate", "r4")),
        Err(ConnectorError::Denied)
    );
    assert_eq!(
        connector.invoke(invocation("other", "read", "r5")),
        Err(ConnectorError::Denied)
    );
}

#[cfg(feature = "mcp")]
#[test]
fn mcp_metadata_does_not_require_process_adapter_or_oauth() {
    let transport = mcp::Transport::StreamableHttp {
        endpoint: "https://example.invalid/mcp".into(),
    };
    assert!(matches!(transport, mcp::Transport::StreamableHttp { .. }));
}

#[cfg(feature = "oauth")]
#[test]
fn oauth_requirement_is_public_metadata() {
    let requirement = oauth::Requirement {
        issuer: "https://example.invalid".into(),
        resource: "resource".into(),
        scopes: vec!["read".into()],
    };
    assert_eq!(requirement.scopes, ["read"]);
}

#[cfg(feature = "process-adapter")]
#[test]
fn adapter_configuration_is_not_a_launch() {
    let adapter = process_adapter::Adapter {
        executable: "fixture".into(),
        args: vec![],
    };
    assert!(adapter.args.is_empty());
}
