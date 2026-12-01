# Pod list memory and response time on macOS

Measured November 30–December 1, 2026 on an Apple M5 Pro with 64 GiB of memory, macOS 26.7.3, on AC power. Kithscope development build `831b403` shares immutable watched objects and Pod rows across snapshots, reuses the worker’s sorted row indices and wakes the native UI when a query completes. The comparison build was `5e5714e`. Both used the release profile. The optimization is local and unreleased.

## Three-client comparison

Each client opened the all-namespaces Pods view through the same read-only connection. After loading, a five-character name search narrowed the full list to one verified Pod. Kithscope and Lens saw 91 live Pods. Aptakube saw 90 by the time its foreground search was measured. The same search still resolved to the same Pod. The synthetic API served 10,000 Pods across 500 namespaces, with 200 needing attention and no generated changes.

| Workload | Desktop client | Median footprint incl. helpers (MiB) | Idle CPU (% of one core) | Search median (ms) | Search p95 (ms) |
| --- | --- | ---: | ---: | ---: | ---: |
| Live | Kithscope `831b403` | 106.4 | 2.79 | 30.7 | 34.1 |
| Live | Aptakube 1.22.3 | 255.2 | 0.40 | 276.8 | 286.4 |
| Live | Lens 2026.11.261430-latest | 758.7 | 0.66 | 30.7 | 34.0 |
| 10,000 synthetic | Kithscope `831b403` | 179.9 | 1.84 | 29.9 | 34.7 |
| 10,000 synthetic | Aptakube 1.22.3 | 370.1 | 0.29 | 283.3 | 286.3 |
| 10,000 synthetic | Lens 2026.11.261430-latest | 760.4 | 1.64 | 45.2 | 55.1 |

Resource samples started 30 seconds after the loaded Pods view was left onscreen and inactive. We summed macOS physical footprint and CPU time across the application and its responsible processes, including renderer and networking helpers. The table gives the median of 13 footprint samples spaced five seconds apart and CPU over the same minute. Fixture servers, the read-only relay and instrumentation ran outside the applications. Each latency series comprised 20 foreground searches. ScreenCaptureKit timed keyboard input dispatch to the first captured frame showing the expected first row. We validated the search result through accessibility and reset the field between trials. The live Kithscope measurements and the synthetic Aptakube and Lens measurements used separate launches for resources and latency. Each launch used the same workload and scope.

## Kithscope before and after on 10,000 Pods

The website’s v0.1.1 benchmark recorded **250.7–265.5 MiB** in the main process across five launch medians, a sampled peak of **401 MiB**, and **49–61 ms** across launch medians to switch from All to Needs Attention. A fresh launch of the same v0.1.1 package here measured 261.9 MiB and 74.3 ms for that action. For the paired development-build comparison we reused the native count-frame probe, with 20 switches in each direction per launch.

| Metric | Before, `5e5714e` | After, `831b403` |
| --- | ---: | ---: |
| Main-process footprint, launch medians | 249.7–254.0 MiB | 173.7–174.1 MiB |
| Main-process footprint, highest sampled | 379.3 MiB | 313.6 MiB |
| Whole-app footprint, launch medians | 256.6–261.1 MiB | 180.9–181.1 MiB |
| Idle CPU, two launches | 2.19–2.20% | 1.81% |
| All → 200 attention matches, median / p95 | 63.3 / 78.8 ms | 49.5 / 59.8 ms |
| Attention → all 10,000, median / p95 | 63.6 / 75.6 ms | 49.9 / 56.8 ms |

Each filter direction has 40 observations per build across two fresh launches on the same 18,033,730-byte Pod dataset. The filter action was an accessibility button press in the onscreen inactive window. The endpoint was the frame showing the new count. The same machine, fixture, relist behavior and measurement windows applied to both builds.

## Verification and limits

The locked workspace tests passed (982 passed, 55 opt-in tests skipped), including worker, Kubernetes and actual TSX component tests. Clippy passed with warnings denied. The macOS package audit verified the source commit, 315 bundle files and 423 third-party packages. The fixture check exercised unpaginated and paginated lists and watch expiry.

These measurements cover loaded Pod lists on one Mac. The real connection permitted reads and non-mutating permission reviews. The synthetic API maintained idle watches and implemented the list and discovery responses needed to load the Pods view. Clients could also request auxiliary APIs outside the fixture’s coverage. Startup, API round-trip time, high-churn workloads, battery use and other platforms need separate measurements. Only aggregate numbers from the live cluster are included here.
