# Release audit follow-up, 27 November 2026

Findings 8–18 from the review of `7a6ed27` are addressed in source candidate `a7a7e9c`. The [earlier report](../release-blockers-2026-11-26/REPORT.md) covers blockers 1–7.

| Finding | Change and verification |
| --- | --- |
| 8. Credential-helper summary | Unknown helpers display only their basename. An actual Connections component test checks that synthetic positional arguments and option values stay out of the rendered text. |
| 9. No-echo terminal input | The macOS terminal clears its native editor and undo history after committed input and sends an empty baseline to the terminal. The old packaged editor retained all nine synthetic no-echo characters. The new editor held zero after typing, one during marked text and zero after commit. The fixture received the exact expected bytes once, including repeated characters. |
| 10. Abandoned Helm workspaces | A child process wrote a synthetic credential and exited without running destructors. The next cleanup removed its private directory and preserved the active session and a symlink. Startup cleanup uses owner checks and OS-released directory locks. |
| 11. Pod metrics | Lists, workload sums and inspectors preserve per-dimension availability. UID-less samples require a complete window after object creation. Sixteen component and projection tests covering live usage and history passed against loopback fixtures. |
| 12. Create review | ConfigMap and Secret drafts and admission responses use matching masks. A regression checks unchanged, added, removed and rewritten keys, hidden values, and preservation of the original submitted draft. |
| 13. Idle forward | The same loopback socket echoed data before and after 1.1 seconds of silence with the ordinary client's read deadline shortened to 0.5 seconds. The upgraded stream uses the streaming client. |
| 14. Forward retention | Twelve attempts with eight listeners occupied produced no ninth listener or retry row. Failed and replaced rows share a separate eight-entry cap, and eviction drops the retained origin. |
| 15. Package provenance | The source map includes the patch, base inventory and prepared-source manifest. The audit reconstructs the expected provenance. It rejected the previously accepted package whose inventory omitted these inputs. A second negative check changed the patch and recomputed its manifest, build inventory and packaged provenance. The audit rejected the mismatch with the named Git commit. |
| 16. First build | A fresh directory prepared and verified all 3,427 NSH files from the pinned local Git object. The documented SHA-512 matched the cached compiler tarball and its extracted executable reported TypeScript 7.0.2. |
| 17. README claims | The README describes inspection of remembered kubeconfigs on opening Connections and gives the recorded synthetic soak's initial, cycle-five, peak and final footprints. |
| 18. Release metadata | The build derives the runtime version from the resolved NSH package. The Helm description covers versions 3 and 4. The notices describe the first-party Apache-2.0 declaration. |

## Candidate verification

- The locked offline workspace suites passed in debug and release. Each passed 972 tests (587 app, 36 core, 349 Kubernetes), with 55 ignored by default. Six additional opt-in Helm process tests passed on owned synthetic APIs. The lifecycle and changed-render cases ran with both Helm 3.22.1 and Helm 4.3.0.
- The locked offline UI build and workspace Clippy with all targets and warnings treated as errors passed.
- The arm64 package audit verified 291 source inputs against the build, including the generated native description, 315 bundle files, 423 third-party packages and 737 notice documents. The 25,900,550-byte ZIP has SHA-256 `8bcae61af5665d06fa3d4f6d307b5c5133f6c5367152c9a9d3c3ac0e8c783f63`.

## Verification limits

The bootstrap used local caches. An internet download onto a clean machine was outside the offline scope. The memory figures are from the published soak, which was not repeated. Helm recovery applies to workspaces created by this version. Older prerelease directories have no ownership lease that identifies a running instance. All Kubernetes and credential data used here was synthetic.
