# Final release findings, 27 November 2026

The four findings against `d5be5a6` are addressed in the Rust backend, the native inspector and the shipped TSX bundle.

| Finding | Change and synthetic regression |
| --- | --- |
| Helm rollback and uninstall | Both actions show a live-to-admitted diff, recheck chart members before starting Helm and bind writes to reviewed UIDs and resource versions. Revision Secret writes carry identity preconditions as Helm updates its history. The process fixture replaces a ConfigMap after each review and checks that it survives unchanged. A backend test also inspects the preconditions on the actual update and delete request bodies. |
| Helm Manifest | The inspector masks Secret fields and removes last-applied annotations before displaying a manifest. The mounted Helm page checks a release with a Service and a Secret containing literal, encoded and annotated fixture values. Additional cases cover nested resource lists and malformed YAML. |
| Helm Values | A bounded YAML parser masks an entire mapping or sequence under a sensitive key. A parse failure keeps values hidden. The mounted Values tab checks nested credentials and token lists with reveal off and verifies that explicit reveal still works. |
| Generic resource edit | The editor compares the original object with the server's admitted PUT result. The exact submitted request remains available. A synthetic admission rule adds a field to a Widget. The component test sees it during review and verifies that Apply sends the original request once. |

Rollback and uninstall refuse a matching lifecycle hook before any persisted write. Such hooks can delete and recreate an object under one name, which requires a separate review of the newly created identity. Hooks for other events do not block these actions.

## Verification

- `native/scripts/cargo-local test --workspace --release --locked --offline` passed 975 tests (587 app, 36 core, 352 Kubernetes). The default selection ignored 55.
- Six additional opt-in Helm tests passed against owned synthetic APIs. Helm 3.22.1 kept history and Helm 4.3.0 purged it. Both completed rollback and uninstall after fresh review and refused the stale reviews.
- The pinned offline UI build regenerated the native declarations and TSX bytecode. Workspace Clippy passed for all targets with warnings treated as errors.

Verification used synthetic data and headless UI components. No real cluster, user kubeconfig, packaged-app run or new distribution package was used.
