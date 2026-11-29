# Complete local Kubernetes backend

Current development scope is [ADR0008](../../../docs/decisions/0008-complete-local-kubernetes-backend.md). [frontend-coverage.json](../../frontend-coverage.json) tracks current UI status.

Production modules now provide explicit multi-file/exec authentication (`auth`), generic discovery/list/watch/inspection (`dynamic`), UID-checked references (`relationships`), guarded operations/drain (`operations`), terminal/forward sessions and workload Pod resolution (`sessions`), resource row/page, health and GitOps read models (`backend`), current/historical metrics (`metrics`), GitOps/Gateway/autoscaler/Karpenter projections and actions (`ecosystem`) and explicit Helm 3 or 4 workflows (`ecosystem::helm`). No default kubeconfig or automatic connection is introduced.

The preserved Pod/Deployment API and historical checkpoints below describe the compatibility adapter rather than the full expanded capability set.

## Preserved inspection/update compatibility API

This crate implements explicit Kubernetes configuration, Pods/Deployments inspection and opt-in guarded updates of existing resources. It does not select a default kubeconfig, read `KUBECONFIG`, change `current-context`, invoke credential helpers, or expose create/delete/exec/forward methods. [ADR 0005](../../../docs/decisions/0005-daily-use-connections-and-edits.md) records the expanded daily-use scope.

## Integration

Run methods on the service Tokio runtime, never a native UI callback:

- `Connection::load(path, context, epoch)` reads exactly the supplied file/context. Public loading requires an HTTPS endpoint with certificate verification enabled; every non-HTTPS scheme, including loopback HTTP, is rejected before client construction. TLS/client-certificate and bearer-token configuration is delegated to kube; insecure certificate verification is rejected. Explicit private fake-service/client-probe constructors remain separate test paths, with no public HTTP bypass flag. Connection identity includes canonical source path plus context. Caller increments epoch whenever connection settings change.
- `discover_contexts(path)` reads only the selected bounded config and returns context names/namespaces without connecting or loading referenced credentials.
- `prepare_edit(&Target)`, `validate_edit(&EditDraft, yaml)` and `apply_edit(&EditPreview)` implement bounded YAML parsing, strict server dry-run, exact-body/diff review and UID/resourceVersion-protected PUT. Reuse the accepted client for drafts; do not reread a changed kubeconfig to reconstruct its identity. Status/server metadata is excluded from editable YAML; unknown fields and managed metadata survive the submitted body. Conflicts and ambiguous writes are never forced or automatically retried.
- `namespaces(generation)` returns a stamped result with either names or an actionable error. A denied enumeration does not prevent `subscribe` with explicit namespace strings.
- `subscribe(Kind::{Pods,Deployments}, namespaces, generation)` returns a coalescing `watch::Receiver<Snapshot>`. Empty scope requests all namespaces; it does not auto-fallback to an unrelated namespace. Drop the owning `Subscription` to abort work.
- `detail(&Target)` returns the actual typed object and server-object YAML. `events(&Target)` filters the core Event API by involved-object UID. `owners(&Target)` follows actual controller references through UID-checked ReplicaSets and Deployments, without name inference.
- `logs(Target, container, previous)` returns a bounded message receiver. The target/stamp never follows navigation. Current logs follow; previous logs do not. Both request a timestamped tail of up to 1,000 lines. Drop the owning `LogStream` to stop; retaining its receiver alone does not retain the task.

Every result/snapshot includes `Stamp {connection, epoch, generation}`. **The UI owner must compare all three against its active request before applying any result.** Cancellation is an optimization, not this correctness check. Details and logs also verify UID. Logs check before opening the name-addressed endpoint, recheck immediately after opening before publishing Connected or any data, then recheck approximately every two seconds. A replacement observed during setup ends with Replaced and no log publication. This narrows the standard-server setup race, but the endpoint has no atomic UID precondition; identity enforcement and replacement detection are not protocol-atomic. An established stream retains its original target and is never automatically retargeted. Sessions retain their original connection even after navigation.

