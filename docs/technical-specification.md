# Kithscope technical specification

Kithscope is a compact Kubernetes desktop client for finding resources,
investigating failures and performing routine operations. It runs as Rust
services with NSH 0.10.1 TSX presentation in embedded QuickJS on NSH's native
desktop backends ([ADR 0006](decisions/0006-native-tsx-workspace.md),
[ADR 0016](decisions/0016-nsh-0101-upgrade.md)). macOS comes first. Kubernetes
access, resource state and sessions stay independent of the UI so Linux and
Windows can reuse the same core.

Related documents:

- [performance plan](performance-plan.md): proposed targets, not measurements;
- [implementation plan](implementation-plan.md): milestones, status and acceptance scenarios;
- [UI design guide](contributing/UI_DESIGN.md) for appearance and interaction.

## 1. Decisions and boundaries

### Product decisions

- Use Longbridge NSH. Deliver macOS first, with Linux and Windows planned.
- Prioritize responsiveness, low resource usage and a small distribution.
- Follow Kubernetes resource names and hierarchy. Do not add an Application abstraction.
- Keep useful operational features regardless of whether a competing product charges for them.
- Exclude AI features, product accounts, activation, subscriptions, upsells and
  commercial administration.
- Use the compact resource browser:
  - cluster in the sidebar;
  - resource title, searchable namespace input and resource search in the header;
  - details overlay the right side without resizing the table;
  - Open in tab opens the resource in its own work tab; the list keeps its
    scope, selection and geometry.
- Use one 48pt header (geometry in the UI design guide): title/count, joined
  namespace/search control, then view controls. Pods include All / Needs
  attention, status and columns here; there is no second toolbar. Lists begin
  immediately below the header.
- Namespaces support multiple selection, remembered per context. Empty selection
  means all namespaces. Cluster-scoped lists show a static “Cluster-scoped” label
  in the namespace slot.
- Pod rows expose Logs and Shell on hover or selection. Inspector context, name,
  status and tabs stay fixed above scrolling content. Details are capped at 55%
  of the workspace.
- Each log, shell and forward keeps its own immutable cluster, namespace,
  Pod UID and container as navigation changes:
  - logs show in the dock and in one Logs tab per source (a container, or a
    workload's Pods, aggregating up to 8), up to four sessions at once;
  - shells open in a resizable bottom pane with retained work tabs;
  - forwards appear in place on the resource's Ports and on the Forwards page.
- Avoid duplicate status bars and resource totals. Filtered counts give context,
  such as “3 of 24 match.”

### Engineering choices

| Choice | Selection | Reason |
| --- | --- | --- |
| UI implementation | NSH TSX in embedded QuickJS, compiled ahead of time; Rust components for tables, editors, diffs, the log reader and the terminal | Fast presentation iteration; Rust keeps credentials, transport, state and bounded buffers |
| macOS rendering | NSH AppKit backend | Fits the framework and macOS-first scope |
| Other desktops | NSH GTK and Windows backends | Share Rust behaviour on each platform's supported backend |
| Kubernetes client | `kube` / `kube-runtime`, with `k8s-openapi` for selected built-ins | Typed Pod logic plus dynamic discovery for other resources |
| Concurrency | Rust-owned Tokio service runtimes, bounded bridge to NSH | Network and parsing work never block interaction |
| Runtime topology | One desktop process; no persistent daemon. The only local HTTP listener is the task-owned Helm broker ([ADR 0008](decisions/0008-complete-local-kubernetes-backend.md)) | Simple packaging, startup and lifecycle |
| Persistence | Versioned settings file; resource caches in memory | No database needed |
| Shipping sequence | Inspection alpha, daily operations beta, complete macOS release, other platforms | Prove the hard foundations before widening coverage |

These choices change only through a decision record. A UI review may change
presentation without changing the service contracts below.

## 2. Stack and dependencies

- NSH 0.10.1 is pinned to release commit `b799cb02bf7b01ffec81b2d2df6b42fee56f9b74`
  ([ADR 0016](decisions/0016-nsh-0101-upgrade.md)).
- `native/scripts/prepare-nsh-0.10` prepares the hash-verified tree offline into
  the ignored `.tools/nsh-0.10/`, with the reviewed compatibility patch from
  `native/dependencies/nsh-0.10`. `native/Cargo.toml` patches the NSH crates to it.
- `native/scripts/cargo-local` and `native/rust-toolchain.toml` pin the Rust toolchain.
- `native/scripts/build-ui` compiles TSX ahead of time into `native/ui/Workspace.qbc`.
  The TypeScript compiler and UI build tools never enter the release package.
- No GPUI, WebView/DOM or Node production runtime.

Kithscope uses NSH's DataTable (viewport-based cell virtualization, app-controlled
sorting), Combobox, code editor and native terminal renderer. The log reader is
a persistent read-only NSH Editor with a logical reading anchor ([ADR 0004](decisions/0004-bounded-native-log-reader.md)).
Using a component does not prove Kithscope's update performance, accessibility or
large-list behaviour; those remain native gates.

