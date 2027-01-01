#![cfg(any(
    feature = "github",
    feature = "outlook",
    feature = "gmail",
    feature = "custom-app"
))]

use std::{cell::RefCell, rc::Rc, time::Instant};

use agent_connectors::*;
use agent_connectors_providers::*;
use serde_json::json;

struct Case {
    app: App,
    scope: &'static str,
    collection: &'static str,
    list: &'static str,
    read: &'static str,
    urls: Option<[&'static str; 2]>,
}

fn cases() -> Vec<Case> {
    vec![
        #[cfg(feature = "github")]
        Case {
            app: App::GitHub,
            scope: "pull_requests:read",
            collection: "sample/project",
            list: r#"[{"number":42},{"number":43}]"#,
            read: r#"{"number":42,"title":"Selected","base":{"repo":{"full_name":"sample/project"}}}"#,
            urls: Some([
                "https://api.github.com/repos/sample/project/pulls?per_page=20",
                "https://api.github.com/repos/sample/project/pulls/42",
            ]),
        },
        #[cfg(feature = "outlook")]
        Case {
            app: App::Outlook,
            scope: "Mail.ReadBasic",
            collection: "folder",
            list: r#"{"value":[{"id":"42"},{"id":"43"}]}"#,
            read: r#"{"id":"42","parentFolderId":"folder","subject":"Selected"}"#,
            urls: Some([
                "https://graph.microsoft.com/v1.0/me/mailFolders/folder/messages?$select=id&$top=20",
                "https://graph.microsoft.com/v1.0/me/mailFolders/folder/messages/42?$select=id,parentFolderId,subject",
            ]),
        },
        #[cfg(feature = "gmail")]
        Case {
            app: App::Gmail,
            scope: "https://www.googleapis.com/auth/gmail.metadata",
            collection: "INBOX",
            list: r#"{"messages":[{"id":"42"},{"id":"43"}]}"#,
            read: r#"{"id":"42","labelIds":["INBOX"],"payload":{"headers":[{"name":"Subject","value":"Selected"}]}}"#,
            urls: Some([
                "https://gmail.googleapis.com/gmail/v1/users/me/messages?labelIds=INBOX&maxResults=20",
                "https://gmail.googleapis.com/gmail/v1/users/me/messages/42?format=METADATA&metadataHeaders=Subject",
            ]),
        },
        #[cfg(feature = "custom-app")]
        Case {
            app: App::Skill("inventory".into()),
            scope: "skills:inventory:read",
            collection: "assets",
            list: r#"{"ids":["42","43"]}"#,
            read: r#"{"id":"42","collection":"assets","title":"Selected"}"#,
            urls: None,
        },
    ]
}

impl Case {
    fn binding(&self) -> AccountBinding {
        AccountBinding {
            tenant_id: "tenant".into(),
            account_id: "account".into(),
            connection_id: "binding".into(),
            granted_scopes: vec![self.scope.into(), "events:read".into()],
            status: ConnectionStatus::Active,
            expires_at_epoch_s: Some(200),
        }
    }

    fn provider(&self, host: &Fixture) -> ReadProvider<Fixture> {
        ReadProvider::bind(
            host.clone(),
            self.app.clone(),
            &self.binding(),
            self.collection,
            &["42"],
            100,
        )
        .unwrap()
    }
}

#[derive(Clone)]
struct Fixture {
    calls: Rc<RefCell<Vec<Request>>>,
    list: &'static str,
    read: &'static str,
    fault: Option<ConnectorError>,
    tamper: fn(&mut Response),
    #[cfg(feature = "custom-app")]
    skill: SkillManifest,
}

impl Fixture {
    fn new(case: &Case) -> Self {
        Self {
            calls: Rc::default(),
            list: case.list,
            read: case.read,
            fault: None,
            tamper: |_| {},
            #[cfg(feature = "custom-app")]
            skill: SkillManifest {
                id: "inventory".into(),
                version: "2.1".into(),
                list: true,
                read: true,
            },
        }
    }
}

impl Host for Fixture {
    #[cfg(feature = "custom-app")]
    fn resolve_skill(
        &mut self,
        target: &Target,
        id: &str,
        deadline: Instant,
    ) -> Result<SkillManifest, ConnectorError> {
        assert_eq!(target.tenant_id, "tenant");
        assert_eq!(id, "inventory");
        assert!(deadline > Instant::now());
        Ok(self.skill.clone())
    }

