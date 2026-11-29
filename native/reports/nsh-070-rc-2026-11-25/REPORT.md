# NSH 0.7.0 release candidate — 2026-11-25

## Changed

- NSH pinned at v0.7.0 (`3f8ecd8`, [ADR 0013](../../../docs/decisions/0013-nsh-070-upgrade.md)),
  from 0.5.1. Prepared tree, record and preparer are `nsh-0.7`; the patch is
  16 files (two fixes now upstream; the terminal input rebuilt on upstream's
  `SinkText`). The preparer stops Git discovery at its stage.
- SVG restored: 0.6 made it an optional default feature and Kithscope's
  `default-features = false` dropped it, so every icon drew blank (tab ×,
  field icons, cards, toolbars). `kithscope-app` asks for `svg`;
  `package-tsx-macos` refuses a release graph without `nsh-core/svg`.
- Window model v2: `application` capability granted (⌘W hide, menus); the
  workspace focuses its window on a Dock `reopen`; the shown window gets its
  title (`Kithscope`) and launch size from the bundle, not the hidden host.
- API moves: clipboard answers dropped explicitly; test drags take
  `DragOptions`; Rust test roots on macOS render in a declared window
  (`test_window.rs`); one picker test waits out its restore grace; one log test
  leaves the search field with Tab (a press no longer moves focus).
- Usage charts: VoiceOver value and NSH plot motion (Reduce Motion off-switch).
- A table's one Tab stop (DataTable's hit layer) is named "<table> rows" in
  the NSH patch; it was an unnamed content-sized button on every list.
- Log-session leak fixed in the NSH patch: a lifted input pad's host held its
  anchor strongly, and the log search field rides the dock's slide, so every
  closed session kept its whole workspace (about 100 views, 1.7 MiB). The
  host now holds the anchor weakly; a native NSH check
  (`NSH_DELETED_SCALED_INPUT_CHECK_ONLY`) fails before and passes after.
  packaged-capture gained `roots FILE` to find detached view roots.
- A live Pods or Deployments row showed Status from one watch event beside
  Ready from the next; both now come from the same event
  ([report](../pods-status-ready-2026-11-26/REPORT.md)).
- Tooling: `taffy@0.16.0` notice supplement (same LICENSE bytes);
  packaged-capture prefers a shown window and lists windows (`windows`);
  new `tab-motion.py` records the tab strip on screen.

## Checked

- fmt clean; clippy `-D warnings` clean; tests pass (kithscope-app 579,
  kithscope-kube 341, ui-build 36; 27 ignored each); `test_prepare.py` (12)
  and `prepare-nsh-0.7 --verify` pass; TSX type check and bytecode build.
- Release package builds with no notice gaps; `audit-package` passes for
  commit `d877509` (with the leak and Status fixes; 315 bundle files, 423 third-party packages).
- Fixture battery on the diagnostic package (loopback fixture only):
  - Composited route, light and dark: 0 failed steps; icons, tab ×, namespace
    folder and search glyph present.
  - Sweep, light and dark (in process): no failed steps; light shows no
    flashes; AX audit: no unnamed controls, no duplicate button names.
  - Sign-in route (EKS and ACK fakes, expired certificates): 0 failed steps.
  - Tab motion: the selected pill travels in about 170 ms; × fades out and in.
  - Pod shell typing: 40/40 keys rendered, median 12.1 ms, max 19.2 ms
    (in-process drawing time, not frame timing).
  - Memory soak after the leak fix, 30 full cycles: footprint 45 → 67 MiB by
    cycle 5, 71 MiB at cycle 30 (peak 74; before the fix 74 → 109); RSS
    +0.8 MiB after warm-up. Logs alone, 12 cycles: 57 → 57 MiB after warm-up.

## Not verified

- In the 30-cycle soak, 14 late steps did not find their element (sidebar
  kinds, Helm's install sheet), so those parts ran fewer times.
- Dark sweep, twice: revisiting Pods, the sidebar count patch brightens for
  30–50 ms after the click: the controls' `active:opacity-80` press feedback
  (light shows the same bump under the threshold), not data.
- Native checks on 0.7.0 with a person at the Mac: IME composition and key
  repeat in the Pod shell, spoken VoiceOver values, ⌘W hide and Dock reopen,
  and whether the tab strip motion now looks right.
- This round used synthetic fixtures.
- `packaged-capture` has two pre-existing clippy `type_complexity` warnings.