Commit `Cargo.lock`. Keep production dependencies separate from NSH CLI/build
tooling and test/dev dependencies. Audit Cargo feature resolution and the
package (`native/scripts/audit-package`).

## 3. Release scope

| Capability | Inspection alpha | Daily operations beta | Complete macOS release | Current app |
| --- | --- | --- | --- | --- |
| Kubeconfig, context and namespace search | Required | Required | Required | Explicit files and saved cloud targets |
| Pods and Deployments, details, ownership, Events | Required | Required | Required | Done |
| YAML viewing and copy | Required | Required | Required | Done |
| Current/previous container logs | Required | Required | Required | Done |
| Reconnection, stale state, RBAC errors | Required | Required | Required | Done |
| Current CPU/memory when available | Optional | Required with graceful absence | Required | Pods, workloads and Nodes show live usage |
| Container exec and port forwards | Not required | Required | Required | Pod shells; forwards from Pod, Deployment, Service, StatefulSet |
| StatefulSets, DaemonSets, Jobs, CronJobs | Deferred | Required | Required | Generic workflow |
| Services, Ingresses, EndpointSlices, NetworkPolicies | Deferred | Required | Required | Generic workflow |
| ConfigMaps, Secret metadata, PVCs, PVs, StorageClasses, Nodes, Namespaces, ServiceAccounts | Deferred | Required | Required | Generic workflow |
| CRD discovery and generic resource viewing | Deferred | Initial | Required | Done |
| Existing-resource YAML edit/diff | Not required | Guarded dry-run, review, explicit Apply | Required with concurrency safeguards | Done |
| Scale, restart, delete, create | Not required | Development only | Required with concurrency safeguards | Scale, Restart, Suspend/resume, Roll back, Run now, Cordon, Drain, Delete; create via New resource (⌘N) |
| Resource history and command navigation | Basic keyboard only | Required | Required | Go to (⌘P) with Recent resources, kinds and actions |
| Local terminal, multiple windows | Deferred | Optional experiment | Follow-up unless promoted | Open Terminal opens the user's terminal app; no embedded local terminal or multiple windows |

The complete release includes routine changes. A read-only first milestone was a
delivery sequence, not a permanent restriction.

Helm releases, GitOps (Argo CD, Flux), usage history from an existing
Prometheus and Node maintenance (cordon, drain) are in the app, on the backend
of [ADR 0008](decisions/0008-complete-local-kubernetes-backend.md). No
cluster-side agent, CRD installation, metrics installation or SaaS backend is
required. The workspace browses one cluster at a time; sessions may stay
attached to previously visited clusters.

## 4. Architecture

```mermaid
flowchart TB
  UI[NSH TSX views and native components]
  VM[View models and command routing]
  CORE[Resource store and query engine]
  K8S[Kubernetes adapter and subscription manager]
  SESS[Logs exec and port forward sessions]
  CONFIG[Kubeconfig auth and preferences]
  API[Kubernetes API servers]
  AUTH[Approved credential helper executables]
  UI <-->|Small view updates and commands| VM
  VM <--> CORE
  CORE <--> K8S
  VM <--> SESS
  K8S --> CONFIG
  SESS --> CONFIG
  K8S <-->|HTTPS list watch discovery| API
  SESS <-->|Log and upgraded streams| API
  CONFIG --> AUTH
```

### Module boundaries

| Module | Responsibility | Must not own |
| --- | --- | --- |
| `kithscope-core` | Pod rows, attention rules, queries, log sessions and bounded buffers | NSH types, sockets, filesystem access |
| `kithscope-kube` | Configuration and auth, clients, discovery, permissions, list/watch, mutations, sessions, Helm, metrics | View rendering or UI selection |
| `kithscope-app` | Startup, workers, native components, typed TSX hosts and bridge, preferences, shutdown | Domain logic duplicated per OS |
| `native/ui` | TSX presentation: pages, controls, focus, shortcuts | Direct API calls, credentials or full objects per row |

### Execution model

- Respect NSH's engine/component ownership and the OS UI thread. Reactive state
  changes enter through NSH's dispatch mechanism.
