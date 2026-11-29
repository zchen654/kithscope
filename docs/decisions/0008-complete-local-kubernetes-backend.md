# ADR 0008: Complete local Kubernetes backend

Date: 7 November 2026
Status: implemented within its bounded scope; several capabilities have no UI yet (`native/frontend-coverage.json`).

Kithscope has a complete practical local management backend. It replaces the
earlier Pods/Deployments-only and read-only operation scope. It does not change
the NSH TSX / Rust architecture ([ADR 0006](0006-native-tsx-workspace.md)).

## Resource, connection and frontend ownership

One dynamic GVR/scope engine handles built-ins and CRDs. Persistent actions require:

- the original connection and an internally allocated epoch;
- the view generation;
- the exact resource name and scope;
- the server UID.

Kubernetes versions remain opaque. Read-only virtual objects without a UID are
not actionable; no synthetic UID is assigned. Independent connections and
aggregate publishers keep per-cluster state and permission/error identity.
Captured pages, drafts, comparisons and sessions keep their accepted clients.
They never reload a mutable kubeconfig or resolve a new connection by display name.

Update, 19 November 2026: the `BackendClient` NSH class and its API, the
multi-cluster aggregates and compare, and the second log aggregator were removed
because no UI used them. The app talks to the Rust core through its own typed
hosts. Rust still retains complete objects, drafts, private reviewed requests and
session buffers; only small pages cross into TSX, request cancellation uses Rust
ownership guards, and UI callbacks never perform filesystem cleanup or
network/process waits.

## Authentication and sensitive values

Only explicitly selected ordered files and contexts are loaded. Library merge
precedence is kept. Relative references resolve against each selected file's
directory, and source identities distinguish aliases whose relative references
differ. There is no implicit `KUBECONFIG`, current-context mutation, helper
discovery or automatic connection.

A credential helper runs only after explicit approval. The approval is bound to:

- the exact executable bytes;
- its argument and environment configuration;
- the source and context fingerprint.

Secret argument and environment bytes stay in Rust; NSH receives masked
summaries and a private configuration fingerprint. Helper output is read as a
bounded credential protocol. Refresh is coordinated, cancellable and shared by
normal and log clients. Interactive renewal has separate explicit bounded IO.

Secret/ConfigMap values require explicit access and never enter routine resource
snapshots. Mutation review has an explicit sensitive-value access choice; a
masked document is never submitted as a resource body. Diagnostics and settings
never contain object bodies, credentials, drafts or session output.

## Reviewed operations and sessions

After server dry-run, a mutation keeps its exact private method, path,
content type and body, plus immutable UID/version preconditions.

- Conflicts preserve drafts.
- Network and ambiguous server failures report an unknown outcome; writes are not repeated.
- Rollback materializes the selected historical template exactly. It removes
  supported ControllerRevision strategic markers rather than merging current-only fields.
- Restart of an OnDelete workload is rejected with manual replacement guidance.
- Drain keeps a private reviewed plan and respects eviction, PDB and grace
  semantics. It observes old-UID termination and requires another review for
  newly appearing targets.

Logs, exec/attach and forwards keep their original transports and resolved Pod
UIDs. Logs have bounded source-aware retention, search/export pages and explicit
reconnect gap/overlap records. Forward listeners bind loopback only.

Kubernetes streaming endpoints are addressed by name and have no atomic UID
precondition. Checks before and after opening, and periodically while active,
detect observed replacements. A target change requires explicit recovery. No
command or input is replayed.

## Helm and historical metrics

Helm uses an explicitly selected, SHA256-reviewed external Helm 3 or 4 executable.
It is optional, not bundled and not located implicitly.

- Helm receives only a private task-owned configuration. It points to an
  ephemeral, authenticated loopback HTTPS broker inside the Rust process.
- The broker forwards through the accepted Rust client. User kubeconfig, exec
  helpers, ambient home/configuration and API credentials stay out of the child.
- The broker is a narrow exception to the no-local-HTTP-server rule. It is not a
  persistent daemon or a frontend renderer.

Helm keeps original chart semantics. A reviewed operation freezes:

- the original chart and values bytes;
- the executable and arguments;
- the release revision and storage UID/version.

Server dry-run is a preview. Templates that use time, randomness or lookups can
render differently when applied. Charts are not replaced with static renders to
claim byte-identical output. API/process failures and partial or unknown write
outcomes stay explicit. Repository/OCI credentials and private CAs live only in
bounded owned private files and are cleaned with their owner.

Prometheus uses either an explicit verified HTTPS endpoint or an explicitly
UID-selected Service through the accepted Kubernetes client. No monitoring is
installed. Metrics keep absent, denied, stale and unknown states; unknown usage
is never shown as zero.

## Verification boundary

Task-owned HTTP/TLS/WebSocket/process fixtures verify the production protocols,
including the Helm 3 lifecycle and repository/OCI behaviour. Automated
write tests use the owned disposable cluster (`native/test-cluster`). Other
real-cluster work uses only an environment the user explicitly chose and
authorized, within the scope they gave (for example read-only).

Native rendering, IME/VoiceOver, performance and other-platform runtime are
separate gates. Backend work does not authorize desktop focus, unlocking,
power/security changes or remote publishing.
