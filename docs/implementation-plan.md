# Kithscope implementation plan

Build against [the technical specification](technical-specification.md) and the
[performance plan](performance-plan.md). Each milestone ends with a runnable
native artifact and a short `native/reports/<name>-<date>/REPORT.md`.

## Milestone status

| Milestone | Status |
|---|---|
| M0. Framework and dependency budget | Replaced by NSH TSX ([ADR 0006](decisions/0006-native-tsx-workspace.md)) on pinned NSH 0.10.1 ([ADR 0016](decisions/0016-nsh-0101-upgrade.md)). Native frame timing, IME and VoiceOver gates open |
| M1. Resource domain and fixture slice | Done |
| M2. Real Kubernetes inspection alpha | Done |
| M3. Daily operations beta | Done: the app's shell, forward and replaced-Pod journeys pass on kind |
| M4. Routine changes and macOS release | Partial: edits, operations and the Kubernetes 1.35–1.37 matrix done; release work open |
| M5. Linux and Windows | Desktop startup wired; native builds and window checks pending |

Backend capabilities and their UI status are tracked in `native/frontend-coverage.json`.

## Current state

The macOS app covers:

- explicit saved connections and namespace scope;
- Pods and Deployments with dedicated views, and every discovered resource type
  through one generic workflow;
- inspection, Events, relationships, schema and YAML/JSON documents;
- current CPU and memory usage where the metrics API answers: the Overview,
  Pods, workloads summed by selector, and Nodes against allocatable; usage
  history (1h/6h/24h) in inspectors from a Prometheus found per connection;
