# Pod list CPU on macOS

Kithscope candidate `99bfa39` ran on an Apple M5 Pro with 64 GiB and macOS 26.7.3. Each release-compiled headless process opened the real TSX Pods view and waited 15 seconds after the verified count appeared. Live reads used the selected read-only cluster connection. The synthetic API served 10,000 Pods across 500 namespaces. The read-only relay and fixture ran outside the measured process.

## Idle and active CPU

CPU is the percentage of one core, calculated from process CPU time over wall time. Each build had two fresh launches per row, with the launch order reversed within the set. The control `36351d6` contains the preceding local performance work and the cluster picker.

| Workload | Window per launch | Local control | Candidate | Control / candidate |
| --- | ---: | ---: | ---: | ---: |
| 90 live Pods, idle | 5 min | 1.096% | 0.116% | 9.5× |
| 10,000 Pods, idle | 2 min | 0.648% | 0.137% | 4.7× |
| 10,000 Pods, 100 watch events/s | 1 min | 41.530% | 12.217% | 3.4× |
| 10,000 Pods, search and clear | 15 cycles | 1.570% | 0.712% | 2.2× |
| 10,000 Pods, search and clear during watch updates | 15 cycles | 41.122% | 13.461% | 3.1× |

The two candidate churn launches each received approximately 100 events/s. Each search verified the expected Pod. Clearing the field restored the original first row and the full count. A sustained run completed 30 search/clear cycles while receiving 90,023 updates over 15 minutes. It averaged 13.37% of one core. Its highest sampled footprint was 70.6 MiB and its final footprint was 67.9 MiB. A second run completed 20 cycles on the quiet fixture over 10 minutes.

A separate matched comparison used the published v0.1.1 source tag `b8d65f9` with one-minute windows. Live idle CPU was **3.344% versus 0.129%**. The release used 25.9× as much CPU. Quiet 10,000-Pod CPU was **1.514% versus 0.120%**, a 12.6× improvement. On the quiet fixture, the per-run median headless physical footprint fell from 333.8–334.0 MiB in v0.1.1 to 69.7–70.5 MiB.

Median headless physical footprint on the live five-minute trials was 47.6–48.7 MiB for the local control and 47.4–63.4 MiB for the candidate. On the quiet fixture the candidate used 70.9–71.5 MiB, up from 66.7 MiB.

## Where the CPU went

- On a settled live list, worker publications now wake the UI. Editors, shell, logs and overlays retain their original cadence. In an isolated real-cluster comparison this change reduced interrupt wakeups from about 2,500 per minute to 102–114. In the final five-minute trials the candidate still published 12 UI batches per run, compared with 11 for the local control.
- Sidebar counts request metadata and update individual badges. A one-minute live sweep still made 73 count requests, consuming about 104 kB of response bodies compared with 160 kB previously. Suppressing duplicate full-workspace events and deferring hidden Overview calculations reduced a later three-minute live comparison from 0.295% to 0.124%.
- Watch updates share unchanged rows with the worker. At 100 events/s this reduced CPU from 22.50% to 12.05% in a separate four-launch comparison. Reusing sorted indices reduced median worker time for a one-character search on 10,000 shuffled rows from 1.70 ms to 0.43 ms. The ordered UID and count checksums matched.

## Build verification

The complete workspace suite passed 995 tests, with 55 opt-in cases skipped. Strict Clippy passed. The macOS package audit checked 316 files and 423 dependency packages against `d937bc8`. Its only source difference from the measured `99bfa39` scopes a test assertion to the selected resource header. A component test verifies that Overview keeps the last known Pod count while showing fresh metrics, a permission denial or a metrics error.

## Packaged desktop comparison

On December 1, each macOS application displayed the all-namespaces Pods list on the same M5 Pro, on AC power. Each launch used a fresh instance of the read-only cluster relay or the 10,000-Pod synthetic API. Lens used its activated desktop profile with discovery temporarily scoped to the benchmark source. Its original settings and discovery directory were restored after each run. The live cluster varied between 102 and 103 Pods during the study.

Each row is a fresh launch. After 30 seconds to settle, the window stayed onscreen and inactive for one minute. Idle CPU and physical footprint include the app and its responsible helper processes. Footprint is the median of 13 samples. With the window in front, each client ran 20 search-and-clear cycles. A five-character query selected one verified Pod. Search latency runs from keyboard dispatch to the first ScreenCaptureKit frame showing that result.

| Pods | Desktop client | Footprint (MiB) | Idle CPU (% of one core) | Search median (ms) | Search p95 (ms) |
| ---: | --- | ---: | ---: | ---: | ---: |
| 102 | Kithscope `d937bc8` | 103.9 | 0.104% | 29.0 | 33.4 |
| 102 | Aptakube 1.22.3 | 265.6 | 0.278% | 277.7 | 283.1 |
| 102 | Lens 2026.11.261430-latest | 662.6 | 0.550% | 22.7 | 25.3 |
| 10,000 | Kithscope `d937bc8` | 115.8 | 0.390% | 29.4 | 42.3 |
| 10,000 | Aptakube 1.22.3 | 376.6 | 0.225% | 282.6 | 286.7 |
| 10,000 | Lens 2026.11.261430-latest | 752.1 | 1.760% | 45.8 | 50.9 |

In paired 103-Pod launches, the previous desktop build `381c086` used 6.254% idle CPU and 108.5 MiB. The candidate used 0.096% and 97.3 MiB. Median search was 30.7 and 30.6 ms respectively, with p95 of 33.1 and 37.1 ms. On 10,000 Pods, the previous build used 1.101% idle CPU, 115.0 MiB and 30.4 ms median search. A second candidate idle sample measured 0.266%. Aptakube used the least idle CPU on this fixture.

Switching from all 10,000 Pods to the 200 needing attention and back took 51.1/56.0 ms median on the previous build and 47.9/48.4 ms on the candidate. Both native accessibility trees contained 899 lines. After normalizing elapsed ages, the two changed lines were the cluster picker's endpoint labels. A manual VoiceOver and IME pass remains open. [Previous desktop study](../compact-live-lists-2026-12-01/REPORT.md)
