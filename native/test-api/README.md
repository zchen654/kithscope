# Explicit synthetic Kubernetes HTTPS API

This is a Python standard-library protocol fixture, **not a Kubernetes cluster**.
It enables native connection/UI integration while the authorized disposable kind
cluster is blocked by registry networking. Passing this fixture does not establish
real-cluster, managed-auth, performance or native accessibility acceptance.

```sh
# Run from repository root. Keep this owned foreground process alive.
python3 native/test-api/server.py
# A separate shell can verify exact TLS/UUID/PID identity, then later stop it.
python3 native/test-api/control.py status
# Small aggregate lifecycle snapshot; validates the same owned TLS/UUID identity.
python3 native/test-api/control.py stats
python3 native/test-api/control.py stop
# Independent isolated HTTPS tests, no cluster or default kubeconfig access.
python3 native/test-api/test_server.py
```

The server binds only `127.0.0.1` on an OS-selected port (optional `--port`),
prints its PID/UUID/endpoint and writes only ignored `native/artifacts/test-api/`.
An already-live recorded PID prevents another launch. `control.py stop` trusts
the generated CA, verifies the endpoint UUID/PID/source against the ownership
record, checks the process command, sends SIGTERM only to that exact PID, and
requires bounded exit confirmation. Do not stop by broad name search.

OpenSSL creates a two-day project-local development CA and separate localhost
leaf with SAN127.0.0.1/localhost and serverAuth. Its CA is embedded in the generated
kubeconfig; private keys remain ignored and owner-readable. No insecure TLS
flag or system trust/security/network change is used. Restarting regenerates
trust and usually changes the port: reselect/reconnect the explicit connection.

In Kithscope select the absolute path
`native/artifacts/test-api/synthetic.kubeconfig`, context `synthetic`, namespace
`kithscope-lab`. This is the app's network-backed connection path with synthetic
server data, distinct from its internal deterministic fixture mode. Never choose
a default or unrelated kubeconfig. Contexts `namespace-denied`, `list-only`,
`unauthorized` and `rate-limited` provide explicit failure cases.

The API serves:

- Two Deployments, healthy multi-container and failing exit42 Pods, Pending and
  same-name Pods, ReplicaSet → Deployment owner chains, conditions/termination.
- Factual Kubernetes-shaped object GETs for YAML serialization and UID-filtered
  core Events. Data is manufactured and visibly labelled synthetic.
- List pagination (maximum2 objects/page), stable opaque list resourceVersion,
  newline-delimited watch MODIFIED/bookmark events,24s EOF for reconnect/relist.
- Current logs with optional5min follow (1200 lines at4/s) and previous crash
  logs. Previous healthy and Pending logs explicitly fail. No unrelated log
  contents or headers are printed.
- Denied namespace enumeration with permitted namespaced reads, list allowed /
  watch denied,401,429 with Retry-After, missing metrics404. Direct watch/list
  requests with resourceVersion `expired` return410.
- All mutation verbs return403. There is no admin transport, exec or port forward.

At most16 request threads are active; additional sockets are closed. Requests
have bounded URI/header limits and socket timeouts; watches/log output and fixture
collections are bounded. Request statistics are small aggregate counters (no
request bodies, headers or raw log contents), saved at shutdown to ignored
`last-stats.json`. Fixed fixture UID replacement and sophisticated recovery/rate
scenarios remain the adapter's dedicated fake-service tests; this server does not
claim to reproduce Kubernetes scheduling/controllers or every protocol edge case.

Generated fixtures use reserved synthetic image/network strings and contain no
external credentials. The displayed synthetic log timestamps use current UTC;
object timestamps and logical update sequences are explicit fixture values.

## Aggregate session lifecycle evidence

`/_kithscope/stats` returns fixed aggregate counters only: `requests`, `active`,
`peak_active`, `rejected`, `log_requests`, `active_logs`, `watch_requests`,
`active_watches`, and counts by the five known resource kinds. No headers,
credentials, bodies, log lines, object names or per-request history are retained.
`control.py stats` first verifies trusted TLS, UUID, PID, source and process command.
Identity/stats polling increments total requests and its own transient active count;
it does not increment log/watch request totals or create streams.

