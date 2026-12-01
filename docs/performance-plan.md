# Kithscope performance and size acceptance plan

This plan defines “fast and small” for the native application in [the technical
specification](technical-specification.md). Every budget below is a proposed
target. Hitches, hangs and main-thread work of the packaged app under the Large
workload and busy logs are measured on an M5 Pro. The
[Pod list benchmark](../native/reports/pod-list-performance-2026-12-01/REPORT.md)
also measures input to the visible result for two loaded-list filters on that Mac.
The [compact live-list benchmark](../native/reports/compact-live-lists-2026-12-01/REPORT.md)
compares whole-app footprint, idle CPU and visible search latency with Aptakube
and Lens on a read-only cluster and a 10,000-Pod fixture.
The [sidebar refresh measurements](../native/reports/sidebar-count-idle-cpu-2026-12-01/REPORT.md)
isolate the cost of publishing resource counts in the headless UI engine.
The overnight study measures idle CPU, search during sustained watch updates,
and the packaged macOS clients’ memory and visible search latency. [Benchmark report](../native/reports/overnight-performance-2026-12-01/REPORT.md)
An M1-class reference remains open.

Measure the complete native build, including Kubernetes decoding, view-model
updates and session buffers. Headless, model or CPU-only results do not
establish native interaction gates.

## 1. Reference environment

Use an Apple Silicon M1-class machine with 16 GiB RAM or a documented
equivalent, on a supported macOS version, at a 1280 × 800 logical-pixel window
and the display's highest refresh rate. Record:

- exact hardware and OS;
- display scaling, refresh rate and power mode;
- build revision.

Use release builds outside the debugger. Keep the same device and conditions for
before/after comparisons.

The M1 reference is a proposed baseline. If it is unavailable, record the actual
machine and establish a baseline before treating absolute thresholds as passed.
Linux and Windows runs need their own reference devices; do not compare unlike
OS memory counters directly.

Run the fixture server locally to isolate application cost. Also run an
explicitly labelled network profile with 100 ms round-trip latency and
intermittent disconnection. Record credential-helper and browser-login time
separately; it may delay data, never the interactive shell.

## 2. Workloads

Use deterministic seeds and Kubernetes-shaped objects: labels, owner references,
conditions, several containers and realistic annotations. A 10,000-row table of
names is not a 10,000-Pod workload. Record serialized fixture bytes as well as
object count.

| Profile | Data and activity | Purpose |
| --- | --- | --- |
| Empty | No saved connection; no server | Startup independent of cluster availability |
| Everyday | 1,000 Pods, 50 namespaces, 100 workload owners; 10 Pod updates/second | Normal operating budget |
| Large | 10,000 Pods, 500 namespaces; 100 updates/second; sort/filter while scrolling | Primary scalability gate |
| Stress | 50,000 compact Pod rows, 2,000 namespaces; 1,000 updates/second for 10 seconds | Bounded degradation and recovery, not the everyday latency promise |
| Logs | Four streams at 1,000 lines/second each, mean 250 bytes/line; one burst to 10,000 lines/second | Buffering, input responsiveness and visible overflow |
| Adversarial | 1 MiB annotations, malformed UTF-8 chunks, 1 MiB log lines, repeated auth failure | Enforce bounds and recover without crashing |
| Recovery | Delayed old-scope replies, expired resource version, 401/403/429, abrupt watch EOF | Correctness under interruption |

Large-field objects need not all be present at once. Declare their distribution
and keep it fixed between comparisons. Test both the store and the visible native
controls; headless tests miss mounting, text layout and rendering cost.

The app's developer fixtures (`KITHSCOPE_FIXTURE_ROWS`, `KITHSCOPE_FIXTURE_NAMESPACES`,
`KITHSCOPE_FIXTURE_PROFILE`, `KITHSCOPE_FIXTURE_WORKLOAD`) generate these shapes
without a cluster. Loopback API fixtures live in `native/test-api` and
`native/tools/visual-review`.

## 3. Proposed acceptance budgets

If a budget proves infeasible, record the measurement, its attribution and a
proposed revised budget before accepting it. Never relax a threshold silently.