`Ready` means the complete paginated list has been acquired, not an authentication or global permission guarantee. `Stale` retains the last complete set while reconnecting. Watch denial is `Degraded` and polls the complete list every ~15 seconds without retrying that forbidden watch until an explicit scope/connection restart. Failed pages never publish a partial set; relists replace the whole set and remove missing objects. Resource versions remain opaque and must agree between pages. Watch EOF/errors/410 lead to fresh pagination. Normal EOF resets the failure attempt; actual failures use exponential backoff and jitter. Applied but not yet coalesced watch events are retained when the stream ends, so stale state includes observed UID replacements and deletions. HTTP 429 guidance is preserved per response before kube discards the headers. The larger valid Status-body or `Retry-After` delta-seconds/HTTP-date hint is capped at 60 seconds, then combined with the existing subscription backoff and jitter. Oversized/failed error bodies remain bounded and cannot erase a valid header hint. Successful log streams remain incremental. Namespace/detail/log requests are still one-shot; their shared error text does not promise automatic retries.

## Bounds

Per connection: four resource subscriptions, eight live log streams, four concurrent ordinary requests, and at most 32 namespaces per subscription. Ordinary JSON/watch response bodies and log error-status bodies are capped at 16 MiB before kube decoding; watch streams exceeding this cap relist. Successful logs use a dedicated transport without a cumulative body limit or idle read timeout: fixed-size reads, the bounded parser/channel and retained application buffers constrain memory. Log setup has a 40-second deadline; periodic UID checks use the ordinary bounded/time-limited client, and dropping the stream aborts quiet network reads. Current follow requests omit Kubernetes `limitBytes`, which would otherwise terminate the stream at a cumulative server-side byte count; previous logs retain the 8 MiB server limit. This alpha does not silently reconnect log sessions. Each list cache has at most 10,000 objects / 32 MiB serialized content; at most 128 pages, 16 KiB continuation tokens, and no repeated token. Initial lists publish atomically; validated page counts can be published without presenting partial resources as complete.

List objects discard annotations and managed fields; fetch details for factual YAML. Raw parser input and decoded published log-line storage are capped at 16 KiB and 128 queued messages, with visible truncation flags and replacement decoding for malformed UTF-8. The application owns retained-log/global cache limits and must disclose eviction/search scope.

## Validation

Use the pinned toolchain and an isolated target directory:

```sh
CARGO_TARGET_DIR="$PWD/native/target-alpha-kube" native/scripts/cargo-local test --locked -p kithscope-kube
CARGO_TARGET_DIR="$PWD/native/target-alpha-kube" native/scripts/cargo-local clippy --locked -p kithscope-kube --all-targets -- -D warnings
```

Tests use a fake HTTP service and project-specific temporary config files only. They do not open a cluster or default config. They exercise pagination, stale/410 recovery, replacement UIDs, late deletes, denied enumeration/manual scope, request stamps, UID-filtered Events, owner chains, factual YAML, current/previous log semantics, explicit config/source identity, unsupported helper auth, malformed output, bounds, cancellation and API errors. Fake-service success is not real-cluster or native interaction evidence.

Authentication scope: certificate/bearer-token paths are loaded through kube; only dedicated local-cluster authentication will be integration-validated by the harness. Exec and auth-provider plugins return explicit unsupported-auth errors before execution. Discovery is restricted to namespace enumeration and the fixed core/apps API routes; generic API discovery and broader authentication compatibility remain incomplete.

Checkpoint, 3 November 2026: 23 fake-service/config tests passed (1.25 s), doc tests passed, `clippy --locked -p kithscope-kube --all-targets -- -D warnings` passed, and package formatting passed. No real-cluster request or native UI validation was performed by this adapter checkpoint. The app/harness owns those integration gates.

Sustained-log correction: the transport test service now uses the same response-budget layer as production. New regressions cover successful current logs beyond the 16 MiB JSON/watch budget, oversized ordinary/error bodies, and aborting an established quiet body. Coordinated validation: 26 adapter tests and doc tests passed (1.09 s); strict all-target Clippy passed after removing a redundant test-service clone; package formatting passed. The sustained fixture delivered 4,097 × 4,096-byte lines (16 MiB + 4 KiB) through the production response-budget layer, current follow omitted `limitBytes`, and previous logs explicitly retained `limitBytes=8388608`. No real-cluster or native-platform validation is claimed by these fake-transport results.

Post-open identity checkpoint, 4 November 2026: 27 adapter tests and doc tests passed (1.20 s), strict all-target Clippy and formatting passed. The new failure-injection test returns a replacement UID only after the named logs response opens and verifies an exact terminal Replaced message with no Connected or Line publication. This fake-transport check establishes publication ordering, not an atomic Kubernetes protocol precondition or native-platform acceptance.

