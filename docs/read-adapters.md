# Read adapters

The `agent-connectors-providers` crate implements the SDK's `Provider` interface.
Each feature includes only its own request mapping and response validation.
No feature connects an account or launches a process. The core SDK remains
dependency-free.

| Feature | App and host grant | Collection | Selected item and projection |
| --- | --- | --- | --- |
| `github` | `App::GitHub`, GitHub App with `pull_requests:read` on a selected repository | Canonical `owner/repo` | Positive PR number, title from [list/get pulls](https://docs.github.com/en/rest/pulls/pulls) |
| `outlook` | `App::Outlook`, delegated `Mail.ReadBasic` | Graph folder ID | Message ID from [list messages](https://learn.microsoft.com/en-us/graph/api/user-list-messages?view=graph-rest-1.0), subject from [get message](https://learn.microsoft.com/en-us/graph/api/message-get?view=graph-rest-1.0) |
| `gmail` | `App::Gmail`, `https://www.googleapis.com/auth/gmail.metadata` | Gmail label ID | Message ID from [messages.list](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list), Subject header from [messages.get](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/get) |
| `custom-app` | `App::Skill(id)`, `skills:<id>:read` | Approved collection ID | Selected ID and title from the host's typed skill registry |

## Host contract

1. Resolve an installation, tenant, account, connection and explicit collection
   in the host. Verify consent for listing that collection and select 1–20
   distinct item IDs. Use `ReadProvider::bind` once per approved selection.
   IDs are opaque ASCII letters, digits, hyphens, underscores, periods or
   equals signs, at most 256 bytes. Dot segments and raw URLs are rejected.
2. Call `discover` on the current binding. Use a unique request ID and
   `InvocationPayload::Read`. For `items.list`, pass the collection as
   `resource`. For `items.read`, pass an approved item ID. Discovery is
   scoped to the installation snapshot. Rebind after a change in consent,
   identity, installed version or available operations.
3. Implement `Host::execute` against the existing authorization and execution
   service. Verify the full target and current grant on every dispatch.
   Attach credentials only inside the host's approved service client. Honor
   the exact GET URL without redirects, account substitution, environment
   credential lookup or CLI fallback. Enforce the five-second deadline and
   1 MiB streaming limit, cancel on timeout and clean up resources. The
   synchronous SDK can reject late or oversized results but cannot stop a
   blocking host. No request is retried by the SDK.
4. Attest the executed request, observation time, source, status and result
   bytes in `Response`. A real host must derive this information from the
   executed operation. A fixture can echo the request and must use
   `Source::Fixture`. Any mismatch, non-success status or invalid schema
   fails without returning raw diagnostics.
5. Keep the binding alongside the receipt to retain tenant context. Verify
   request, account, connection, capability, resource and read effect.
   The JSON in `ReceiptPayload::Read.content` contains `source` (either
   `fixture` or `service`) and either `ids` or `title`. A list is the
   intersection of the first page (up to 20 items) with the selection.
   No pagination or complete enumeration is implied. Titles are bounded
   to 512 bytes. Treat all service text as untrusted. The host must keep
   secrets out of result data even when common sensitive patterns are masked.

### Custom applications

Use the existing registry and environment resolver in `Host::resolve_skill`.
Return the approved skill ID, installed version and supported list/read flags.
Unknown skills and empty capability sets fail closed. Recheck the pinned
version, grant, collection and typed operation at execution. Never turn
inputs into a shell command. A verified exit of zero and one of these
exact JSON shapes is required.

| Operation | Example result |
| --- | --- |
| `List` | `{"ids":["7"]}` |
| `Read("7")` | `{"collection":"books","id":"7","title":"Example"}` |

### Events and lifecycle

Only the host verifies subscriptions, event signatures and routing. Pass
verified changes as `item.changed` with the selected ID as payload and
an opaque event ID. Both the initial and current grants need `events:read`
alongside the app grant. Duplicate deliveries leave freshness unchanged.
Reusing an event ID for a different item fails. Up to 4,096 distinct events
are retained per instance. On capacity exhaustion, reconcile with the host's
durable event history before rebinding.

`revision` is the host's snapshot observation time in Unix seconds, bounded
by the invocation clock and the last accepted change for this selection.
It conveys no vendor revision or delivery status. Call `refresh_lease` only
after the host extends a grant. Revocation invalidates the instance even
for copies of its previous binding. The host must revoke the installation
and prevent a revoked binding from being used for new instances.

### Acceptance boundary

The [contract suite](../crates/agent-connectors-providers/tests/providers.rs)
and [independent reader](../crates/agent-connectors-providers/examples/selected_reader.rs)
use separate deterministic hosts. For live acceptance, use an explicitly
authorized disposable installation, verify the same selection in both
clients, exercise event redelivery and revoke access. Confirm no fallback.
Outlook and Gmail support local reply text preparation only. No recipient is
chosen, no service draft is created, and send, delivery confirmation and
other mutations are unsupported. Any future send test needs a separate
scoped grant, documented API support and an explicitly authorized test destination.
