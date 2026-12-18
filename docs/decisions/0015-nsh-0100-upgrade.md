# ADR 0015. Evaluate NSH 0.10.0 on the updater-enabled branch

17 December 2026 · Local candidate pending review

Pin [NSH 0.10.0](https://github.com/longbridge/nsh/releases/tag/v0.10.0)
at `138a434c038b0d7604eb8eaf82719aeb882629b2` across the native app,
UI compiler and updater tooling. This follows [ADR 0014](0014-nsh-090-upgrade.md).
The upstream AppKit input, table update and launch changes warrant a paired
comparison on the same fixture. Keep the Rust and embedded TSX boundary.

Rebuild the workspace bytecode with QuickJS 0.15. Use the
[verified source and patch](../../native/dependencies/nsh-0.10/README.md)
for both Cargo workspaces. Preserve the release branch's signed archive checks,
bounded progress, log anchors, pooled cells and terminal guards. The terminal
clears committed text according to the runtime platform so simulated software
keyboards retain their editing context. Its fixed cell allocation accounts
for the bounded Unicode suffix.

Keep 0.9.0 available as a control while measuring the packaged app. Distribution
requires separate review of the results, signed update and desktop checks.
