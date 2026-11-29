# Credential approval and Helm release review, 27 November 2026

The audit of `63f1dc6` found three release blockers.

| Finding | Fix and regression |
| --- | --- |
| A changed cluster transport could reuse an exec approval. | The approval sheet identifies the API server. The fingerprint covers the selected context, server, TLS settings, CA contents and effective proxy. The connection uses the reviewed transport snapshot. Synthetic cases change each setting, replace a CA at the same path or remove the exec stanza and check that the helper never runs. |
| Helm could accept a foreign chart member before pinning its UID. | Review requires each existing target to carry Helm's managed-by label and the selected release's name and namespace annotations. Rollback and uninstall fixtures exercise foreign and missing ownership before review, and a replacement UID after review. |
| Opening Upgrade displayed the release's saved credentials. | Upgrade starts with sensitive fields masked. The original values stay in Rust. Editing an unrelated field preserves hidden mappings and sequences when Helm receives the result. The mounted upgrade page covers reveal, hide, edit and submission. A separate test rejects moved or changed placeholders and hides malformed YAML. |

A read-only discovery check confirmed the Kubernetes core and apps API groups. All regression checks used synthetic data.

## Verification

- `native/scripts/cargo-local test --workspace --release --locked --offline` passed 977 tests (588 app, 36 core, 353 Kubernetes). The default selection ignored 55 tests.
- One of the opt-in tests also passed with both Helm 3.22.1 and Helm 4.3.0 against an in-memory Kubernetes API. Both rejected a foreign owner before review and preserved the object's data and the release's two revisions. With the original ownership restored, the lifecycle completed after a fresh review.
- The pinned offline UI tools regenerated the native declarations and TSX bytecode. Workspace Clippy passed for all targets with warnings treated as errors.

The UI checks used mounted headless components. This pass did not exercise the packaged macOS app or run a Helm operation against the live cluster.
