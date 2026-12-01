# macOS updater and installer size · 1 December 2026

Public baseline `46cfe71b6fd36b444859a184ba594d9472404e64` (PR #6). The macOS release app checks once after startup and shows one update button beside Settings. A verified download waits for the user's restart. The release workflow stages the DMG, whole-app archive, signed manifest and checksums in a draft for the maintainer to review. The first updater-capable release is reserved as v0.1.2.

## Signed update

- Disposable, ad-hoc-signed packages upgraded from 90.0.0 to 90.0.1 over a signed loopback feed. B started at the installed path, passed strict code-signature verification, retained the synthetic settings, and showed no update offer. The restart used the normal exit path with a dirty synthetic draft open.
- AppKit checks on the LG UltraGear verified the 28pt button beside Settings, with and without Open Terminal, and its fixed geometry in all three visible states. Return and Space worked. The available, live percentage and restart tooltips displayed the approved copy with keyboard focus. The progress tooltip stayed open as the percentage advanced. A held response drew the indeterminate ring until bytes arrived.
- The app kept running after verification. A single ranged retry resumed an interrupted transfer through work-tab switching and an AppKit hide/show. Repeated activation produced one transfer. The tampered archive left A signed and runnable.
- Current and older versions, wrong platform, unavailable feed (HTTP 503 and a closed loopback listener), missing and incorrect signatures, and signed manifests missing size or digest left the UI quiet. A read-only installation offered the release DMG.
- The first uninstrumented relaunch opened on the MacBook display. A repeat with a fixture-only placement shim verified both A and B on the external display. The standard app bundle and update archive audits used the ordinary package recipe.

## Installer size

Apple M5 Pro, macOS 26.7.3, pinned Rust and NSH. Each size is bytes (MiB). The last two rows use the same signed updater-enabled app. Bundle totals exclude local symbols and audit output.

| Build | Downloads as DMG | Update tarball | Installed files | Executable |
|---|---:|---:|---:|---:|
| Public main, default UDZO | 28,597,733 (27.27) | — | 57,726,764 (55.05) | 53,875,456 (51.38) |
| Updater, default UDZO | 29,024,868 (27.68) | 25,906,839 (24.71) | 58,581,224 (55.87) | 54,728,144 (52.19) |
| Final, UDZO level 9 | 27,123,884 (25.87) | 25,906,839 (24.71) | 58,581,224 (55.87) | 54,728,144 (52.19) |

The updater added 427,135 DMG bytes (1.49%), 854,460 installed bytes and 852,688 executable bytes. Level 9 removed 1,900,984 DMG bytes (6.55%). It is 1,473,849 bytes (5.15%) below public main and 1,820,015 bytes (6.29%) below the published v0.1.1 DMG. The audited DMG runs took 16.92 seconds at the default level and 18.84 seconds at level 9.

The executable was the largest installed file. The optimized HFS+ UDZO image verified and mounted, and the app copied from it matched the audited bundle, passed its signature check and launched with synthetic settings. The independent update archive audit verified the platform, version-specific URL, size and SHA-256, the manifest signature under the bootstrap key and the extracted arm64 app's inventory and signature. The staged checksums verified for all four release assets. The production graph retained SVG and the updater with 423 audited packages and their notices.

## Checks and remaining gates

- The locked workspace suite passed 995 tests. The final UI generation, targeted component test, Clippy, NSH preparation checks and release workflow lint passed. Workspace formatting reported pre-existing diffs in four source files outside this change.
- Dock reopen through the diagnostic harness, spoken VoiceOver, a clean macOS 14 install and Gatekeeper checks remain unverified. Production key provisioning, the live GitHub release workflow, Developer ID signing and notarization remain release gates.
