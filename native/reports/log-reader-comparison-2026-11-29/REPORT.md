# Read-only Editor log reader on macOS

The experiment originally mounted the then-shipping AppKit log component, a stock NSH 0.7.0 read-only Editor, and the same Editor with a reading-position anchor in separate native windows. The candidate stores the first visible character as a UTF-16 offset and its vertical inset before a layout change, then restores it through the Editor API after NSH applies the change. A later scroll establishes a new anchor. The comparison runner is a Cargo example. Its anchored mode now mounts the production NSH reader.

On an arm64 Mac running macOS 26.7.3, each reader ran five times with 52 initial synthetic records and one append every 130 ms. Each run started inside a wrapped line of record 17, exercised all four layout transitions, scrolled independently to record 28, and repeated them. Record numbers below start at one.

| While new records arrived | AppKit reference | Stock Editor | Anchored Editor |
| --- | --- | --- | --- |
| Expand from 170 to 470 points and collapse | Kept the first visible character | Kept the first visible character | Kept the first visible character |
| Turn wrapping off | Kept records 17 and 28 | Jumped to 63 and 70–71 | Kept records 17 and 28 |
| Turn wrapping back on | Recovered offsets 5367 and 8920 | Landed on records 13 and 14–15 | Recovered offsets 5367 and 8920 |
| Drag a selection across two newlines and copy | Exact text, 5/5 | Exact text, 5/5 | Exact text, 5/5 |

The copied selection included CJK text, emoji and accented text. All 375 UTF-8 bytes matched the expected text while another 6–7 records arrived. The fixture holds the displayed page while text is selected and continues ingesting into a bounded buffer. The Editor received synthetic mouse and Command-C events. The AppKit reference received a mouse drag followed by its native Copy action because the fixture window runs without taking keyboard focus. Each process used a private pasteboard.

An earlier candidate restored on the next display frame. In one of three runs its restore arrived late enough to interfere with the following selection. Tying restoration to NSH's update commit passed all five subsequent runs. Seven existing log-reader tests and Clippy for the example also passed.

To run the current comparison on a Mac, supply a fresh directory under the ignored artifacts tree. The production regression uses 40 initial records, one append every 200 ms, and includes a Pod marker within the copied selection.

```sh
python3 native/tools/visual-review/reader-comparison/run.py \
  --out native/artifacts/reader-comparison-local --runs 5
```

The runner builds with `native/scripts/cargo-local` and `--locked --offline`. The stream is generated in process. These measurements preceded adoption of the anchored Editor on macOS. They cover settled reading position and copy on macOS. Head eviction, rapid overlapping gestures, transient frame jumps, VoiceOver, and production features such as follow, search and workload markers were outside this comparison.