Take a baseline, open one native log session, then compare snapshots before and
after expanding/collapsing/hiding it: `log_requests` must remain unchanged and
`active_logs` remain one while that bounded stream is live. Stop/Close should
return `active_logs` to zero. Server-side socket closure becomes observable on
a subsequent write (up to about0.5s for logs and2s for watches under ordinary
loopback conditions); use a bounded observation and preserve a failure rather
than assuming immediate cleanup. Natural5min log EOF and24s watch EOF also
reduce active counts; identify whether the UI action or natural stream end
explains each observation. A watch EOF may intentionally cause a new subscription
and increase `watch_requests`. Counters establish server request/connection
behavior only, not client buffer ownership, UI responsiveness or real-cluster
acceptance. Dedicated HTTPS tests verify one log and one watch close cleanly;
there is no load test in this evidence.

## Clean HTTP/TLS stream completion

Responses use HTTP/1.1: finite JSON carries Content-Length; log/watch streams
carry explicit chunk sizes and a final zero chunk on normal completion. Every
response advertises Connection: close. The server sends TLS close_notify with a
bounded0.5s reciprocal-alert wait. A cancelled client cannot hold a worker
indefinitely. Stream exceptions do not emit the final chunk, preserving detectable
truncation rather than converting errors into successful EOF.

The original HTTP/1.0 unframed streams closed the SSL socket without close_notify.
Python's permissive client accepted that end, but the native strict rustls path
reported disconnection after all three previous-log lines. The strict HTTPS
regression now sets suppress_ragged_eofs=False: clean previous-log and one-second
watch completion require framed HTTP and clean TLS EOF, while an intentionally
abrupt/unframed old-style test server must raise SSLEOFError. This proves the
harness defect and correction; native app End/recovery behavior needs its own
post-fix capture. Captured earlier native failures remain valid evidence.

A clean watch still ends after at most24s (honoring a smaller valid timeoutSeconds).
The adapter owns its normal watch-end recovery policy; framing does not suppress
watch errors or alter any adapter code.


## Isolated rate-limit fixture

`rate_limit_server.py` is separate from the persistent synthetic UI server. The
opt-in Rust service regression creates an empty private directory, starts its own
loopback TLS child, verifies its ready record, and kills/waits that exact child
before removing its temporary state. It never reuses the persistent server or any
kubeconfig/cluster. `old` and `new` synthetic contexts distinguish source identity;
`recovery` sends two header-only 429s before returning data, `throttle` always sends
429 with header/body guidance, and `fresh` returns data immediately. Retry hints
are five seconds. Bounded metadata files record counters/timestamps, never tokens
or response/log contents.

```sh
python3 -m unittest discover -s native/test-api -p test_rate_limit_server.py
native/scripts/cargo-local test --locked --offline -p kithscope-app \
  rate_limit_tests::explicit_loopback_rate_limit_recovery_and_cancellation \
  -- --ignored --exact --nocapture
```

The service test uses actual wall time and TLS. Adapter tests separately use a
paused Tokio clock to verify retry minimums/caps, stale-cache recovery and
cancellation. Neither establishes native rendering or Kubernetes compatibility.

## Bounded native pagination checks

`pagination_server.py --state-dir NEW_PRIVATE_EMPTY_DIRECTORY` is the isolated
fixture also used by the gated Rust integration test. A native test may own it
explicitly, select only its generated `synthetic.kubeconfig` / `pagination`
context, and verify trusted TLS/UUID/PID before releasing its fixed gate files.
It exits after180s; each pending page gate has a30s deadline. Do not extend a
failed attempt by reusing its state. No default kubeconfig or cluster is used.

For a fresh run: select namespace `slow`; capture `1 received` with no partial
rows; release `release-slow-page2`; verify both rows. Select `refresh`, verify
`previous-complete`, release `start-refresh`, capture retained rows and progress,
then release `release-refresh-page2`. Select `obsolete`, observe pending page2,
switch to `fresh`, then release `release-obsolete-page2`; require `fresh-confirmed`
from the watch acknowledgement and no obsolete rows. Stop only the recorded,
identity-verified child and confirm its original process handle exits.

Checkpoint16 native evidence: the
data assertions passed; screenshots exposed a focused namespace painted-label
mismatch despite correct AX scope. Alpha namespace paint 18
records an independent internal-fixture reproduction. Neither is a clean overall native
acceptance pass, a real-cluster test or a presentation-latency measurement.