| Measure | Target | Definition |
| --- | --- | --- |
| Process launch to interactive shell | p95 ≤ 1,000 ms | New process with normally warmed OS caches; no network prerequisite |
| First launch on a clean installation | Record separately; target ≤ 2,000 ms after OS security checks | Exclude installer/security-dialog dwell time, but report it |
| Cached view change / details opening | p95 ≤ 50 ms | Input dispatch to first frame showing the requested state; network-backed details show a loading shell within this budget |
| Namespace search, 2,000 names | p95 ≤ 50 ms | Input to matching suggestions; text echo stays immediate |
| Resource search/sort, 10,000 rows | p95 ≤ 100 ms | Final keystroke or sort click to correct visible result, including publication |
| Initial 10,000-Pod fixture hydration | ≤ 3 seconds | Local request start to complete usable list, with first-page progress shown earlier; log payload bytes and parse time |
| UI publication after a received resource update | p95 ≤ 100 ms | Service receives decoded update to visible state; excludes network delivery |
| Scrolling under Large workload | 120 Hz display: p95 frame interval ≤ 8.3 ms, p99 ≤ 16.7 ms; 60 Hz display: p95 ≤ 16.7 ms, p99 ≤ 33.3 ms | Frames pace at the display's highest rate; no stall > 100 ms during the scripted run; record dropped-frame rate |
| Busy logs (four streams, ~1,000 lines/s each) | Same frame-interval targets as scrolling while the reader follows and scrolls | No main-thread work longer than one frame |
| Idle CPU, Everyday data after settling | ≤ 1% of one logical CPU averaged over 60 seconds | No input or artificial updates; normal connection housekeeping included |
| macOS memory, Empty | ≤ 100 MiB physical footprint | After 30 seconds idle; RSS also reported |
| macOS memory, Everyday | ≤ 200 MiB physical footprint | Hydrated view, no logs; includes native rendering allocations |
| macOS memory, Large | ≤ 350 MiB physical footprint | Hydrated view and updates, no logs |
| macOS memory, Stress | ≤ 600 MiB or explicit capacity state | Stays responsive and discloses any limit; never presents a truncated collection as complete |
| Live log storage | ≤ 64 MiB globally | Per stream ≤ 20,000 lines or 8 MiB, whichever first; parser/transient allocation measured separately |
| macOS arm64 executable | ≤ 30 MiB target; investigate above 50 MiB | Stripped release executable; label decimal/IEC units; thresholds use MiB |
| macOS arm64 installed app bundle | ≤ 60 MiB target; investigate above 100 MiB | Actual contents, including bundled libraries and assets; excludes separate debug symbols |
| Repeated navigation/session cleanup | No sustained growth after warmup | 500 context/scope cycles and 100 session open/close cycles; see procedure below |

Size investigation thresholds are decision gates, not permission to ship the
larger result silently. When optimizations trade off, the priority is:

1. responsiveness;
2. memory;
3. package size.

A change that saves bytes but misses an interaction budget is not accepted.
Smaller binaries are a stretch goal; it does not replace correctness, text
input or accessibility.

## 4. Measurement procedure

1. Record the application revision, NSH revision, `Cargo.lock`, toolchain,
   enabled features, OS and hardware. Use a production build with symbols saved separately.
2. Capture startup milestones: process entry, window visible, first input
   accepted, credentials ready, first rows shown, full list ready, watch established.
3. Collect at least 30 launch samples and at least 100 interactions per measured
   search/open workflow. Report median, p95, maximum and sample count; keep raw
   samples. Run three 60-second scroll/update trials.
4. Separate process-cold startup from filesystem-cold or first-install behaviour.
   Do not label warmed launches “cold disk”.
5. Use platform tracing for UI/engine blocking, frame presentation and
   allocation. Confirm mounted cell count grows with viewport size, not total rows.
6. Track queues, subscription count, decoded/store bytes, full-object cache bytes
   and session-buffer bytes. Measure OS process memory too; Rust allocator
   numbers omit native and GPU allocations.
7. For cleanup, capture idle memory, task and listener counts after warmup, after
   each 50-cycle batch and after 60 seconds of settling. Check leaked
   subscriptions, file descriptors and sessions directly. Allocator caching is
   not a leak; a rising retained-object count or a sustained positive
   post-settle slope needs investigation.
8. Repeat failed or noisy cases on the same fixture and build before attribution.

Raw output goes under the ignored `native/artifacts/`; the milestone
`REPORT.md` records the result table. Available tools:

- `native/scripts/sample-native-resources`: one app PID's memory, CPU, thread and
  file-descriptor counters;
- `native/tools/visual-review/shell-latency.py`: shell key-to-render latency in
  process (not compositor presentation);
- `native/tools/packaged-capture`: in-process captures and input on a diagnostic copy.

The main UI/engine path must not run a synchronous operation longer than one
frame at the display's rate (8 ms at 120 Hz) during normal interaction. Instrument long tasks; do not infer this from
averaged FPS.

## 5. Binary and dependency checks

The release profile uses `opt-level = 3`, thin LTO, one codegen unit and
stripped debug info. Compare alternatives empirically, one at a time:

- size-oriented optimization levels;
- stripping and codegen units;
- unwind behaviour;
- feature pruning.

Do not switch to abort-on-panic without evaluating shutdown, debugging and
recovery. Do not use executable packers as a default size strategy.

Inspect enabled features with Cargo's feature/dependency tree and linked
libraries with platform tools. Embedded QuickJS is intentional. Verify that the
following are absent from the production graph and the package:

- the TypeScript compiler and UI build tools;
- NSH dev hosts and CLI tooling;
- test and dev dependencies.

Report three sizes separately: executable, installed bundle and compressed
download. Report architectures separately. A universal macOS build is not
comparable to an arm64-only build. A Linux binary that depends on system GTK is
not a self-contained app size.

## 6. Regression and comparison policy

Correctness tests run on every change. Small deterministic query/store
benchmarks can run in CI. Native performance gates run on controlled machines,
because shared CI timing is noisy. A repeatable regression above 10% in latency,
memory or size triggers review even if the absolute target still passes.

When comparing with Lens or Aptakube, use the same machine, cluster or fixture,
resource count, visible columns, update rate and session workload. Record
application versions and separate cold start, warm start, idle and active use.
Never publish a “faster than” claim from a framework demo, bundle size alone or
a different workload.

## 7. Result template

```text
Application / dependency revision:
Platform / hardware / display:
Build profile / feature set:
Fixture ID / seed / serialized bytes:
Workload / network profile:
Metric / samples / median / p95 / maximum:
Peak and settled process memory:
Queue / subscription / buffer peaks:
Executable / bundle / download size:
Correctness and dropped-data observations:
Trace and raw-result locations:
Gate: pass / fail / inconclusive
Failed budget and next action:
```
