# Pods Status and Ready from one watch event — 2026-11-26

## Changed

- Cause: a live Pods/Deployments row took its cells from two sources. Status,
  restarts and the rest came from the worker's snapshot (the live rows,
  projected, published by a 16 ms poll). Ready, and a Deployment's updated
  and available counts, were looked up in `kube_view`, which is set first.
  After every watch update, Ready showed the new object beside Status from
  the old one until the snapshot caught up. The gap grows with the list
  (10,000 Pods) and a busy main thread. NSH's reactive cells were not at fault.
- Fix: `replace_rows` takes the readiness and replica maps worked out with
  the rows (`worker::RowFacts`). The worker publishes them in the snapshot
  projected from those rows. The table's cells and the inspector header's
  Deployment ready count read only the snapshot.
- Test: `status_and_ready_follow_the_latest_watch_event_together`
  (`live_lists_tests.rs`). The owned API's legacy Pods watch streams
  `legacy-watch.json` as MODIFIED events. Four consecutive updates of one
  Pod flip it between up and CrashLoopBackOff. Each frame must show Status
  and Ready from one event, ending on the latest.

## Checked

- The new test fails 3 of 3 on the old `workspace.rs` ("Status Running beside
  Ready 1/2") and passes 5 of 5 with the fix.
- `fmt --check` clean; `clippy --workspace --all-targets -D warnings` clean;
  `test --workspace --release`: kithscope-app 580, kithscope-kube 341,
  ui-build 36 pass (27 ignored each in app and kube).
- Packaged diagnostic copies, `large-fixture.py --demo` (loopback only), churn
  sending each state once, dark, Overview then Pods, rows 04508/04529/04550
  read through the accessibility tree about every 67 ms. Before: 3
  mismatched reads in 150, one at each of 6 flips seen ("Running 1/2",
  "CrashLoopBackOff 2/2"). After: 0 in 300 across 12 flips.

## Not verified

- VoiceOver itself, and recording with the promo's screen capture running.
