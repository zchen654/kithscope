# Cluster library and cloud connections

Local candidate `2511037` implements the v6 library, switcher, settings and cluster-wide resource catalogue on 0.1.4 with [NSH 0.10.1](../nsh-0101-2026-12-23/REPORT.md). Rust owns [provider commands, browser sign-in and credential renewal](../../../docs/decisions/0017-cloud-connections.md).

- The approved Singapore TKE cluster passed read-only Rust client checks with a temporary root `tccli` profile and separately with a certificate kubeconfig and no CLI on PATH. Both returned the expected identity, Kubernetes version and namespace list over TLS. Removed temporary profiles and files.
- Fixed namespace selection, draft navigation and Escape affecting covered logs. TypeScript and offline verification passed. The workspace passed 1,014 tests with 55 ignored by default. All four selected loopback tests passed separately, as did Clippy, production features and notices.
- Both Apple Silicon packages passed signature, source and archive checks covering 319 files and 418 dependencies each. The preview uses separate preferences. Both are ad hoc signed, unpublished and lack an update feed.
- Synthetic native checks on the secondary display covered the library, Overview, nine-context switcher, settings, disconnect and cluster-wide filtering. An earlier build covered mock EKS, dark mode and compact layout.

CAM was deferred. Other providers and browser grants lack live checks. The Mac locked before a further TKE walkthrough and empty-state capture. Empty state passed headlessly. IME, VoiceOver, Linux and Windows remain unverified.
