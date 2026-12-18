# ADR 0013: Pin NSH 0.7.0

Date: 25 November 2026

Status: superseded by [ADR 0014](0014-nsh-090-upgrade.md).

Move the pin from 0.5.1 to the official 0.7.0 release, commit
`3f8ecd8b3c55ad6274c6babbf7ee55c4cd4ae359`. The prepared tree, its record
and its preparer move from `nsh-0.5` to `nsh-0.7`
(`.tools/nsh-0.7/`, `native/dependencies/nsh-0.7/`,
`native/scripts/prepare-nsh-0.7`). All NSH crates use this single patched workspace.
The preparer verifies its contents offline against the committed inventory. After a
framework upgrade, regenerate the TSX declarations and bytecode, commit both
Cargo lockfiles and verify the production dependency graph and app package.

Why: 0.6 fixes a disposed memo overwriting another node, cancels composite
animations, batches macOS redraws and adds plot motion and accessibility
values (the usage charts use both). 0.7.0 adds faster first-frame layout
(Taffy 0.16), linear-time mounting of many children and tooltips, cached
macOS canvas text, resizes without stale content and live regions.

The Kithscope compatibility patch shrinks from fifteen files to thirteen:
- Upstream now drops a paced view whose parent went (`core/pace.rs`) and
  invalidates a controlled DataTable selection (`data_table/controller.rs`);
  those hunks are gone. The regression test for the first stays in the patch.
- Upstream rewrote the terminal's hidden input (`SinkText`: compositions
  private until they end, the input on the cursor's cell). Kithscope keeps
  upstream's design and adds only what it lacks: the `active` prop and its
  input guards, `maxCols`/`maxRows`, `blur()`, `FocusChange`, the zero-size
  resize guard, raw key repeat, and emptying the hidden input past 1 KiB
  between compositions (upstream never empties it). Upstream's 0.7 one-column
  wide-glyph fix is superseded by the patch's replacement cell.

Breaking changes that touch Kithscope:
- SVG became an optional default feature of `nsh-platform-macos` in 0.6
  (0.5.1 always enabled it). Kithscope turns default features off, so the
  release build drew every icon blank while tests, whose `nsh-testing`
  enables SVG, still saw them. Kithscope now asks for `svg`, and
  `package-tsx-macos` refuses a release graph whose `nsh-core` lacks it.
- The runner's window options (`AppOptions` title and size) now belong to
  the hidden app host. The shown window takes its title and size from the
  bundle's main-window options (`tsx.rs`, as `ui/nsh.json` `"window"`). The
  packaged-capture tool prefers a shown window over the host.
- An app that declares capabilities must grant `application` for its menu
  bar, quitting and window commands. Without it NSH silently denied ⌘W's hide
  and the app menu, which two tests caught. `tsx.rs` and `ui/nsh.json` grant
  it; `homeDir` stays off (Rust owns the filesystem).
- Windows have independent lifetimes, and a Dock reopen no longer shows the
  main window: the app's `reopen` listener does. Kithscope keeps its engine
  alive on close (`keep_alive_on_close`), and the workspace focuses its
  window on `reopen`, so a window ⌘W hid comes back from the Dock.
- Clipboard writes answer whether the system took them; Kithscope's copies
  drop the answer, as before.
- A Rust root has no implicit window. Kithscope's root is TSX, which keeps
  one; the Rust test harnesses on a macOS environment render in a declared
  `main` window (`test_window.rs`), and the TSX root's key bindings belong to
  that window. Test drags take `DragOptions`.
- A pointer press no longer moves keyboard focus on macOS. The Pod shell
  already focuses its input on press, and macOS releases a field a hidden
  layer holds; one test now leaves the log search with Tab before covering
  it (the harness does not model that release). The other keyboard paths
  need the native check.

Found after the upgrade: upstream hosts a lifted input pad (an input under
a scaled or translated view) above its transformed ancestor and holds that
anchor strongly. The only release is the input's drop, which the anchor's
own subtree keeps from running. Every closed log session (its search field
rides the dock's slide) kept about 100 views and 1.7 MiB. The patch now
holds the anchor weakly (sixteen files, with the native regression check);
a 12-session soak stays flat.

The other breaking changes (`Speech`, RichEditor, Android, packaging,
`clickCount`, `captureKeys`) touch no Kithscope code. `nsh-engine` still
depends on `nsh-updater` unconditionally (now with zstd); the `updater`
feature stays off.

The preparer gained one fix: its stage under `.tools/` sits inside this
repository's Git work tree, where `git apply` resolves the patch's paths
against the repository root and skips them silently. It now stops Git's
repository discovery at the stage.

Upstream release notes and the diff are migration inputs, not native
acceptance evidence. Native terminal input, IME, focus and VoiceOver on the
new release need real-platform checks; open gaps stay in the
[implementation plan](../implementation-plan.md).

Sources: [official release](https://github.com/longbridge/nsh/releases/tag/v0.7.0),
[pinned source](https://github.com/longbridge/nsh/tree/3f8ecd8b3c55ad6274c6babbf7ee55c4cd4ae359),
[dependency provenance at baseline](https://github.com/zchen654/kithscope/tree/b8d65f9/native/dependencies/nsh-0.7).