    fn execute(
        &mut self,
        request: &Request,
        deadline: Instant,
    ) -> Result<Response, ConnectorError> {
        assert!(deadline > Instant::now());
        self.calls.borrow_mut().push(request.clone());
        if let Some(err) = self.fault {
            return Err(err);
        }
        let mut response = Response {
            request: request.clone(),
            source: Source::Fixture,
            observed_at_epoch_s: 100,
            status: match &request.route {
                #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
                Route::Get(_) => 200,
                #[cfg(feature = "custom-app")]
                Route::Skill { .. } => 0,
            },
            body: match &request.operation {
                Operation::List => self.list,
                Operation::Read(_) => self.read,
            }
            .as_bytes()
            .to_vec(),
        };
        (self.tamper)(&mut response);
        Ok(response)
    }
}

fn call(cap: &str, resource: &str) -> TypedInvocation {
    TypedInvocation {
        connection_id: "binding".into(),
        account_id: "account".into(),
        capability_id: cap.into(),
        request_id: format!("req-{cap}"),
        payload: InvocationPayload::Read {
            resource: resource.into(),
        },
    }
}

#[test]
fn discovers_and_reads_only_selected_items_through_the_sdk() {
    for case in cases() {
        let host = Fixture::new(&case);
        let binding = case.binding();
        let mut adapter = case.provider(&host);
        let provider: &mut dyn Provider = &mut adapter;
        let caps = provider.discover(&binding, 100).unwrap();
        assert_eq!(
            caps,
            ["items.list", "items.read"].map(|id| Capability {
                id: id.into(),
                effect: Effect::Read
            })
        );
        for cap in &caps {
            assert_eq!(
                provider.manifest().required_scopes_for(&cap.id).unwrap(),
                [case.scope]
            );
        }
        for (idx, (cap, resource, expected)) in [
            (
                "items.list",
                case.collection,
                json!({"source":"fixture","ids":["42"]}),
            ),
            (
                "items.read",
                "42",
                json!({"source":"fixture","title":"Selected"}),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let invocation = call(cap, resource);
            assert_eq!(
                provider
                    .invoke_typed(&binding, invocation.clone(), 100)
                    .unwrap(),
                TypedReceipt {
                    request_id: invocation.request_id,
                    account_id: "account".into(),
                    connection_id: "binding".into(),
                    capability_id: cap.into(),
                    effect: Effect::Read,
                    payload: ReceiptPayload::Read {
                        resource: resource.into(),
                        content: expected.to_string(),
                        revision: 100
                    },
                }
            );
            let request = &host.calls.borrow()[idx];
            assert_eq!(request.target.provider_id, provider.manifest().id);
            assert_eq!(request.target.account_id, binding.account_id);
            assert_eq!(request.target.connection_id, binding.connection_id);
            assert_eq!(request.target.tenant_id, binding.tenant_id);
            assert_eq!(request.collection, case.collection);
            assert_eq!(
                request.operation,
                if idx == 0 {
                    Operation::List
                } else {
                    Operation::Read("42".into())
                }
            );
            match &request.route {
                #[cfg(any(feature = "github", feature = "outlook", feature = "gmail"))]
                Route::Get(url) => assert_eq!(url, case.urls.unwrap()[idx]),
                #[cfg(feature = "custom-app")]
                Route::Skill { id, version } => {
                    assert_eq!((id.as_str(), version.as_str()), ("inventory", "2.1"));
                    assert!(case.urls.is_none());
                    assert_eq!(provider.manifest().version, "2.1");
                }
            }
        }
        assert_eq!(host.calls.borrow().len(), 2);
    }
}

fn event() -> EventEnvelope {
    EventEnvelope {
        connection_id: "binding".into(),
        account_id: "account".into(),
        event_id: "evt".into(),
        kind: "item.changed".into(),
        payload: "42".into(),
    }
}

fn rejected<T>(result: Result<T, SanitizedError>, code: ErrorCode) {
    let Err(err) = result else {
        panic!("expected {code:?}")
    };
    assert_eq!(err.code(), code);
    assert!(!format!("{err:?}").contains("unsafe-marker"));
}

#[test]
fn rejects_unsafe_bindings_and_unselected_calls_before_dispatch() {
    for case in cases() {
        let host = Fixture::new(&case);
        let binding = case.binding();
        let bind = |collection: &str, selection: &[&str], account: &AccountBinding| {
            ReadProvider::bind(
                host.clone(),
                case.app.clone(),
                account,
                collection,
                selection,
                100,
            )
        };
        for collection in ["", "../folder", "folder?scope=other", "name;command"] {
            rejected(bind(collection, &["42"], &binding), ErrorCode::InvalidInput);
        }
        for selection in [
            &[][..],
            &[".."],
            &["42", "42"],
            &["42/43"],
            &["42"; PAGE_SIZE + 1],
        ] {
            rejected(
                bind(case.collection, selection, &binding),
                ErrorCode::InvalidInput,
            );
        }
        let mut provider = case.provider(&host);
        let mut limited = binding.clone();
        limited.granted_scopes.clear();
        rejected(
            bind(case.collection, &["42"], &limited),
            ErrorCode::ScopeDenied,
        );
        assert!(provider.discover(&limited, 100).unwrap().is_empty());
        rejected(
            provider.invoke_typed(&limited, call("items.read", "42"), 100),
            ErrorCode::ScopeDenied,
        );
        for (invocation, code) in [
            (call("items.list", "other"), ErrorCode::Denied),
            (call("items.read", "43"), ErrorCode::Denied),
            (call("items.read", ""), ErrorCode::InvalidInput),
            (call("send", "42"), ErrorCode::Unsupported),
            (call("unsafe-marker", "42"), ErrorCode::Unsupported),
            (
                TypedInvocation {
                    request_id: String::new(),
                    ..call("items.read", "42")
                },
                ErrorCode::InvalidInput,
            ),
            (
                TypedInvocation {
                    account_id: "other".into(),
                    ..call("items.read", "42")
                },
                ErrorCode::AccountMismatch,
            ),
            (
                TypedInvocation {
                    connection_id: "other".into(),
                    ..call("items.read", "42")
                },
                ErrorCode::AccountMismatch,
            ),
            (
                TypedInvocation {
                    payload: InvocationPayload::Write {
                        resource: "42".into(),
                        content: "unsafe-marker".into(),
                    },
                    ..call("items.read", "42")
                },
                ErrorCode::Unsupported,
            ),
        ] {
            rejected(provider.invoke_typed(&binding, invocation, 100), code);
        }
        assert_eq!(
            provider.invoke(Invocation {
                connection_id: "binding".into(),
                capability_id: "items.read".into(),
                request_id: "raw".into(),
                input: "42".into(),
            }),
            Err(ConnectorError::Denied)
        );
        assert!(host.calls.borrow().is_empty());
    }
}

#[test]
fn binds_every_operation_to_one_tenant_account_and_connection() {
    for case in cases() {
        let host = Fixture::new(&case);
        let mut provider = case.provider(&host);
        let binding = case.binding();
        for mut other in [
            AccountBinding {
                tenant_id: "other".into(),
                ..binding.clone()
            },
            AccountBinding {
                account_id: "other".into(),
                ..binding.clone()
            },
            AccountBinding {
                connection_id: "other".into(),
                ..binding.clone()
            },
        ] {
            let original = other.clone();
            rejected(provider.discover(&other, 100), ErrorCode::AccountMismatch);
            rejected(
                provider.invoke_typed(&other, call("items.read", "42"), 100),
                ErrorCode::AccountMismatch,
            );
            rejected(
                provider.handle_event(&other, event(), 100),
                ErrorCode::AccountMismatch,
            );
            rejected(
                provider.refresh_lease(&mut other, 300, 100),
                ErrorCode::AccountMismatch,
            );
            rejected(provider.revoke(&mut other), ErrorCode::AccountMismatch);
            assert_eq!(other, original);
        }
        assert!(host.calls.borrow().is_empty());
        assert_eq!(
            provider
                .handle_event(&binding, event(), 100)
                .unwrap()
                .disposition,
            EventDisposition::Accepted
        );
    }
}

#[test]
fn expiry_refresh_and_revocation_apply_to_old_binding_copies_too() {
    for case in cases() {
        let host = Fixture::new(&case);
        let mut provider = case.provider(&host);
        let mut binding = case.binding();
        let mut disabled = AccountBinding {
            status: ConnectionStatus::Disabled,
            ..binding.clone()
        };
        rejected(provider.discover(&disabled, 100), ErrorCode::Denied);
        rejected(
            provider.refresh_lease(&mut disabled, 300, 100),
            ErrorCode::Denied,
        );
        rejected(provider.discover(&binding, 200), ErrorCode::Expired);
        rejected(
            provider.refresh_lease(&mut binding, 200, 200),
            ErrorCode::InvalidInput,
        );
        assert_eq!(binding, case.binding());
        binding.expires_at_epoch_s = None;
        rejected(
            provider.invoke_typed(&binding, call("items.read", "42"), 200),
            ErrorCode::Expired,
        );
        binding.status = ConnectionStatus::Expired;
        provider.refresh_lease(&mut binding, 300, 200).unwrap();
        assert_eq!(binding.status, ConnectionStatus::Active);
        assert_eq!(binding.expires_at_epoch_s, Some(300));
        assert_eq!(provider.discover(&binding, 201).unwrap().len(), 2);
        let mut copy = binding.clone();
        provider.revoke(&mut binding).unwrap();
        assert_eq!(binding.status, ConnectionStatus::Revoked);
        assert_eq!(binding.expires_at_epoch_s, None);
        rejected(
            provider.refresh_lease(&mut copy, 400, 202),
            ErrorCode::Revoked,
        );
        rejected(
            provider.invoke_typed(&copy, call("items.read", "42"), 202),
            ErrorCode::Revoked,
        );
        rejected(
            provider.handle_event(&copy, event(), 202),
            ErrorCode::Revoked,
        );
        assert!(host.calls.borrow().is_empty());
    }
}

#[test]
fn verified_events_invalidate_older_snapshots_once_per_binding() {
    for case in cases() {
        let host = Fixture::new(&case);
        let mut provider = case.provider(&host);
        let binding = case.binding();
        let mut limited = binding.clone();
        limited.granted_scopes.pop();
        rejected(
            provider.handle_event(&limited, event(), 99),
            ErrorCode::ScopeDenied,
        );
        rejected(
            provider.handle_event(
                &binding,
                EventEnvelope {
                    payload: "43".into(),
                    ..event()
                },
                99,
            ),
            ErrorCode::Denied,
        );
        rejected(
            provider.handle_event(
                &binding,
                EventEnvelope {
                    kind: "send".into(),
                    ..event()
                },
                99,
            ),
            ErrorCode::Unsupported,
        );
        rejected(
            provider.handle_event(
                &binding,
                EventEnvelope {
                    account_id: "other".into(),
                    ..event()
                },
                99,
            ),
            ErrorCode::AccountMismatch,
        );
        let first = provider.handle_event(&binding, event(), 100).unwrap();
        assert_eq!(
            first,
            EventReceipt {
                event_id: "evt".into(),
                disposition: EventDisposition::Accepted
            }
        );
        assert_eq!(
            provider
                .handle_event(&binding, event(), 101)
                .unwrap()
                .disposition,
            EventDisposition::Duplicate
        );
        provider
            .invoke_typed(&binding, call("items.read", "42"), 101)
            .unwrap();
        provider
            .handle_event(
                &binding,
                EventEnvelope {
                    event_id: "new".into(),
                    ..event()
                },
                102,
            )
            .unwrap();
        rejected(
            provider.invoke_typed(&binding, call("items.read", "42"), 102),
            ErrorCode::Unavailable,
        );
        let other = AccountBinding {
            account_id: "second".into(),
            ..case.binding()
        };
        let mut second = ReadProvider::bind(
            host.clone(),
            case.app.clone(),
            &other,
            case.collection,
            &["42", "43"],
            100,
        )
        .unwrap();
        let delivery = EventEnvelope {
            account_id: other.account_id.clone(),
            ..event()
        };
        assert_eq!(
            second.handle_event(&other, delivery.clone(), 100).unwrap(),
            first
        );
        rejected(
            second.handle_event(
                &other,
                EventEnvelope {
                    payload: "43".into(),
                    ..delivery
                },
                101,
            ),
            ErrorCode::InvalidInput,
        );
    }
}

#[test]
fn failures_are_sanitized_and_never_retried_or_reported_as_reads() {
    for case in cases() {
        for (fault, expected) in [
            (ConnectorError::Cancelled, ErrorCode::Cancelled),
            (ConnectorError::Denied, ErrorCode::Denied),
            (ConnectorError::Unavailable, ErrorCode::Unavailable),
            (ConnectorError::Unsupported, ErrorCode::Unsupported),
            (ConnectorError::InvalidInput, ErrorCode::InvalidInput),
            (ConnectorError::Failed, ErrorCode::Failed),
        ] {
            let mut host = Fixture::new(&case);
            host.fault = Some(fault);
            rejected(
                case.provider(&host)
                    .invoke_typed(&case.binding(), call("items.read", "42"), 100),
                expected,
            );
            assert_eq!(host.calls.borrow().len(), 1);
        }
        let changes: &[fn(&mut Response)] = &[
            |r| r.request.request_id.push_str("unsafe-marker"),
            |r| r.request.target.tenant_id.push_str("other"),
            |r| r.request.operation = Operation::List,
            |r| r.status = 1,
            |r| r.observed_at_epoch_s = 101,
            |r| r.body = vec![b'x'; MAX_BODY_BYTES + 1],
            |r| r.body = b"unsafe-marker".to_vec(),
            |r| r.body = br#"{"error":"unsafe-marker"}"#.to_vec(),
            |r| {
                r.body = String::from_utf8_lossy(&r.body)
                    .replace("42", "43")
                    .into_bytes()
            },
            |r| {
                r.body = String::from_utf8_lossy(&r.body)
                    .replace("Selected", &"x".repeat(513))
                    .into_bytes()
            },
        ];
        for &tamper in changes {
            let mut host = Fixture::new(&case);
            host.tamper = tamper;
            rejected(
                case.provider(&host)
                    .invoke_typed(&case.binding(), call("items.read", "42"), 100),
                ErrorCode::Failed,
            );
            assert_eq!(host.calls.borrow().len(), 1);
        }
        let mut host = Fixture::new(&case);
        host.tamper = |r| {
            r.body = String::from_utf8_lossy(&r.body)
                .replace("43", "42")
                .into_bytes()
        };
        rejected(
            case.provider(&host).invoke_typed(
                &case.binding(),
                call("items.list", case.collection),
                100,
            ),
            ErrorCode::Failed,
        );
        let mut host = Fixture::new(&case);
        host.tamper = |r| {
            r.body = String::from_utf8_lossy(&r.body)
                .replace("sample/project", "wrong/repo")
                .replace("folder", "wrong")
                .replace("INBOX", "wrong")
                .replace("assets", "wrong")
                .into_bytes()
        };
        rejected(
            case.provider(&host)
                .invoke_typed(&case.binding(), call("items.read", "42"), 100),
            ErrorCode::Failed,
        );
    }
}

#[cfg(feature = "custom-app")]
#[test]
fn custom_skill_requires_a_matching_registry_entry_and_verified_success() {
    let case = cases()
        .into_iter()
        .find(|c| matches!(c.app, App::Skill(_)))
        .unwrap();
    let mut host = Fixture::new(&case);
    host.skill.read = false;
    let mut provider = case.provider(&host);
    assert_eq!(
        provider.discover(&case.binding(), 100).unwrap(),
        [Capability {
            id: "items.list".into(),
            effect: Effect::Read
        }]
    );
    rejected(
        provider.invoke_typed(&case.binding(), call("items.read", "42"), 100),
        ErrorCode::Unsupported,
    );
    assert!(host.calls.borrow().is_empty());
    let bind = |host| {
        ReadProvider::bind(
            host,
            case.app.clone(),
            &case.binding(),
            case.collection,
            &["42"],
            100,
        )
    };
    host.skill.list = false;
    rejected(bind(host.clone()), ErrorCode::Unsupported);
    host.skill.read = true;
    host.skill.id = "wrong".into();
    rejected(bind(host.clone()), ErrorCode::Failed);
    host.skill.id = "inventory".into();
    host.skill.version.clear();
    rejected(bind(host), ErrorCode::Failed);
    let mut host = Fixture::new(&case);
    host.tamper = |r| {
        r.request.route = Route::Skill {
            id: "inventory".into(),
            version: "other".into(),
        }
    };
    rejected(
        case.provider(&host)
            .invoke_typed(&case.binding(), call("items.read", "42"), 100),
        ErrorCode::Failed,
    );
    host.tamper = |r| {
        r.body = br#"{"id":"42","collection":"assets","title":"Selected","raw":"unsafe-marker"}"#
            .to_vec()
    };
    rejected(
        case.provider(&host)
            .invoke_typed(&case.binding(), call("items.read", "42"), 100),
        ErrorCode::Failed,
    );
}

#[cfg(any(feature = "outlook", feature = "gmail"))]
#[test]
fn reply_text_is_local_and_never_dispatches() {
    for case in cases() {
        let host = Fixture::new(&case);
        let binding = case.binding();
        let provider = case.provider(&host);
        let draft = provider.prepare_reply(&binding, "42", "Local reply", 100);
        match case.app {
            #[cfg(feature = "outlook")]
            App::Outlook => {}
            #[cfg(feature = "gmail")]
            App::Gmail => {}
            #[cfg(any(feature = "github", feature = "custom-app"))]
            _ => {
                rejected(draft, ErrorCode::Unsupported);
                continue;
            }
        }
        let draft = draft.unwrap();
        assert_eq!(draft.target.account_id, binding.account_id);
        assert_eq!(draft.message_id, "42");
        assert_eq!(draft.text, "Local reply");
        rejected(
            provider.prepare_reply(&binding, "43", "Local reply", 100),
            ErrorCode::Denied,
        );
        rejected(
            provider.prepare_reply(&binding, "42", " ", 100),
            ErrorCode::InvalidInput,
        );
        rejected(
            provider.prepare_reply(&binding, "42", &"x".repeat(8193), 100),
            ErrorCode::InvalidInput,
        );
        rejected(
            provider.prepare_reply(&binding, "42", "Local reply", 200),
            ErrorCode::Expired,
        );
        assert!(host.calls.borrow().is_empty());
    }
}

#[test]
fn event_capacity_preserves_existing_deduplication_records() {
    let case = cases().remove(0);
    let mut provider = case.provider(&Fixture::new(&case));
    let binding = case.binding();
    for index in 0..MAX_EVENTS {
        let next = EventEnvelope {
            event_id: index.to_string(),
            ..event()
        };
        assert_eq!(
            provider
                .handle_event(&binding, next, 100)
                .unwrap()
                .disposition,
            EventDisposition::Accepted
        );
    }
    rejected(
        provider.handle_event(&binding, event(), 101),
        ErrorCode::Unavailable,
    );
    let first = EventEnvelope {
        event_id: "0".into(),
        ..event()
    };
    assert_eq!(
        provider
            .handle_event(&binding, first, 102)
            .unwrap()
            .disposition,
        EventDisposition::Duplicate
    );
}

#[test]
fn projects_only_sanitized_titles_and_handles_denied_http_statuses() {
    for case in cases() {
        let mut host = Fixture::new(&case);
        host.tamper = |r| {
            r.body = String::from_utf8_lossy(&r.body)
                .replace("Selected", "Bearer unsafe-marker")
                .into_bytes()
        };
        let read = case
            .provider(&host)
            .invoke_typed(&case.binding(), call("items.read", "42"), 100)
            .unwrap();
        assert_eq!(
            read.payload,
            ReceiptPayload::Read {
                resource: "42".into(),
                revision: 100,
                content: json!({"source":"fixture","title":"Bearer [REDACTED]"}).to_string(),
            }
        );
        if case.urls.is_some() {
            host.tamper = |r| r.status = 403;
            rejected(
                case.provider(&host)
                    .invoke_typed(&case.binding(), call("items.read", "42"), 100),
                ErrorCode::Denied,
            );
            host.tamper = |r| r.status = 429;
            rejected(
                case.provider(&host)
                    .invoke_typed(&case.binding(), call("items.read", "42"), 100),
                ErrorCode::Unavailable,
            );
        }
    }
}