- Kubernetes I/O, decoding, queries and stream parsing run outside UI callbacks.
  No synchronous HTTP, helper process waits, YAML parsing or large sorts in input
  or render handlers.
- Use bounded channels and immutable snapshots or compact deltas. Send row
  identities and changed fields, not whole collections per frame.
- Every long-lived task has an owner, a cancellation token and bounded shutdown.
  Dropping a panel leaves no orphan watcher or stream.

## 5. Identity and state contracts

```text
ContextId       = identity for a file and context or a saved cloud target
ConnectionEpoch = generation changed when endpoint, trust, auth or impersonation changes
ResourceType    = group + version + plural resource + namespaced flag
ResourceKey     = ContextId + ConnectionEpoch + ResourceType + namespace + name + UID
ViewScope       = context + epoch + resource type + namespace selection + server selectors
ViewGeneration  = incremented when a view changes its scope
StoreRevision   = application-local monotonic revision for one subscription
SessionId       = unique identifier with an immutable original target
```

`ContextId` distinguishes contexts with the same display name in different
configuration sources. Never key clients or permissions by server URL alone: two
users or impersonated identities on one server can have different access. Raw
credentials never appear in persisted identifiers or logs.

Kubernetes `resourceVersion` is an opaque server value, separate from
`StoreRevision`. UID distinguishes a deleted object from a same-name replacement.

- Before exec, forwarding or a mutation, revalidate the target identity. A
  replacement is a new target.
- Mutations use server preconditions where available.
- Exec and forward endpoints address Pods by name and have no UID precondition.
  Recheck immediately before connecting and cancel on observed replacement. The
  check-to-connect race remains; do not claim atomic identity enforcement.

Every asynchronous result carries its context, epoch and request/subscription
generation. Results with a stale generation are ignored. Cancelling old work is
an optimization; generation validation is the correctness guarantee.

The resource store holds one compact representation per active subscription.
List projections and full objects are separate. Full objects are fetched on
demand for YAML and details and evicted through a bounded cache. Table rows do
not retain large annotations or managed fields they do not display.

Selection refers to a stable resource key, never an array index. Filtering a
selected resource out clears actionable selection. An open detail view may show a
labelled deleted or stale object but never silently selects its replacement.
Opening details preserves list width, sort, scroll and keyboard anchor.

## 6. Kubernetes connection and authorization

### Configuration and authentication

- Load only kubeconfig files the user added (`~/.kube/config` only when they
  choose it); list every context in them and read them again on request. Never
  read default locations or `KUBECONFIG` implicitly, and never connect on load
  ([ADR 0012](decisions/0012-remembered-kubeconfig-files.md)). Keep the client library's merge and path
  semantics; do not hand-roll a parser.
- Choosing a context changes Kithscope's local selection only. It never rewrites
  the kubeconfig `current-context`.
- Support CA data/files, client certificates, bearer tokens and token files.
  Respect configured proxy and TLS settings. Reject insecure TLS; never disable
  verification to recover a failed connection.
- A new session starts in the local cluster library. Browsing, selecting,
  favoriting and filtering are local. Connect or Return starts authentication.
  Opening the library or Settings never retargets a running operation.
- [ADR 0017](decisions/0017-cloud-connections.md) adds direct provider
  connections. Review a locally installed CLI and exact arguments separately
  for discovery and credential retrieval. Browser sessions use a system
  browser, a one-shot loopback callback and PKCE. Keep credentials, provider
  responses and callback parameters in Rust. Bundle no cloud CLI.
- A saved cloud connection contains a non-secret recipe and server/CA pin.
  Validate the target again on reconnect or certificate renewal. Preserve the
  verified Kubernetes identity separately from the CLI profile, OAuth account
  or kubeconfig user alias. Query SelfSubjectReview only if advertised. A
  denied or unsupported review leaves the authenticated name unavailable.
- An exec credential helper is a local code-execution trust boundary. It runs
  only after explicit approval bound to its exact executable, arguments,
  environment and source ([ADR 0008](decisions/0008-complete-local-kubernetes-backend.md)).
  Approval is invalidated when any of these change. Connect shows the review
  (resolved command, masked arguments, environment names, protocol). An
  approval lasts for the app session unless the user chooses Remember: then
  `exec-approvals.json` beside the settings (0600, at most 64, newest kept)
  keeps the canonical executable path and SHA-256, digests of the arguments
  and of the environment names and values, the environment names, the
  protocol and the kubeconfig source. No argument or environment value is
  stored, and the executable is hashed again before a remembered approval is
  used ([ADR 0011](decisions/0011-remembered-plugin-approvals.md)).
