# NSH 0.10.0 workspace dependency

The pin is the official `v0.10.0` tag, commit
`138a434c038b0d7604eb8eaf82719aeb882629b2` (16 December 2026, from 0.9.0). The
prepared production tree is `.tools/nsh-0.10/nsh/`. [ADR 0015](../../../docs/decisions/0015-nsh-0100-upgrade.md) describes the pin and patch process.

## The compatibility patch

`nsh-compat.patch` changes twenty files. Each prepared copy starts with the
modification notice recorded in `manifest.json`.

- **QuickJS component events** (`nsh-js/src/components.rs`). Keep exceptions from
  property getters and event handlers pending until the host reports and frees them.
  Taking the exception twice leaked the first reference and could abort shutdown
  if a port-forward update was interrupted. A regression test exercises both paths.
- **Tables and fields** (`data_table/view.rs`, `resizable/resize_handle.rs`,
  `element/renderer.rs`, `nsh-macros`, `platform-macos/access.rs`): opt-in
  reactive table-cell renderers (`Renderer::RustReactive`), native field
  accessibility labels, sort buttons named by their
  column's title, and pointer-only column resize handles hidden from assistive
  technologies (they are already out of the Tab order). The table's one Tab
  stop (its hit layer) is named from the table's `accessibilityLabel`
  ("Pods rows"), so VoiceOver never lands on an unnamed button.
- **Read-only Editor** (`editor/{mod,view,display,controller,buffer}.rs`):
  optional non-document annotation rows and measured hanging indents preserve
  source offsets and clipboard text. The reader observes committed scroll
  geometry to restore its logical anchor and opts out of undo history for log pages.
- **Terminal** (`term/mod.rs`, `term/vt.rs`): over upstream's hidden input
  (`SinkText`: a composition stays private until it ends; the input sits on
  the cursor's cell), Kithscope adds:
  - `active` (default true): an inactive terminal releases its native input,
    leaves the focus and accessibility order and rejects input, paste and
    emulator replies; output stays selectable. A late composition while
    inactive becomes the baseline and is never sent.
  - `maxCols`/`maxRows`, and a resize only while active from a real frame: a
    hidden tab's zero-size layout never shrinks the remote grid.
  - `blur()` on the ref and `FocusChange` reporting native input ownership.
  - On macOS the hidden editor clears its text and undo history after each
    committed edit. The terminal then resets its sent-text baseline. Marked text
    stays in the editor until the composition ends.
  - The VT model keeps at most eight combining scalars per fixed-size cell
    (`VtEmulator::cell_size_bytes()` for worker budgets); a wide glyph on a
    one-column screen takes one replacement cell; mode 1049 saves and
    restores its cursor.
- **Key repeats** (`ops.rs`, `mount.rs`, `element/host.rs`, `core/mod.rs`,
  `platform-macos/text_input.rs`): an opt-in `rawKeyRepeat` on native inputs.
  Only native repeat events with no Command, Control or Option modifier and no
  marked text use it; first presses and composition stay with AppKit.
- **Whole-app updates** (`runtime/updater.rs`): macOS rejects an update offer
  without a signed archive size and SHA-256. Transfer progress retains only the
  latest sample while the native engine is busy.
- **Regression test** (`core/tests.rs`): a paced view whose parent was released,
  or that was detached itself, is dropped rather than looked up. Upstream fixed
  the engine in 0.6; the test stays to hold it.

## Preparing and upgrading

`manifest.json` and `base-inventory.json` bind all 4,208 upstream files,
modes and bytes, the twenty patched files and the prepared tree. The
preparer never downloads, repairs or overwrites a changed destination, and
every NSH package resolves from this one prepared workspace. Git archive entry
modes are checked on every host. On POSIX the verifier also checks the installed
execute bits. Windows checks the installed bytes and rejects reparse points.
The provenance records the preparer itself. When upgrading an existing checkout
from an older preparer, move the old verified `.tools/nsh-0.10/nsh` aside and
prepare again from the pinned source.

Rebase the patch in a scratch clone (cherry-pick it from the previous release
onto the new tag), never in the prepared tree, then:

```sh
git clone --depth 1 --branch v0.10.0 https://github.com/longbridge/nsh "$scratch/nsh"   # the one network step
python3 native/scripts/prepare-nsh-0.10 --record --source "$scratch/nsh" \
  --candidate "..." --notice-file "$scratch/notice.txt"
python3 native/scripts/prepare-nsh-0.10 --source "$scratch/nsh"
python3 native/scripts/prepare-nsh-0.10 --verify
python3 native/dependencies/nsh-0.10/test_prepare.py
```

The source must be a full checkout at the release (a partial clone cannot
supply its blobs). An existing `.tools/nsh-0.10/nsh` from another pin is never
overwritten; move it aside first. The crate declarations still name the Git
source, so Cargo's Git cache needs the pinned commit even though every crate
is patched: `git -C "$CARGO_HOME/git/db/nsh-*" fetch "$scratch/nsh" <commit>`.

Production enables `nsh-engine/js-core`, `nsh-base/editor`, `highlight`,
`plot` and the bounded Rust `term` feature. Compiler and test tooling stay in
their own dependency scopes. A new release does not establish native
performance, physical IME or spoken VoiceOver acceptance by itself.
