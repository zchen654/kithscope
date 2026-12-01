# Sidebar count refresh and idle CPU

In the [packaged macOS comparison](../compact-live-lists-2026-12-01/REPORT.md), two consecutive five-second intervals accounted for 77–81% of Kithscope’s CPU time in each live-cluster trial. They occurred about a minute after loading. The background sidebar refresh runs once a minute after the previous pass finishes. Each completed count used to invalidate the whole resource workflow, including its Kubernetes discovery catalogue, and send that model from Rust to QuickJS.

The new build sends counts and observation times to the sidebar independently. New totals, zero counts, permission failures and scope changes still reach the navigation UI. The selected list also receives an updated fallback total while its first page is loading. The same API requests run on the original schedule.

## Measurements

Each release-optimized test process loaded the real TSX Pods workspace in NSH’s headless backend on a system clock. It connected through a read-only relay, waited for the verified Pod count and settled for 15 seconds. Over the next minute the harness measured process CPU time and recorded the relay’s request categories. The runs used the same M5 Pro and 64 GiB of RAM as the earlier packaged benchmark. This measures Rust, QuickJS, the UI engine and its test driver. AppKit rendering and native app helpers require an unlocked desktop run.

Idle CPU is a percentage of one core. Each cell contains two 60-second trials.

| Workload | Previous build (`3ee2503`) | Sidebar change (`0ee6ab1`) |
| --- | ---: | ---: |
| 90 live Pods | 2.822%, 2.779% | 1.176%, 1.175% |
| 10,000 synthetic Pods | 0.667%, 0.658% | 0.638%, 0.617% |

On the live cluster, mean CPU time fell 58%, from 1.68 to 0.71 seconds per idle minute. Each run made 73 sidebar count requests. The ten seconds containing those requests consumed about 1.23–1.25 CPU-seconds before the change and 0.27–0.28 afterwards. Watches and metrics remained active. An exploratory control run overlapped a release build and measured 2.188%. The table uses the two isolated controls.

On the quiet 10,000-Pod fixture, each of the four alternating runs applied one UI update batch during the minute. An earlier control measured 0.392%. The spread across all runs is larger than the paired difference, so the fixture shows no reliable CPU improvement.

## Verification

The focused TSX checks passed for background counts, a selected kind’s total during loading, namespace suggestions and Pod shell session handling. A separate attempt to replace the 25 ms UI timer with event-driven wakeups failed the namespace and shell checks. The packaged source retains the existing timer.

The locked workspace suite passed 983 tests and skipped 55 opt-in cases. Clippy passed with warnings denied. The workspace formatter flagged five pre-existing differences in three untouched files. The packaging commit `2397d5a` adds a lint annotation to the measured source for NSH’s event payload type. The macOS package audit verified 315 bundle files and 423 third-party packages against that commit.

The packaged three-client comparison, physical footprint and keypress-to-visible-result timings for this build remain pending an unlocked Mac. The previous report contains the latest measured native results for Kithscope, Aptakube and Lens.
