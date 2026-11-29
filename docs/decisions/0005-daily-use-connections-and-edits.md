# ADR 0005: Explicit saved connections and guarded resource updates

Date: 4 November 2026
Status: implemented; spoken VoiceOver and a physical input method remain unverified. Saved connections are superseded by [ADR 0012](0012-remembered-kubeconfig-files.md).

## Saved connections

Normal startup opens saved connection references, or Add connection when there
are none. Selecting a file discovers its contexts locally on a worker. Save only:

- the name and file reference;
- the selected context;
- the namespace selection.

Connect stays explicit on every launch. The following are not authorized:

- default kubeconfig discovery;
- credential copying;
- `current-context` rewrites;
- automatic Connect.

Exec credential plugins follow [ADR 0008](0008-complete-local-kubernetes-backend.md).

## Guarded updates

Existing resources may be edited under Kubernetes RBAC. A draft owns its
original connection, context, namespace, kind/name, UID and opaque
`resourceVersion`.

- Editable YAML excludes status and server-managed metadata.
- Bounded YAML parsing rejects aliases, duplicate keys and identity changes.
- Unknown fields and the original `managedFields` survive the full update body.

The write method is a strict server dry-run of an ordinary PUT replacement, then
a review of the diff and the exact submitted body. Apply rechecks the UID and
`resourceVersion` and submits that same candidate with optimistic concurrency.

- Never force ownership, retry an ambiguous write or redirect a draft after navigation.
- This is an ordinary update, not a server-side-apply merge. Kubernetes decides
  ownership of intentionally changed fields.
- A conflict requires an explicit fresh base and review; local draft text is kept.

Other operations follow ADR 0008.

Automated write tests use the owned disposable cluster (`native/test-cluster`).
Other real-cluster work uses only an environment the user explicitly chose and
authorized, within the scope they gave (for example read-only). A separate
editor identity has only the extra update verbs the synthetic
edit tests need. The harness verifies ownership, explicit context/config and the
loopback endpoint.

## Editor and logs

YAML uses the pinned NSH code editor: virtualized lines, native input, selection
and copy, line numbers, search, and budgeted off-thread highlighting.

Logs keep the persistent read-only log reader and logical anchor
([ADR 0004](0004-bounded-native-log-reader.md)).

- Formatting and filtering are worker-owned; pages stay bounded.
- Only explicit severity and timestamp formats are recognized. Raw retained data
  stays available, and export discloses evicted history.
- At most eight containers of one original Pod, connection and namespace may aggregate.
- A workload's logs aggregate at most eight of its Pods on the original connection.
- When timestamps cannot prove an order, the view discloses arrival order.
- Presentation changes never reconnect ingestion.

## Preferences and states

Preferences include appearance, log defaults, default shell,
Reduce Motion and Reduce Transparency. Both the app and system Reduce Motion
settings disable added motion. Shared controls use consistent hover, pressed,
selected, disabled and focus states. Native behaviour, contrast, IME and
accessibility need platform checks; source and component tests do not pass them.
