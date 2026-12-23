# Resource list sorting and resizing

Local macOS preview `b64777f` includes `b8ca469` and `2acd246`. Header clicks sort the full filtered list, reverse it, then restore the default. CPU, Memory and Restarts start highest first. Missing values stay last.

- On the external display, four live Pods in a read-only ACK session sorted by CPU and Memory. The Memory order matched metrics-server across GiB and MiB. Dragging Memory 12pt and back highlighted the divider and preserved the order. Also checked reversal, reset, Nodes and Overview. Fixed clipped Ready and Age labels and showed small node shares as `<1%`.
- AppKit returned the horizontal resize cursor at 15 points across a divider, kept it through horizontal and diagonal drags and restored the arrow outside. The sort button and bottom rule kept the arrow. Synthetic tests confirmed resize after delayed metrics, inspector hover and drag, and ranking beyond row 128.
- Sorting 10,000 synthetic Pods by CPU took 0.498 ms median and 0.635 ms p95 over 100 runs in the packaged model. Native frame latency was unmeasured.
- Stopped the first run for display fixes. Both corrected builds passed offline verification with 1,021 workspace tests. Of 55 skipped, four ran separately and passed on loopback. TypeScript, formatting, Clippy, production features, notices and the ad hoc package audit passed.
- No release or notarization. VoiceOver, IME, Windows and Linux remain unverified.
