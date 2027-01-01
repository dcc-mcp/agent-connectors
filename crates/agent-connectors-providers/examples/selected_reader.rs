//! A second, offline consumer. Only the host setup knows which app is selected.
use std::time::Instant;

use agent_connectors::{
    AccountBinding, ConnectionStatus, ConnectorError, Effect, InvocationPayload, Provider,
    ReceiptPayload, SanitizedError, TypedInvocation,
};
use agent_connectors_providers::{
    App, Host, Operation, ReadProvider, Request, Response, Route, SkillManifest, Source, Target,
};
use serde_json::{json, Value};

struct DemoHost(Value);

impl Host for DemoHost {
    fn resolve_skill(
        &mut self,
        _: &Target,
        id: &str,
        _: Instant,
    ) -> Result<SkillManifest, ConnectorError> {
        if id != "catalog" {
            return Err(ConnectorError::Denied);
        }
        Ok(SkillManifest {
            id: id.into(),
            version: "1.0".into(),
            list: false,
            read: true,
        })
    }

    fn execute(&mut self, req: &Request, _: Instant) -> Result<Response, ConnectorError> {
        if req.operation != Operation::Read("7".into()) || req.target.account_id != "demo" {
            return Err(ConnectorError::Denied);
        }
        Ok(Response {
            request: req.clone(),
            status: match req.route {
                Route::Get(_) => 200,
                Route::Skill { .. } => 0,
            },
            source: Source::Fixture,
            observed_at_epoch_s: 10,
            body: self.0.to_string().into_bytes(),
        })
    }
}

fn read_title(
    provider: &mut dyn Provider,
    account: &AccountBinding,
) -> Result<String, SanitizedError> {
    let capabilities = provider.discover(account, 10)?;
    assert!(capabilities
        .iter()
        .any(|cap| cap.id == "items.read" && cap.effect == Effect::Read));
    let result = provider.invoke_typed(
        account,
        TypedInvocation {
            request_id: "demo-read".into(),
            connection_id: account.connection_id.clone(),
            account_id: account.account_id.clone(),
            capability_id: "items.read".into(),
            payload: InvocationPayload::Read {
                resource: "7".into(),
            },
        },
        10,
    )?;
    assert_eq!(result.request_id, "demo-read");
    assert_eq!(result.connection_id, account.connection_id);
    assert_eq!(result.account_id, account.account_id);
    assert_eq!(result.capability_id, "items.read");
    assert_eq!(result.effect, Effect::Read);
    let ReceiptPayload::Read {
        resource,
        content,
        revision,
    } = result.payload
    else {
        panic!("unexpected write receipt");
    };
    assert_eq!((resource.as_str(), revision), ("7", 10));
    let data: Value = serde_json::from_str(&content).expect("read result");
    assert_eq!(data["source"], "fixture");
    Ok(data["title"].as_str().expect("title").to_owned())
}

fn main() -> Result<(), SanitizedError> {
    for (app, scope, collection, body) in [
        (
            App::GitHub,
            "pull_requests:read",
            "demo/repo",
            json!({"number":7,"base":{"repo":{"full_name":"demo/repo"}},"title":"Example"}),
        ),
        (
            App::Outlook,
            "Mail.ReadBasic",
            "folder",
            json!({"id":"7","parentFolderId":"folder","subject":"Example"}),
        ),
        (
            App::Gmail,
            "https://www.googleapis.com/auth/gmail.metadata",
            "INBOX",
            json!({"id":"7","labelIds":["INBOX"],"payload":{"headers":[{"name":"subject","value":"Example"}]}}),
        ),
        (
            App::Skill("catalog".into()),
            "skills:catalog:read",
            "books",
            json!({"id":"7","collection":"books","title":"Example"}),
        ),
    ] {
        let mut account = AccountBinding {
            connection_id: format!("demo-{collection}").replace('/', "-"),
            tenant_id: "demo-tenant".into(),
            account_id: "demo".into(),
            granted_scopes: vec![scope.into()],
            status: ConnectionStatus::Active,
            expires_at_epoch_s: Some(60),
        };
        let mut provider =
            ReadProvider::bind(DemoHost(body), app, &account, collection, &["7"], 10)?;
        let title = read_title(&mut provider, &account)?;
        assert_eq!(title, "Example");
        println!("{} fixture: {title}", provider.manifest().id);
        provider.revoke(&mut account)?;
    }
    Ok(())
}

#[test]
fn reads_each_selected_fixture() {
    main().unwrap();
}
