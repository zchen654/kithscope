# Compact live lists and idle CPU on macOS

The development build `381c086` converts each watched Pod or Deployment to the fields the browser consumes as it arrives. Full details and YAML still use the UID-checked object read. The cache accounts for the original encoded object size and preserves its capacity limits. A completed finite watch resumes at each namespace’s last consumed event or bookmark. Early EOF, expired cursors and errors still follow the complete-list recovery path. Between updates the backend waits for list changes, user requests and scheduled work. The table renderer, interaction bindings and presentation cadence match the preceding build.

## Native benchmark

The control is the previous development package `831b403`. The 10× targets derived from its [earlier comparison](../pod-list-performance-2026-12-01/REPORT.md) are **10.64 MiB and 0.279% of one core** on the real cluster, and **17.99 MiB and 0.184%** on the 10,000-Pod fixture. Both targets refer to the whole app including helpers.

On December 1, 2026, each macOS release package opened the all-namespaces Pods view. The machine was an Apple M5 Pro with 64 GiB on AC power, running macOS 26.7.3. The real cluster connection allowed reads and non-mutating permission reviews. A separate synthetic API served 10,000 Pods across 500 namespaces, including 200 needing attention, with no generated updates.

Each resource trial left the loaded window onscreen and inactive for 30 seconds before sampling. Footprint is the median of 13 macOS physical-footprint readings at five-second intervals, summed across the app and its responsible processes. CPU is the change in their CPU time over that minute as a percentage of one core. The fixture, read-only relay and measuring tools ran outside the clients. Foreground search latency measures keyboard dispatch to the first ScreenCaptureKit frame showing the expected result, for 20 searches per client and workload. Each five-character query selected one verified Pod. The attention filter uses a separate native button-to-count frame probe, with 20 switches in each direction. For active CPU, we also sampled cumulative app-plus-helper CPU time immediately before and after the screen probe. That interval includes a calibration search and clear, 20 timed search/clear pairs and the pauses between inputs. It excludes client startup.

| Pods | Desktop client | Median footprint (MiB) | Idle CPU (% of one core) | Search median (ms) | Search p95 (ms) | Search sequence CPU (s) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Live | Kithscope `831b403` | 105.3 | 3.053 | 30.4 | 39.3 | 2.69 |
| Live | Kithscope `381c086` | 107.6 | 2.909 | 30.2 | 33.7 | 2.65 |
| Live | Aptakube 1.22.3 | 258.7 | 0.179 | 275.7 | 283.4 | 2.75 |
| Live | Lens 2026.11.261430-latest | 668.8 | 0.565 | 22.3 | 26.2 | 4.47 |
| 10,000 | Kithscope `831b403` | 180.3 | 1.801 | 30.8 | 41.9 | 2.88 |
| 10,000 | Kithscope `381c086` | 115.5 | 0.812 | 29.9 | 31.2 | 2.67 |
| 10,000 | Aptakube 1.22.3 | 368.4 | 0.213 | 283.4 | 287.5 | 3.40 |
| 10,000 | Lens 2026.11.261430-latest | 782.5 | 1.069 | 47.2 | 53.0 | 14.62 |

The primary comparison saw 90 live Pods. On a second live launch in reverse build order, the control measured 116.0 MiB and 3.140% idle CPU, and the new build measured 108.3 MiB and 2.493%. Across both launches, the new build’s footprint fell within the control range, and its idle CPU was lower on both runs. Both workloads missed the 10× targets. During the foreground search sequence the control and new build consumed 2.69 and 2.65 CPU-seconds on the live cluster, and 2.88 and 2.67 CPU-seconds on the fixture. Some foreground CPU series used a separate fresh launch with the same view and query.

On the 10,000-Pod fixture, median footprint fell 36.0% and idle CPU fell 54.9%. The highest sampled footprint was 322.9 MiB for the control and 115.9 MiB for the new build. During the 30-second settling period plus the 60-second measurement window, both opened three Pod watches. The control also fetched 120 Pod-list pages. The new build fetched zero. Initial loading took place before this interval.

All → Needs Attention (200 matches) took 50.5 ms median / 56.5 ms p95 on the control and 53.8 / 61.7 ms on the new build. Returning to all 10,000 took 50.5 / 57.6 ms and 49.5 / 59.4 ms respectively. The new build was 3.3 ms slower at the median when filtering to attention matches.

## Verification

The locked workspace suite passed 983 tests, including native/TSX component, worker and Kubernetes transport tests. It skipped 55 opt-in cases. Clippy passed with warnings denied. The macOS package audit verified commit `381c086`, 315 bundle files and 423 third-party packages. In side-by-side native captures of the 10,000-Pod view, both builds exposed the same 899 accessibility-tree lines after normalizing elapsed ages. An earlier table simplification misaligned a row action under the wrong column header, so the measured build uses the original table. Two attempts to reduce the UI’s 25 ms polling cadence also failed the namespace-suggestion and Pod shell interaction tests. The verified build retains the original cadence.

The preceding package’s disconnected chooser measured 34.1 MiB in its main process. A separate blank, layer-backed 1440 × 900 AppKit window measured 16.4 MiB before adding NSH, QuickJS, Kubernetes or app content. These point samples give context for the 10.64 MiB live target on this Mac. The benchmark covers loaded Pod lists. Startup, high-churn CPU, other platforms and a complete manual accessibility pass remain unmeasured.
