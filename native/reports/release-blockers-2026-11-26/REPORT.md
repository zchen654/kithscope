# Release blocker fixes, 26 November 2026

The seven blockers from the review of `7a6ed27` have synthetic regressions.

| Fix | What the regression checks |
| --- | --- |
| Custom resource edits | Editing a label preserves stored status on the main endpoint. Discovery of a status subresource changes which fields the editor submits. |
| Connect ordering | Completing two inspections in reverse order leaves the newer connection selected. A completion after Disconnect leaves it disconnected. |
| Helm preview isolation | The preview proxy refuses a mutation with or without a dry-run query before it reaches the credential-bearing client. Rust performs the admission requests. |
| Helm install and upgrade | A ClusterRole change appears in the diff, a substituted permission is refused, and a changed Secret value is marked and masked. A chart with random output fails Apply before the first persisted write. |
| Approved executable identity | Replacing a helper at its original path after verification leaves the launched bytes equal to the approved copy. A later launch requires approval of the replacement. Credential plugins, provider sign-in and Helm share the staging path. |
| Session identity | Two accepted connections to the same Pod UID and port open independent forwards. Workload logs stay separate across connections and reconnects. |
| External terminal identity | Rewriting the source kubeconfig leaves the open terminal's endpoint and CA pinned. Removing its overlay or whole session directory selects a disabled loopback target. Credential entries stay in the source file. |

## Verification

- Locked offline release tests passed for the app (583), core (36) and Kubernetes backend (346). The default test selection skips 55 tests.
- Six opt-in Helm 3.22.1 process tests also passed against synthetic fixtures. They include a deterministic install and upgrade, retry handling and a changed render that leaves release storage empty.
- Regenerated the NSH declarations and TSX bytecode with the pinned tools. The Helm page's 12 component tests passed.
- The optimized macOS app built. Formatting and Clippy passed for the changed crates and their tests. The production dependency tree excludes NSH testing, the UI compiler and packaged capture.

## Helm 4 follow-up, 27 November 2026

On the in-memory API, Helm 4.3.0 could read, roll back and uninstall a release from Helm 3.22.1. It rejected a changed render before persisting anything. Its own deterministic install failed after the pending release Secret was created. Helm 4 used a server-side apply patch for a new ConfigMap, while the review had authorized a conditional create.

Kithscope now requests client-side create/update semantics for Helm 4 installs and upgrades during both preview and submission. Kubernetes still performs admission dry-runs and the proxy still enforces the reviewed content and identity. The same Helm 4 fixture completed install, upgrade, rollback and uninstall after the change. The opt-in regression suite accepts a second executable with its explicitly supplied checksum and runs both the lifecycle and changed-render cases against it.

At `11bd286`, the locked offline workspace suite passed 965 tests. All six opt-in Helm tests passed with the second binary enabled. The arm64 package passed `audit-package` against that commit, with 288 source inputs, 315 bundle files and 423 third-party packages. The ZIP SHA-256 is `bb54f81e5f3df521ca4f48f8ccae6adade0e6454d6023d6b9f2124e2017bfcbb`.

## Coverage limits

The process tests use synthetic Kubernetes APIs. The repository and registry fixtures were exercised with Helm 3.22.1. Real credential providers, live clusters and the packaged native UI were not exercised. Helm install and upgrade require a reviewed pending release before chart writes. Charts requiring earlier writes, such as first-time CRD installation, can be refused. If a later admission or resource-version check fails after a write, inspect the release before preparing another review.
