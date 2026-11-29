# Desktop source startup

Kithscope selects the NSH 0.7.0 AppKit, GTK 4 or Win32 host at compile time.
All three load the committed QuickJS workspace and the same Rust registries.
GTK and Win32 keep the system title bar and close the final window.
The AppKit accessibility rotor, external terminal action and Dock reopen
behavior remain specific to macOS.

## Verification on Apple silicon

| Check | Result |
| --- | --- |
| macOS startup | The native binary opened the synthetic workspace, mounted its view tree and exited successfully with `--smoke`. Settings used an isolated path. |
| Linux and Windows presentation | The real TSX bundle mounted in NSH's headless Linux and Windows environments, displayed synthetic Pod rows, closed their tab, then closed the final window. The macOS hide/reopen regression passed as well. All 24 TSX module tests passed. |
| Dependency preparation | Prepared and verified all 3,427 upstream files offline. All 13 synthetic preparer tests passed on macOS. |
| Build graph | A clean export of the source prepared NSH and resolved each intended backend in the locked offline production graph. The NSH test runner and UI compiler were absent. The UI regenerated and type-checked. App Clippy passed with warnings denied. |
| Cross-target Rust checks | The shared core passed Cargo check for x86-64 Linux and Windows GNU. Desktop application checks stopped in native C dependencies because this host lacks the Linux cross-GCC and MinGW compilers. |

The full workspace suite ran with `native/scripts/cargo-local test --workspace --locked --offline --no-fail-fast` on macOS. It passed 981 tests with 55 marked ignored.

## Still to verify

Build the application from a clean checkout on Linux with GTK 4.14+ and on
Windows with the MSVC C++ tools and LLVM. Open the synthetic Pods page in a real
window on each. The Win32 file-preparation path, native window controls and
native rendering still need those hosts. No cluster was used.
