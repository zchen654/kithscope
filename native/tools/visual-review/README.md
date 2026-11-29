# Visual review tools

These scripts verify UI changes against synthetic loopback fixtures. They never
read the user's kubeconfig or settings, and they write only under the ignored
`native/artifacts/` directory.

| Script | Purpose |
|---|---|
| `visual-fixture.py` | Workspace fixture: Pods, Deployments, Secrets and more in `payments`. Writes `selected.kubeconfig`. `--rich-logs` serves a few dozen synthetic service log lines per container instead of one. `--streaming-logs` keeps a followed log streaming synthetic lines, about 12 a second. `--shell` adds an echoing shell peer (runs no command) for api-gateway-6f9c7b-x2h8n. `--forward` declares ports on the api-gateway Pods and serves an echoing port-forward peer (connects to nothing). |
| `visual-fixture-owners.py` | The same, with owner chains for related-resource review. |
| `log-fixture.py` | Pod log fixture for reader and history review. |
| `prepare-fixture-app.py` | Diagnostic copy of a package (`Kithscope UI Fixtures.app`) that accepts the fixture's loopback CA. |
| `composited-route.py` | Drives a diagnostic copy through a fixed route and captures the app's own window with `screencapture -l`. It never takes focus. `--route features` covers Go to, New resource, Helm releases and the connection menu; `--in-process` pictures a window that is not on screen. |
| `shell-latency.py` | Typing latency of a diagnostic package: types keys into a shell on the owned echo peer (`visual-fixture.py --shell`) and times each to the first rendering change (`packaged-capture` `keyburst`). Activates the app for the run. |
| `sweep.py` | Sweeps a diagnostic copy on `visual-fixture.py`: every sidebar kind twice (first visit, revisit), the context menu, a namespace menu, Go to, Settings and an inspector, each pictured in process with its accessibility tree. Clicks are sampled every ~8 ms (`packaged-capture` `axburst`) and a value that settles, changes and turns back is listed as a flash in `SUMMARY.md`. Never activates the app or enters full screen. |
| `ax-audit.py` | Reads a sweep's `run/*.ax.txt` (the accessibility tree VoiceOver gets at each step) and lists unnamed controls and buttons that share a name on one screen. |
| `busy-navigation.py` | Opens one Pod's four containers streaming about 1,000 lines a second each in a combined reader and times sidebar clicks in process (`axburst`), quiet then busy. `BUSY_HOLD=1` keeps the busy app for `sample`. In-process drawing time, not frame timing. |
| `memory-soak.py` | Drives a diagnostic copy through N cycles on `visual-fixture.py --shell --forward`: from a Pod inspector it opens and ends a log session, a shell and a port forward, opens and cancels Helm's install sheet, visits generic kinds and Overview. Records physical footprint and RSS after each cycle and the steps that failed (`rss.json`). `--only PART` repeats one part (logs, shell, forward, helm, kinds) to find which keeps memory. Memory only, no timing. To find what keeps views alive, list them (`heap --addresses=NshView PID` into a file in the run directory), send `roots FILE` through the capture library (each detached root with its view count, retain count and label), then `leaks --traceTree=ROOT PID`. |
| `tab-order.py` | Presses Tab through Overview, Pods, a Pod inspector, Secrets, a Secret inspector, Deployment logs and Settings in a diagnostic copy, recording each focus stop; `ORDER.md` lists the order and flags unnamed or zero-size stops, focus that does not move, and the cycle length. Makes the window key in process; never activates the app. |
| `sign-in-fixture.py` | From a running `visual-fixture.py`: an EKS context whose fake `aws` has an expired SSO session (`sso login` prints a device URL and code, then waits), an ACK context whose fake `ack-ram-tool` has an expired CloudSSO sign-in (`aliyun configure` asks for its sign-in URL, then an account after the browser step), and certificate-only contexts expiring in 3 days and expired yesterday, which the fixture answers with 401. Runs no real CLI. |
| `sign-in-route.py` | Pictures a diagnostic copy on `sign-in-fixture.py` in process, with accessibility trees: plugin review, Overview and Pods notices, the offered command, device code, the list after the fake signs in, the `aliyun` questions, Connections certificate warnings and the expired certificate. |
| `large-fixture.py` | The performance plan's Large workload: 10,000 Kubernetes-shaped Pods across 500 namespaces (sizes are options), paginated lists, a watch changing 100 Pods a second, Deployments and metrics. Writes `selected.kubeconfig` (context `large`). `--demo` (with `--context`) dresses it for the promo and README: 120 namespaces (product areas in four regions), Deployments and ReplicaSets owning Pods with generated suffixes, failures confined to a few workloads, UUIDs, `ghcr.io/example` images, app logs that stream when followed, BackOff events, 20 nodes, and a few top-of-list Pods restarting while a `churn` file exists in the output directory; `demo.json` names the first failing and healthy Pods. |
| `frame-timing.py` | Records a diagnostic copy on `large-fixture.py` with Instruments (Time Profiler, Hangs, Hitches) while it scrolls Pods, idles under updates, changes pages and searches, or (`--attach`) busy logs on the copy `busy-navigation.py` holds; `SUMMARY.md` lists the app's frame updates, hitches, hangs and the longest main-thread work, and marks a scenario without frame updates as not recorded. Brings the window to the front for the run: do not run it while the screen is in use. |
| `tab-motion.py` | Records the work-tab strip of a diagnostic copy on screen (`screencapture -v`) while it selects tabs, and writes a 60 fps contact sheet per switch: the selected pill's travel, the × fades and the labels. The window must be visible; never activates the app. |
| `readme-media.py` | The README's stills (into `docs/media/`): Overview dark and light, a failing Pod's inspector and page and a streaming log reader on `large-fixture.py --demo --context prod-us-east`, and the sign-in sheet on `sign-in-fixture.py`. Each is the window from ScreenCaptureKit (`promo-kit still`). |
| `promo.py` | The promo (1920x1080, 60 fps, no audio, into `native/artifacts/`) and the README hero loop (`docs/media/hero.webp`) on `large-fixture.py --demo --context prod-us-east`. `promo-kit.swift` records each shot from the app's window (ScreenCaptureKit, the window alone even when covered), logs every click and key, and draws the system pointer, click ripples and key caps over it; the cut uses one eased camera move per shot, caption pills, hard cuts and type cards. `--compose-only` re-cuts recorded shots. Needs Screen Recording permission for the terminal. |
| `contrast.py` | WCAG contrast of every stored theme's text and indicator pairs, light and dark. |

Typical run:

```sh
native/scripts/package-tsx-macos --output-dir native/artifacts/review/candidate
python3 native/tools/visual-review/prepare-fixture-app.py --package native/artifacts/review/candidate --output native/artifacts/review/candidate-diagnostic
python3 native/tools/visual-review/visual-fixture.py --output native/artifacts/review/fixture --seconds 1500 &
python3 native/tools/visual-review/composited-route.py --app "native/artifacts/review/candidate-diagnostic/Kithscope UI Fixtures.app" \
  --kubeconfig native/artifacts/review/fixture/selected.kubeconfig --out native/artifacts/review/captures-light-1440 --appearance light
```

In-process `packaged-capture` pictures cannot draw system glass or window
materials, and where views overlap they can draw them in another order than
the window does; use the composited route for anything that involves glass or
stacking.