- Overview: Nodes, Pods, Deployments and Needs attention at one height, Recent
  warnings (the last hour's Warning events) and Pods per namespace;
- current and previous logs in the dock and in one Logs tab per source (up to
  four sessions): a container, or a workload's Pods (up to 8) with a Sources
  menu; Resume continues a stopped, ended or failed live session in place, and
  a present container's live stream restarts after it exits;
- Pod shells and Attach to a running container in a resizable bottom pane with
  retained work tabs;
- port forwards from Pod, Deployment, Service and StatefulSet inspectors and
  resource tabs, and a Forwards page whose Recent survives a restart;
- a startup cluster library with favorites, local search and connection details,
  a connected switcher and scope filters in the resource catalogue,
- explicit kubeconfig imports, credential plugin (`exec`) sign-in, seven reviewed
  provider CLI paths and experimental browser paths with the prerequisites
  in [ADR 0017](decisions/0017-cloud-connections.md),
- guarded YAML edits with server dry-run review;
- Go to (⌘P): recent resources per connection, kinds by name or short name,
  and actions;
- New resource (⌘N): create from a YAML template with a server dry-run review;
- Open Terminal (⌃`): the user's terminal on a file connection's context and
  namespace through a per-terminal KUBECONFIG;
- Helm releases: list, inspect (overview, values, history, manifest), install
  and upgrade (repository search, OCI or local chart, values, dry-run review),
  roll back and uninstall through the user's approved Helm 3 or 4; repositories
  persist; OCI registry sign-in and sign-out for chart pulls;
- reviewed Scale, Restart, Suspend/resume, Delete, Roll back, Run now,
  Cordon/Uncordon and Node drain;
- Argo CD and Flux: status, Sync or Reconciliation overview with managed
  resources, reviewed Sync, Refresh, Reconcile and Suspend/Resume;
- one cluster at a time: the sidebar's connection card switches the browsing
  connection; lists, Overview and actions never span clusters.

## Remaining work

### M3. Daily operations beta

Sessions keep their original context while navigation changes.

**Exit:**

- real shell input and resize work against a real cluster;
- forwards bind loopback and stop cleanly;
- a deleted or replaced Pod cannot silently inherit a session;
- missing metrics do not break browsing;
- four busy log streams do not make resource navigation unresponsive.

Status: done. Shell TTY input and resize, loopback forwards, same-name
replacement and multi-source busy logs (8 streams, shared permits) pass on the
kind cluster through the backend. The shipped TSX app's own journeys pass on
kind in a run namespace (`owned_run_app_shell_forward_and_replaced_pod`): typed
input reaches bash in the Pod and expanding the pane resizes its TTY; a Service
forward serves HTTP on loopback only and releases its port when stopped; when a
reviewed Delete replaces a StatefulSet Pod under the same name, its forward
stops, its shell ends, Retry refuses the new UID and only an explicit new shell
reaches the replacement.
These are headless component runs, not native rendering. The log toolbar aggregates 2–8 containers of one
Pod, and workload logs aggregate up to 8 Pods. With four busy aggregated
streams (about 1,000 lines a second each) navigation reaches every destination
(`busy_logs_tests`). In the packaged app, sidebar clicks answer in 94 ms median
and 193 ms at most, measured in process. Under
Instruments, scrolling 10,000 Pods stays within one 120 Hz refresh with no
hangs. Four busy streams left frames up to 42 ms late because the hidden log
reader wrapped its page at 1 pt; after the fix, 8 hitches instead of 93, none
more than one refresh late.

### M4. Routine changes and complete macOS release

- Accessibility on a real Mac (VoiceOver speech, a physical input method).
  Appearance QA across all surfaces, light and dark, is done, and
  so is preferences migration.
- Clean-install verification of the initial ad-hoc signed macOS package.
- A recorded Kubernetes compatibility matrix: Kubernetes 1.35–1.37 (the
  supported minors) on kind and ACK read-only are recorded;
  other managed clouds remain.

An embedded local (non-Pod) terminal and multiple windows are follow-ups unless
explicitly promoted; Open Terminal uses the user's own terminal app.

**Exit:** the user can inspect, review a change, apply it and observe the result
without stale-target or lost-edit failures. A signed clean-machine install and
the full correctness/performance matrix pass.

### M5. Linux and Windows

The shared core has Linux runtime and Windows compile/link evidence. Desktop
startup selects the pinned GTK or Win32 host for the embedded TSX workspace.
Run the [experimental source build](../native/README.md#experimental-desktop-source-builds)
from a clean checkout and check a visible fixture window on each target:

- Linux GTK on Wayland and X11;
- supported Windows versions.

Platform code stays limited to window/menu/file-dialog integration, credential
storage, terminal/PTY differences and packaging. Measure library and runtime
distribution sizes honestly.

**Exit:** the same investigation, session and mutation tests pass on each
advertised OS. Cross-compilation alone does not establish support.

### Open verification gaps

- Frame timing on an M1-class reference; input-to-frame timing end to end;
  page changes still take up to 23 ms of main-thread work (NSH and AppKit
  building the page) and search 14 ms, over one 120 Hz frame.
- Memory: the 30-cycle fixture soak is flat after warm-up (67 → 71 MiB
  footprint) since the NSH patch frees lifted input pads; longer soaks and
  real clusters remain.
- Spoken VoiceOver and a physical input method.
- Real managed-cloud clusters and Windows runtime.
- Developer ID signing and Apple notarization for a later macOS release.

## Integration acceptance scenarios

| ID | Scenario | Required result |
| --- | --- | --- |
| A01 | Switch cluster/namespace while initial list or detail request is pending | Only the active generation can change the view |
| A02 | Delete and recreate a pod with the same name | New UID does not inherit selection, mutation confirmation or exec/forward target |
| A03 | Lose watch continuity, then expire resource version | Rebuild a complete set; delete absent rows; keep old data visibly stale until ready |
| A04 | List permitted but watch denied; namespace enumeration denied | Explicit degraded/retry behavior; manual namespace scope still usable where allowed |
| A05 | Token expiry or helper missing/interactive | One clear auth flow; UI remains responsive; no credential logging |
| A06 | Healthy restarted pod, normal Pending, unschedulable pod, failed init, unready readiness gate, completed Job | Attention policy matches evidence and displayed count |
| A07 | Multi-container pod and unavailable previous logs | Explicit container/instance target and factual unavailable state |
| A08 | High-volume, oversized or malformed output | Bounded memory; visible truncation/overflow; no clipboard/command side effects |
| A09 | Navigate to another cluster during logs/exec/forward | Original sessions stay pinned and labelled; no silent retarget |
| A10 | Stop sessions, close windows, quit and relaunch | Correct lifecycle; no leaked listener/task; no automatic reconnection on relaunch |
| A11 | Metrics missing, stale, partially authorized or delayed | Unknown is not zero; table remains usable |
| A12 | Server object changes while YAML is edited | Preserve draft; conflict shown with fresh comparison; no silent overwrite |
| A13 | Mutation accepted but response lost | Reconcile or report unknown outcome; do not blindly repeat destructive work |
| A14 | API rate limits, large collection, partial paginated load | Backoff and honest completeness state; no “all resources” claim for a subset |
| A15 | Details open/close/resize during live updates | Table column widths and scroll anchor remain stable |
| A16 | Keyboard/IME/screen-reader interaction | Focus returns correctly; shortcuts do not steal input; status remains understandable without color |

Tests target these invariants, not implementation details. Use each kind where it fits:

- pure domain tests;
- fake-server protocol tests (`native/test-api`);
- disposable-cluster integration tests (`native/test-cluster`);
- native interaction checks on the real platform.

## Repository layout

```text
kithscope/
  README.md, CONTRIBUTING.md, AGENTS.md
  docs/                        specification, plans, decisions
    contributing/UI_DESIGN.md   visual and interaction contract
  native/
    Cargo.toml, Cargo.lock, rust-toolchain.toml
    README.md, PRODUCT.md        build guide and product context
    frontend-coverage.json       backend capabilities and their UI status
    crates/kithscope-core/          platform-free domain, attention, log sessions
    crates/kithscope-kube/          Kubernetes backend: auth, discovery, list/watch,
                                 operations, sessions, Helm, metrics
    crates/kithscope-app/           app, workers, native components, TSX bridge, tests
    ui/                          TSX workspace and compiled Workspace.qbc
    dependencies/nsh-0.10/        pinned NSH inventory and compatibility patch
    third-party/                 release notices
    scripts/                     cargo-local, build-ui, prepare-nsh-0.10,
                                 package-tsx-macos, audit-package, verify-offline,
                                 kithscope-test-cluster, collect-release-notices.py,
                                 sample-native-resources
    tools/                       ui-build, ui-compiler, packaged-capture, visual-review
    test-api/                    synthetic loopback API fixtures
    test-cluster/                owned disposable cluster harness
    non-ui-lab/                  non-UI provider lab harness
    reports/                     one REPORT.md per milestone
    artifacts/                   ignored run output and local packages
```

Use feature-specific modules instead of one generic object model that erases
Kubernetes semantics.

## Rules for implementation agents

- Read the specification, the [UI design guide](contributing/UI_DESIGN.md) and current workspace changes before coding.
- State which milestone is being delivered.
- Pin dependencies and keep feature changes visible in review. A framework
  upgrade reruns its affected native tests and size measurements.
- Keep sample and live modes explicit. Never connect to a real cluster because a
  kubeconfig happens to exist.
- Do not implement AI functionality, account infrastructure or a required cloud service.
- Each milestone report lists what changed, what was checked with results, and
  what remains unverified.
- If the work changes a product decision or acceptance budget, update the
  specification with the rationale.