- A kubeconfig plugin retains control of its own OAuth or device flow.
  The sign-in sheet shows its URL and code with Copy code and open,
  and stops it after 10 minutes. When `aws eks get-token` fails because its SSO
  session expired, the sheet offers the provider's own `aws sso login` (same
  executable, `--profile` from the plugin's argument or `AWS_PROFILE`) as a
  separately approved command, then runs the plugin again; other providers'
  recoveries follow [ADR 0011](decisions/0011-remembered-plugin-approvals.md). Each CLI keeps its
  own token cache.
- A Finder-launched app has a minimal PATH and never sources shell startup files.
  A bare helper name resolves through PATH, then `/opt/homebrew/bin`,
  `/usr/local/bin`, `~/.local/bin`, `~/bin`, `~/google-cloud-sdk/bin`,
  `~/.krew/bin` and `~/.azure-kubelogin`. The helper process gets the same
  directories after its inherited PATH. The review shows the resolved path.
- Handle helper expiry, error, cancellation and interactive modes. Do not claim
  full `client-go` compatibility because `kube` loads a file.

Kubernetes exec authentication has a credential protocol with `Never`,
`IfAvailable` and `Always` stdin modes. Report stdin availability accurately. A
helper that needs interactive stdin needs an intentional auth flow or a clear
unsupported-mode error. Credentials and helper stdout never enter application
logs. [Kubernetes authentication](https://kubernetes.io/docs/reference/access-authn-authz/authentication/#client-go-credential-plugins).

### Permissions and failures

Server authorization is the authority. Capability checks can improve
affordances, but a cached permission does not guarantee the next call. Scope
permission caches by context, identity, namespace, resource, verb and
subresource. Invalidate them on connection/auth changes and authoritative denials.

Never request cluster-admin. Logs, exec, forwarding and mutations each need their
own permissions. Verify the HTTP method and RBAC verb used by each streaming
transport in the integration matrix.

| Condition | Required behavior |
| --- | --- |
| No saved connection | Add connection; the shell stays usable |
| 401 or expired credentials | One coordinated refresh/re-auth flow; no per-resource prompt storm |
| 403 | Name the denied resource/action and scope; unrelated resources stay usable |
| List allowed, watch denied | Keep the list as a labelled snapshot with explicit refresh; do not retry a forbidden watch forever or call the data live |
| Namespace listing denied | Accept a manually entered namespace; never require cluster-wide namespace access |
| Discovery partly denied | Accessible resources stay usable; unavailable groups are named |
| Metrics unavailable | Show unavailable values and the reason, not zeros |
| TLS/proxy/DNS/network failure | Distinct diagnostic and retry action; retained rows labelled stale |
| Rate limit | Honour server retry guidance; back off with jitter |

The namespace picker searches cached names locally. When enumeration is
forbidden, a “Use namespace …” action accepts a syntactically valid name and
tries the scoped request. An empty list does not prove the namespace exists or
that all resources are visible.

## 7. Live data and query pipeline

Use `kube-runtime` where it meets the contract; do not write a controller
framework. [kube-rs architecture](https://kube.rs/architecture/).

### Subscription lifecycle

1. Acquire a subscription keyed by context, epoch, resource type, namespace and
   server-side selectors. Share it between consumers with the same key.
2. Load a consistent initial list with bounded page sizes. Show progress
   honestly; a partial page count is not the total.
3. Watch from the completed list state. Apply adds, updates and deletes to the
   store, then publish compact view changes.
4. Reconnect transient failures with bounded exponential backoff and jitter. When
   the server can no longer serve the resource version (`410 Gone`), rebuild from
   a fresh list. [API concepts](https://kubernetes.io/docs/reference/using-api/api-concepts/).
5. Release unused subscriptions after a short grace period. Keep subscriptions
   that active sessions need; do not watch every resource in every cluster.

During a relist, build the replacement set separately and swap only when it is
complete. Keep the previous view visibly stale meanwhile, then remove resources
missing from the new set. A failed relist never empties the screen or marks a
partial set live. Resource versions are not compared as integers. Background
refreshes never blank or flicker known values.

### Per-connection budgets

An idle watch is cheap: one stream served from the API server's watch cache.
What costs is each watch's list and the objects it keeps, so each connection
budgets those rather than counting watches:

- at most 16 live subscriptions (watches);
- at most 3 subscriptions listing at once, initial list or relist. The rest wait
  in order and keep their current state; a slot frees when the list completes,
  fails or is cancelled;
- 4 interactive requests in flight, plus 1 on a separate background lane
  (`Connection::background`) for prefetch and counts, which never takes an
  interactive permit;
- a retained-object count across live subscriptions
  (`Connection::retained_objects`). The core only counts; the app evicts above
  `RETAINED_OBJECT_BUDGET` (50,000 objects);
- 8 log streams.

`resource_count` sizes a collection with one `limit=1` list (its item plus
`remainingItemCount`), and reports unknown when the server omits that count.

The app keeps the Pods and Deployments lists live together for the current
namespace scope: switching between them shows the other's current rows without
a new list, and both sidebar counts are live. A scope or connection change
restarts or drops both. If the hidden list takes the connection over the
budget, it is dropped and comes back, with its cached rows, on the next switch.

Connection and resource state are separate:

- connection: `connecting`, `connected`, `reconnecting`, `auth-required` or `offline`;
- resource data: `loading`, `partial`, `live`, `snapshot`, `stale` or `error`;
- resource access: `unknown`, `allowed` or `forbidden`.

A connected cluster can have a forbidden resource or stale metrics. A quiet watch
is not stale. Show freshness near the affected header or list, and connection
status near the cluster control, without a global bottom bar.

### Performance rules

- Coalesce repeated updates for one UID within a short window (initially 50 ms).
  Preserve final deletion/recreation semantics. Never drop events in a way that
  makes the store incorrect.
- Bound ingress queues. A consumer that falls behind either applies safe keyed
  coalescing or is marked stale and resynchronized. Never discard arbitrary deltas.
- Filter and sort off the UI thread. Sort by numeric CPU, memory, counts and
  timestamps. Use a stable name/UID tie-breaker and put missing samples last
  in either direction. Sort the full filtered snapshot before windowing.
  A header click reuses the subscription. Cache the order only for its source
  snapshot, sort choice and applicable metric samples.
- Free-text search filters the loaded scope locally. Label and field selectors
  change the server subscription. Do not imply server-side full-text search.
- Query generations protect typing from stale results. Echo immediately; publish
  only the latest result.
- Virtualize visible rows and cells, including horizontal columns. No timer, API
  request or full object copy per row. Age labels share a low-frequency clock.
- Do not resort on every metrics tick under the pointer. Coalesce resorting and
  keep the selected/visible anchor.
- Bound inactive-context caches, full-object caches and all log buffers. Past a
  limit, ask for a narrower scope and disclose incompleteness; never label a
  truncated list “all”.

## 8. Resource and investigation behavior

### Pods

Default columns: Name, Status, Ready, Restarts, CPU, Memory, Node, Age. Add
Namespace when viewing several namespaces. Support sorting, column visibility,
column resizing, selection and context actions. A row press selects; the name or
Enter opens details. Logs and YAML shortcuts act only on a visible selected target.

Keep raw Pod phase, conditions, container and init-container states, termination
details and restart counts in the domain layer. `CrashLoopBackOff` is not a Pod
phase; the friendly status is derived without overwriting raw facts.
[Pod lifecycle](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/).

“Needs attention” is a deterministic classification with two categories:
**Active issue** and **Recently recovered**. It is not a diagnosis and does not
claim every included Pod is down. Active issues take precedence.

| Evidence | Attention behavior |
| --- | --- |
| Current container/init-container failure, Failed/Evicted Pod, or Unknown state | Active issue; show the reason and affected container. Unknown is missing information, not a proven failure |
| PodScheduled=False with an unschedulable reason | Active issue; show scheduling evidence and link to Events |
| Running but required containers/readiness gates are unready | Active issue immediately; include the condition and transition time |
| ContainerCreating for more than 10 minutes, or deleting for more than 5 minutes | Active issue; labelled stuck, with observed timestamps |
| Ready Pod with a recorded restart within the last 30 minutes | Recently recovered; warning emphasis, original Running status, termination reason and previous-log action. Never described as a current outage |
| Normal Pending/creating/terminating, completed Job, or restarts older than 30 minutes on a ready Pod | Excluded on that evidence alone |

Evaluate current conditions and container states before display status or
restart history. Thresholds use real timestamps, not rounded display strings. A
cumulative restart count without a known recent time is not enough. Recovered
warnings expire as time passes, even without a watch event. Count, row marker and
Issue explanation share one predicate and namespace scope. Thresholds are fixed.

### Details, relationships and Events

- The inspector is an independent right overlay with close control and resize
  bounds, capped at 55% of the workspace. It does not affect table width. Table
  and details scroll independently.
- Overview, Events and YAML keep the resource identity across tabs. Deleted or
  stale objects are labelled; actions revalidate identity.
- Owner references resolve by UID and type, including Pod → ReplicaSet →
  Deployment. Never infer ownership from a name prefix.
- ConfigMap/Secret links come from actual volume and environment references.
  Network relationships come from selectors and endpoints, and are marked as
  inferred, unlike explicit ownership.
- Events are supporting evidence, not an audit log or the sole source of health.
  Filter Events by object UID, not name alone. Group repeats without inventing
  order across unsynchronized clocks.
- Error, loading, empty and forbidden are distinct states. Zero Pods and
  inability to list Pods never look the same.

### Metrics and other resources

Read current usage from the cluster's resource metrics API when available.
Metrics are optional for browsing; no monitoring stack is installed. The API
supplies current CPU/memory, not history.
[Resource metrics pipeline](https://kubernetes.io/docs/tasks/debug/debug-cluster/resource-metrics-pipeline/).

Usage history comes from a Prometheus the cluster already runs, reached only
through the Kubernetes API service proxy with the connection's own credentials.
Each connection looks for one once (read-only Service lists in common
namespaces, then a probe query) unless the user turns it off for that saved
connection. Queries use cadvisor metrics with escaped names, bounded steps and
samples, one query pair per inspector, and UID-checked targets.

Proposed refresh: 15 seconds for visible metrics, suspended when unused. Batch
requests by scope, not per row. Track sample time; show “—” with a reason for
missing or stale values. Store CPU in a normalized numeric unit and memory in
bytes. Label limits, requests and usage distinctly.

A resource registry drives built-in columns and details. Each entry declares
scope, group/version/resource, normalization, columns, supported actions and
relationship resolvers. CRDs use discovery and server-provided table columns
when supported, with a name/namespace/age/YAML fallback. Never guess plurals,
scope, API version or kind from a display name.

## 9. Logs, exec and forwarding

`kube::Api` provides log streaming, exec and Pod port forwarding; exec and
forwarding use WebSockets. Validate protocol compatibility through the proxies
and server versions being supported. A library method does not prove every
cluster transport works. [kube API reference](https://docs.rs/kube/latest/kube/api/struct.Api.html).

### Logs

- Explicit container choice, including init, sidecar and ephemeral containers.
  Current and previous instances are distinct streams.
- Initial tail of 1,000 lines. Follow/pause, timestamps, local search, copy and
  explicit export. Search covers the retained buffer, not the cluster's history.
- Pause stops auto-scrolling while ingestion continues within the buffer limit.
  Stop ends ingestion.
- Per-stream limit: 20,000 lines or 8 MiB, whichever comes first; global budget
  64 MiB. Mark evicted history and truncated oversized lines. Exports stream to
  disk.
- Bound line length, decode UTF-8 incrementally and isolate malformed output. No
  escape sequence may run a local command or write the clipboard.
- Coalesce visual updates, not log semantics. If input exceeds capacity, disclose
  dropped data or stop the stream with a clear state.
- Reconnection may overlap or miss records; logs are not exactly-once. Mark
  reconnect boundaries and use timestamps and container identity to limit
  overlap without deleting legitimate identical lines.
- A Pending container may have no logs, and previous logs may be unavailable.
  Report these as facts, not errors.

### Container shell

Exec uses the accepted connection and a specific context, Pod UID and container.

- The shell opens in a resizable bottom pane that can expand to the workspace;
  each shell also has a retained work tab, at most four.
- Setup lists regular, init and ephemeral containers with their state. A shell
  starts only in a container reported running, checked again with the original
  connection and Pod UID.
- The shell command is Auto (Bash, then Ash, then Sh) or an explicit choice. It
  is never built by concatenating user text into a host shell invocation. A
  container without the shell gets an actionable error.
- Rendering uses NSH's native terminal and its `VtEmulator`/`vte` parser. A Rust
  worker owns raw bytes, the bounded grid and history, snapshots, input and
  transport. TSX receives only setup and lifecycle metadata.
- There is no local host PTY. Never inject a debug container.
- Terminal output cannot change the local clipboard, open links or run local programs.
- Escape goes to the remote program; Cmd-Escape returns to application controls
  without stopping it.

Bounds and their tests are in `native/crates/kithscope-app/src/pod_shell*.rs`.
Physical IME and spoken VoiceOver are unverified.

After an exec disconnect, never replay the command or typed input. Offer a new,
explicitly started session; it is not a continuation of the remote process.

### Port forwards

- A forward starts from a Pod, Service, Deployment or StatefulSet and resolves to
  a specific running Pod and target port. Record both the origin and the resolved
  Pod UID. Named ports need explicit resolution.
- Forward binds loopback only. By default the local port equals the remote port,
  or a free port when that is taken. A port the user chose is refused when busy,
  never replaced. Show the actual address and errors in place.
- At most eight forwards run at once. Recent keeps the last eight and survives
  a restart (`forwards.json` beside the settings); a saved entry starts only on
  its own connection, resolving the resource by name again.
- A forward tunnels to one Pod; it is not a load-balanced Service connection. Pod
  replacement ends the forward and says so. Starting again resolves a current
  Pod explicitly. [Kubernetes port forwarding](https://kubernetes.io/docs/tasks/access-application-cluster/port-forward-access-application-cluster/).

### Session lifecycle

- Sessions keep their original context and target while the user navigates.
  Changing cluster never retargets a log, exec or forward session.
- Stop releases listeners, streams and tasks. App quit stops all sessions.
- On macOS, the red window button hides the retained window and its tabs;
  reopening restores the same workspace. Cmd+W closes the active tab; closing
  the final tab returns to Overview, and Cmd+W on Overview with no tab hides the
  window. Cmd+Q quits and releases the engine.
- Closing a shell's tab ends it, even when it is the final tab. Window hide keeps it running.
- Sessions do not restart after relaunch. Remembering a recent target is not reconnecting it.

## 10. Mutations

Add an operation only after its identity, permission and stale-state behaviour
is tested.

Every mutation has an explicit target snapshot, proposed change and command ID.
Before confirmation, show the cluster, namespace, kind/name and effect.
Confirmation belongs to the operation, not to ordinary browsing.

| Operation | Required contract |
| --- | --- |
| YAML edit | Parse and validate locally, then server dry-run. Preserve unknown fields. Show diff and server validation errors without discarding edits. Save with an optimistic concurrency guard tied to the fetched version. On conflict, keep base/local/latest and require a refreshed diff; never force ownership or overwrite newer state. |
| Scale | Use the scale subresource where advertised; show current and desired replicas; guard against stale identity/version. |
| Restart | A narrow rollout-trigger patch on a supported workload; never bulk Pod deletion. OnDelete workloads are rejected with guidance. |
| Suspend/resume | Patch `spec.suspend` on Jobs and CronJobs. |
| Delete | Confirm the exact object; use UID and resource-version preconditions. Keep graceful defaults. Accepted is not completed; show finalizer/termination progress. |
| Create from YAML | One document. Show the resolved cluster/namespace/type; reject unsupported kinds or validation failures. Multi-document creation is a later, explicit partial-success workflow. |

The edit write method is a strict server dry-run of an ordinary PUT replacement,
then Apply of the same reviewed body with UID and `resourceVersion` rechecked
([ADR 0005](decisions/0005-daily-use-connections-and-edits.md)). Unguarded
read-then-write is not allowed. Server-side apply would need a separate
field-ownership design. Dry-run success does not guarantee the mutation succeeds.

Never retry a mutation automatically after an ambiguous network failure. First
reconcile using the command's target and expected state, and say when the outcome
is unknown. Distinguish submitted, accepted, observed and completed. Disable
commands that need a fresh object when the view is stale.

Secret values are hidden by default and fetched only on explicit reveal. A
masked view is never submitted as a resource. Secret values, YAML drafts and raw
object bodies never enter diagnostic logs. Secret editing is not required for
the first mutation release.

Request metadata-only responses for Secret browsing where supported. If a
fallback receives full objects, discard value fields before they enter the store,
and do not claim they never crossed the network. Bound raw response decoding,
collection bytes and field sizes as well as normalized rows. Oversized data
produces an explicit limit state.

## 11. Desktop behavior and persistence

Use native window controls and platform menus. Defaults are compact: about 13pt
UI text and 38pt rows, with system scaling. The
[UI design guide](contributing/UI_DESIGN.md) records the visual contract. Update it when UI behavior changes.

Appearance is separate from resource state ([ADR 0002](decisions/0002-presentation-and-appearance.md)):

- System, Light or Dark appearance; System follows the OS through native adaptive colours.
- Twelve themes, chosen separately for light and dark, with optional custom
  accent, background and foreground colours.
- Reduce Motion and Reduce Transparency preferences.
- Semantic tokens cover backgrounds, raised surfaces, separators, text,
  selected/hover states, accents and operational status. Themes never recolour
  failure, warning or healthy meanings.
- Appearance lives in Settings (sidebar or Cmd+,). Changes preserve scope,
  selection, inspector and sessions.

Namespace selection supports typing, filtered suggestions and multiple selection.

- Click opens the picker; typing filters. Focus alone does not open it.
- Enter commits one namespace; Space toggles several.
- Escape dismisses. Typing alone never changes scope.
- Empty selection means all namespaces. The field shows the first name and +N.
- A Namespace column appears whenever scope is not exactly one namespace.
- Long suggestion lists stay bounded and virtualized.
- Namespaced lists follow the current connection's selection across kind and tab
  switches. Selection is remembered per context. Unknown namespace-list access
  is not proof that a selected namespace is absent.

Keyboard behaviour:

- Cmd-K searches the current list; Cmd-F searches logs when focus is in the log
  view and the current list otherwise.
- Up/Down, PageUp/PageDown and Home/End select rows; Enter opens details.
- Opening details from the table keeps focus in the table, so arrows update the inspector.
- Shortcuts never intercept text editing. A focused terminal owns all keys.
- Escape dismisses the innermost transient control, or returns from the dock to
  the table without closing sessions.
- Inspector tabs and pane dividers work from the keyboard. Icon buttons have
  accessible names; status never relies on colour alone.

Settings persist in a versioned schema: appearance, themes and colours,
log display defaults, default shell, terminal text size, sidebar width and saved
connection references with per-context namespaces. Writes are atomic with
owner-only permissions, and a corrupt or future file is left intact with a
warning. Within a version-1 file each setting and each saved connection reads
on its own: one not understood takes its default or is left out, named in a
warning, and the first save that replaces it keeps the original as
`settings.backup.json`. Stores written before they carried a version
(`recent.json`, `helm.json`) read as version 1. A release build with no
settings imports the first build's `Application Support/Kithscope/settings.json`
once and leaves it in place; the development build never imports. Use platform
application-data paths. Never store kubeconfig credentials
or resource caches. A future app-managed credential must use the platform
credential store.

## 12. Packaging, compatibility and diagnostics

- First target: macOS arm64, proposed minimum macOS 14, subject to clean-machine
  tests. Intel macOS is a separate evaluated artifact.
- `native/scripts/package-tsx-macos` builds a local, ad-hoc signed development
  app with its own bundle ID. It is not notarized. `native/scripts/audit-package`
  checks the bundle, ZIP and notices without launching the app. For a release
  it also audits the signed manifest and whole-app update archive.
- Windows: evaluate x86_64 on supported Windows 11 first. Upstream's lower
  minimum does not set product support.
- Linux: evaluate x86_64 on GTK 4.14+, both Wayland and X11. Report runtime
  dependencies and packaged bytes honestly; a small executable that relies on
  large system libraries is not a small self-contained distribution.
- The first macOS releases used ad-hoc signatures. Starting with v0.1.2, the
  macOS release workflow requires Developer ID Application signing, Hardened
  Runtime and Apple notarization for both the app and installer.
  Ship license notices (`native/scripts/collect-release-notices.py`,
  `native/third-party/release-notices`) and a dependency inventory. Never bundle
  a compiler, dev server, Node, Chromium or cloud-provider CLIs.
- The macOS release app quietly checks GitHub once after the workspace starts.
  A signed newer release appears beside Settings. The user starts the download
  and, after verification of its signed size and SHA-256, explicitly restarts to
  install the whole app. Restart uses the normal shutdown path. The DMG
  bootstraps updating and serves as recovery for read-only installs or failures.
  See [macOS releases](../native/README.md#macos-releases).
- No telemetry or cloud crash upload by default. Local opt-in diagnostics exclude
  credentials, resource bodies and session output.
- At dependency freeze, record a Kubernetes server-version matrix covering the
  supported stable versions and selected managed clusters. Discovery determines
  feature availability.
- Development diagnostics record startup milestones, frame/interaction timings,
  watch count, queue depth, cache bytes, reconnect count and session counts.
  Aggregate records avoid sensitive labels and high-cardinality object names.

## 13. Acceptance and open decisions

Release acceptance combines the [performance gates](performance-plan.md), native
UI checks and the integration scenarios in [the implementation plan](implementation-plan.md).

| Decision | Proposed default | Evidence required |
| --- | --- | --- |
| Terminal conformance | NSH native terminal with the Rust worker model | Conformance and performance tests on a real cluster |
| Attention timing | Immediate active unready; 30-minute recovery history | Category wording validated on operational fixtures |
| Large collection ceiling | 50,000 compact rows with explicit resource budgets | Measured memory and response; no silent truncation |
| Supported OS/server matrix | macOS first; explicit versions at freeze | Clean installation and real integration results |
| App license and distribution channel | Decide before public release | Maintainer decision and dependency-license inventory |
