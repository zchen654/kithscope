# NSH 0.10.1 on the 0.1.4 release line

Pinned upstream b799cb02 and rebased Kithscope’s native patch. Dropped changes now upstream. Updated both lockfiles, packaging and license evidence. Diagnostic captures can target a secondary display without activating the app.

The clean preparation and re-verification matched all 4,353 source files. Preparation tests (13), notice tests (7), the 418-package notice audit, UI compilation, workspace all-target checks and a production feature-tree inspection passed. No compiler or testing dependency was in the app tree.

The first macOS headless app run passed 602 tests, skipped 27 and failed three. A serial retry passed virtual paging. After fixing namespace selection and draft navigation, all three passed in the [cluster candidate’s full run](../cluster-connections-2026-12-23/REPORT.md) with 610 app tests passing and 27 skipped. No native rendering, IME, VoiceOver or cross-platform result is inferred from these tests.
