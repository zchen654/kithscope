# ADR 0003: Explicit inspection connections

Date: 3 November 2026
Status: implemented; extended by saved connections and guarded edits ([ADR 0005](0005-daily-use-connections-and-edits.md)) and approved exec credentials in the backend ([ADR 0008](0008-complete-local-kubernetes-backend.md)).

## Connections

Kubernetes access uses the `kithscope-kube` crate on an owned Tokio service runtime.

- The user selects an explicit kubeconfig file and context, then chooses Connect.
- Launch and fixture mode never read the default kubeconfig or `KUBECONFIG`.
- Changing selection never writes a kubeconfig `current-context`.

The workspace supports certificate and token configurations through kube's
custom-config path. It runs an executable credential helper (`exec`) only after
an explicit review ([ADR 0008](0008-complete-local-kubernetes-backend.md),
[ADR 0011](0011-remembered-plugin-approvals.md)) and rejects legacy
auth-provider plugins with an actionable message. Insecure TLS configurations
are rejected. Errors
shown in the UI omit raw server and helper bodies so credentials are not exposed.

Referenced files use bounded regular-file reads:

- 1 MiB for trust and client identity files;
- 64 KiB for token files.

Static identity bytes go through kube's TLS parser. A token-file layer keeps
automatic rotation and falls back to the last valid header, without the
library's unbounded reader. Configs are never rewritten.

## Lists and watches

Paginated lists publish complete bounded snapshots, then watch.

- Validated intermediate pages publish received counts and keep the previous
  complete set.
- Initial loading is labelled incomplete. During a relist, retained rows are
  labelled as the previous complete list.
- Partial staging objects never become selectable rows.
- A later page failure keeps the previous complete set and shows its error.
- A scope or connection change rejects obsolete progress with the same identity
  guards as resource data.

Resource versions stay opaque. Transport, object count, decoded cache, request
concurrency and stream queues are bounded. Recovery handles expired watches with
backoff; capacity and stale states stay visible. Requests carry a connection
identity, epoch and generation. Events and ownership are matched by UID; a
same-name replacement cannot reuse the old selection or target.

## Logs

A log session owns its original target, independent of resource navigation. It
has a dock and an expanded work tab. Hide, Stop and Close have separate meanings.
The reader is described in [ADR 0004](0004-bounded-native-log-reader.md).

## Verification and open gates

- Adapter fake-API tests and core, worker and component checks.
- The loopback API harness (`native/test-api`) for delayed pagination, relist
  preservation and late-scope rejection.
- The owned disposable cluster (`native/test-cluster`) for real read journeys.
  No existing cluster or default kubeconfig is used.

None of these substitutes for native interaction measurement. Open gates:

- native memory cleanup over repeated scope changes and log sessions has no passing measurement;
- presented-frame latency;
- physical IME and spoken VoiceOver.