Focused post-integration review, 4 November 2026: normal watch EOF no longer accumulates synthetic failure backoff; coalesced UID replacements/deletions survive stream failure; malformed UTF-8 expansion remains inside the published line budget. Three before-fix regressions were reproduced; final validation passed 30 adapter tests, doc tests, strict all-target Clippy and package formatting.

HTTPS policy checkpoint, 4 November 2026: a public HTTP+bearer configuration was demonstrated to load successfully before the scheme guard. Public loading now rejects every non-HTTPS endpoint before client construction; positive config-only fixtures use non-contacted HTTPS. All 31 adapter tests and doc tests, strict all-target Clippy and package formatting passed. Explicit private fake-service/client-probe transports remain separate fixtures, without a public bypass.

Bounded source-file checkpoint, 4 November 2026: public loading reads one regular-file handle with a 1 MiB source-byte limit plus one oversize sentinel; metadata is not the only bound and the selected source is not reread. Unix opens additionally use O_NONBLOCK/O_NOFOLLOW after canonicalization and recheck the opened handle. Existing kube parsing/multi-document merge is reused, with a small typed resolver preserving relative CA/client-cert/client-key/token-file semantics. UTF8, UTF8 BOM and UTF16 LE/BE BOM parity tests match kube4.2 read_from. Exec helpers remain unsupported. Non-Unix platforms retain regular-file checks and byte bounds but have not received equivalent open-time race hardening or platform qualification here. All 35 adapter tests, strict Clippy and formatting passed; only an existing-libc Unix dependency entry was added.

Referenced-file checkpoint, 4 November 2026: selected CA/client-cert/client-key files are bounded at 1 MiB each and hydrated in memory for kube TLS parsing. Effective token files are bounded at 64 KiB, refreshed automatically after about 50 seconds on demand, shared across normal/log clients, and re-resolved for atomic file/symlink rotation. Failed refreshes retain the last valid sensitive header; initial invalid/newline credentials are rejected without trimming or logging. Inline data wins over files; Basic wins over inline token, which wins over tokenFile. All loading and actual file reads run on bounded regular-file blocking paths, not native or async I/O workers. Only token-file connections add a 4-request auth buffer; other auth paths retain the existing client stack. Validation passed 43 adapter tests/doc tests, strict Clippy and formatting.


Rate-limit regressions use Tokio paused time in `recovery_tests.rs`, with `test-util`
only in dev dependencies. An explicit real-Service/TLS fixture check is available
through the app test `rate_limit_tests::explicit_loopback_rate_limit_recovery_and_cancellation`;
it starts and owns an isolated loopback child and never selects a cluster.

The explicitly opted-in owned-cluster edit journey verifies metadata/spec updates, restoration, denied/immutable writes and conflicts through the guarded fixture. Ordinary tests never connect to a cluster. Native UI proof remains separate.


## Connection reliability checkpoint · 6 November 2026

Explicit loading now rejects
ambiguous selected context/cluster/user names. Ordinary HTTP operations have a
40-second complete-response deadline, including stalled bodies; TLS failures and
timeouts have separate sanitized error kinds. List/watch authorization errors
include the fixed API route and attempted operation. A watch cycle has a35-second
setup/lifetime deadline in addition to its requested25-second server timeout.
A stalled429 status body has a5-second read deadline, retaining valid header guidance.
Namespace and Event pagination reject inconsistent resource versions; Events are
also filtered locally against the original involved-object UID.

Configuration loads and rotating-token reads share four blocking-work slots. Slot
acquisition and the worker result each have a40-second deadline. Uninterruptible
system file calls retain their slot after async cancellation/timeout until the
actual work finishes. Token refresh failures retain the last valid sensitive header,
as before. Drop still cancels async requests, retry sleeps, watches and log streams.
The app captures the accepted Rust transport with a log command before the next
worker poll, independently of subsequent browser disconnect/navigation.

290 ordinary Rust tests, read-only owned-cluster/TSX journeys and synthetic real-TLS
checks pass. The report preserves original regression failures, a stale ignored
watch-test expectation, editing/packaging failures and remaining authentication,
diagnostic and platform limits. No credential helper, default kubeconfig, persistent
cluster mutation or desktop interaction was used for this follow-up.
