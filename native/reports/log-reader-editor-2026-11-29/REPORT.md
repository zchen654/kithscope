# NSH Editor for live logs on macOS

Pod and workload log sessions now use the same read-only NSH Editor. The reader saves the first visible UTF-16 character and its inset, rebases it against retained record IDs when records move, and restores it after layout. Display-only Pod markers and hanging indents leave copied text intact. macOS retains its “Pod changes” accessibility rotor. The previous AppKit reader remains in the comparison tool.

## Verification

On an arm64 Mac, five runs compared the production reader, the AppKit reference and the stock Editor in separate native windows. Each used 40 initial synthetic records and one append every 200 ms.

| Check | Production reader |
| --- | --- |
| Expand and collapse while reading inside records 17 and 28 | Both positions held in all five runs. |
| Turn wrap off and back on | The same record stayed visible when unwrapped. Rewrapping restored UTF-16 offsets 5377 and 8930 in all five runs. The stock Editor lost its place. |
| Select across a Pod marker and two newlines, then press Command-C | All 375 UTF-8 bytes matched the expected text in a private pasteboard, including CJK and emoji. Five or six new records arrived during each selection. |
| Reset and resume following | Selection cleared, the last record was visible, and previous log text was unavailable through Undo. |
| Navigate Pod changes | AppKit returned the expected annotation labels for forward, backward and filtered rotor searches. |

The AppKit reference passed the comparison in all five runs. The NSH pin and prepared source inventory verified offline.

The full locked offline workspace suite passed in release mode (980 passed, 55 ignored). The production binary passed Cargo check. Clippy passed for the application library and comparison example with warnings denied. Four TSX session lifecycle tests passed together. The full debug suite had 978 passes, two failures and 55 ignored tests. The four-stream navigation fixture pressed “Show combined logs” while it was disabled during setup, and the oversized-record worker fixture timed out waiting for a publication. Both passed on isolated debug reruns and in the full release suite. An earlier debug run also timed out in the legacy namespace-error and row-double-click fixtures; each passed in isolation and in the subsequent full debug run.

## Coverage limits

The window probe checks the settled viewport. It does not measure transient frames or spoken VoiceOver output. Windows and Linux have not been exercised. Tests used synthetic records throughout.
