# NSH 0.10.1 on the 0.1.4 release line

Pinned upstream b799cb02 and rebased Kithscope’s native patch. Dropped changes now upstream. Updated both lockfiles, packaging and license evidence. Diagnostic captures can target a secondary display without activating the app.

The clean preparation and re-verification matched all 4,353 source files. Preparation tests (13), notice tests (7), the 418-package notice audit, UI compilation, workspace all-target checks and a production feature-tree inspection passed. No compiler or testing dependency was in the app tree.

Initial macOS headless app run before the cluster work: 602 passed, 27 ignored and 3 failed. Serial reruns passed virtual paging, still failed namespace changes and switching from a draft to a page. The cluster implementation report records follow-up checks. No native rendering, IME, VoiceOver or cross-platform result is inferred from these tests.
