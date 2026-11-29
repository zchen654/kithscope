# Owned disposable Kubernetes fixture

This harness operates one local kind node, never a default kubeconfig. Credentials
and ownership state live in ignored `native/artifacts/test-cluster/` (directory
0700, files 0600). Do not copy configs, tokens or raw credential output to reports.

## Install and create

Docker must already be available; the script does not install/reconfigure it.
On macOS arm64 install kind from the [official v0.33.0 release](https://github.com/kubernetes-sigs/kind/releases/tag/v0.33.0):

```sh
mkdir -p .tools/kind-v0.33.0
curl --fail --location --output .tools/kind-v0.33.0/kind.download \
  https://github.com/kubernetes-sigs/kind/releases/download/v0.33.0/kind-darwin-arm64
python3 - <<'PY'
import hashlib
from pathlib import Path
p = Path('.tools/kind-v0.33.0/kind.download')
if hashlib.sha256(p.read_bytes()).hexdigest() != '0c8c7dbe5e23594a198b786c4bc13dacc101fa6196b0cb0b23a1ca44e61f4b4f':
    raise SystemExit('checksum mismatch')
p.chmod(0o755)
p.replace(p.with_name('kind'))
PY
python3 native/scripts/kithscope-test-cluster create
python3 native/scripts/kithscope-test-cluster provision
python3 native/scripts/kithscope-test-cluster identity
python3 native/scripts/kithscope-test-cluster check
python3 native/scripts/kithscope-test-cluster wait-ready
python3 native/scripts/kithscope-test-cluster verify
```

The binary SHA256 was verified from the official release API asset digest. The
node is pinned to the release's Kubernetes 1.37.0 multiarch digest, matching the
installed kubectl 1.37.0. This establishes local compatibility only.

Creation records a random UUID intent before touching Docker. Bootstrap verifies
that UUID on the node and captures its container ID, kube-system UID, config hash,
context and loopback endpoint. Each later mutation rechecks all identities.
An incomplete creation or deleted-cluster tombstone refuses automatic recreation;
do not erase the record or adopt a matching container name. A matched name is insufficient.
The explicit resume below is limited to an existing `creating` intent whose first
attempt never created a node or admin kubeconfig; ready/deleted/partially bootstrapped
identities are refused. It preserves the same immutable name/UUID/configuration.

```sh
# First recover/cache the exact pinned official image using a bounded owned pull.
# No fallback registry, TLS bypass or host runtime/network changes.
python3 - <<'PYTHON'
import runpy
harness = runpy.run_path('native/scripts/kithscope-test-cluster')
harness['run'](['docker', 'pull', '--quiet', harness['IMAGE']])
PYTHON
python3 native/scripts/kithscope-test-cluster resume --uuid RECORDED_CANONICAL_UUID
```

Resume checks the exact project/config/image/name/context/UUID and `creating`
record with no ready-identity fields; persisted kind JSON must match the original
single-node loopback UUID configuration. It verifies the kind binary SHA256 and
cached official RepoDigest, then requires two **successful** Docker inventories
showing no matching name and no node bearing the intent's kind cluster label.
A daemon error is not absence. Existing configs/nodes are never adopted. Bootstrap
then validates the Kubernetes ownership UUID and captures ready identities normally.
The tested recovery UUID on this machine is recorded in the sanitized report;
never remove or recreate its ownership record to circumvent a refusal.

`provision` reapplies workloads and RBAC as well as issuing tokens. **Never use it
for renewal-only authorization.** Token expiry is expected. The separate command
below renews only the three existing read-only accounts; live execution requires
the user's explicit approval for that action:

```sh
python3 native/scripts/kithscope-test-cluster renew-readonly \
  --uuid 0e4fdba0-50bf-4c0a-bc66-8c898ce4c403
```

Renewal verifies the existing cluster/container/config/context/kube-system/node
identity, then all three existing mode0600 JSON kubeconfigs and their token's
service-account name/namespace/UID against the current API identities before the
first TokenRequest. The decoded old JWT supplies an identity comparison, not
authentication or a signature-validation claim. Every config's CA/cluster must
equal the verified admin config; helper/merged/foreign configs are refused.
The full cluster and current SA checks repeat before each24-hour TokenRequest.
Only `inspector`, `namespace-denied` and `list-only` are requested; `editor` is
preserved. No provisioning, workload, RBAC, context or cluster mutation occurs.
Issuance failures leave all existing local credential files intact; successful
issuance publishes each private replacement atomically. Publication of all three
files is not a filesystem transaction; a local IO failure can leave a partial
renewal and must be reported. The server may issue less than the requested24h.

The app should explicitly select `inspector.kubeconfig`, its single kind context,
and namespace `kithscope-lab`. Use admin only through the provisioning harness.
No default kubeconfig is needed, read, merged or rewritten.

## Compatibility-matrix profiles

`KITHSCOPE_TEST_CLUSTER_PROFILE` (`v1.35`, `v1.36`, `v1.37`: the minor versions
upstream supports) selects a
throwaway cluster from kind v0.33.0's pinned node image for that version, with
its own UUID and private state in `native/artifacts/test-cluster-<profile>/`.
Without it the harness and every live test use the long-lived 1.37 cluster
above. The harness never pulls node images; pull a pinned digest first, with
approval. A profile's `create` sets aside only a `deleted` tombstone
(`ownership-<uuid8>.deleted.json`); any other record still refuses. The live
tests read the same variable, take the profile's UUID from
`KITHSCOPE_BACKEND_ACCEPTANCE_UUID`/`KITHSCOPE_TEST_CLUSTER_UUID` (checked against
its record) and use its state. `delete` also removes the node's volumes.

`native/tools/compat-matrix.py --profile v1.36` runs one row: create,
provision, `wait-ready`, `verify`, the read-only and edit journeys, the seven
acceptance suites in two run namespaces, the app's session journey in a third,
each namespace cleaned up, then `delete`. Logs and `summary.json` go to
`native/artifacts/compat-matrix/<profile>/`.

## Synthetic cases

- `healthy`: one Deployment, two log-producing ready containers (`app`, `sidecar`).
- `crashing`: one Deployment with a first-incarnation exit42, then an indefinitely
  streaming current incarnation kept actually unready by an HTTP readiness probe;
  stable previous logs, Pod → ReplicaSet → Deployment ownership, termination and
  readiness-failure Events. See the deterministic lifecycle below.
- `pending`: unsatisfiable node selector with Unschedulable condition/Events.
- `same-name`: stand-alone Pod used for UID replacement correctness.
- `inspector.kubeconfig`: namespaced read-only inspection plus namespace enumeration.
- `namespace-denied.kubeconfig`: same namespaced reads, denied namespace enumeration.
- `list-only.kubeconfig`: namespaced get/list and logs, watch and namespace list denied.
- All app identities are forbidden Pod creation and reads of `kithscope-denied`.
- Metrics are not installed. Never turn unavailable metrics into zero values.

`verify` checks real API pagination, readiness, Pending, UID ownership, factual
YAML, Events and both log instances for every read-only account. Run after the
healthy containers become ready and the crash container restarts at least once.
It deliberately fails if workload readiness is incomplete. It emits only fixture
identity, boolean checks and counts, not kubeconfig contents or log text.
This verifies protocol fixtures, not an integrated native investigation journey.

## Failure injection and cleanup

Coordinate workload changes with native measurements. Do not run creation, image
pulls, provisioning, replacement or deletion during controlled performance trials.
The steady node/runtime and synthetic workload activity must still be recorded.

```sh
# Checks ownership before each delete and create; emits distinct old/new UIDs.
python3 native/scripts/kithscope-test-cluster replace
# Deletes only the recorded container ID after complete ownership verification.
# Retains the tombstone and leaves the shared kind Docker network untouched.
python3 native/scripts/kithscope-test-cluster delete
# Offline safety checks; no Kubernetes or Docker access.
python3 native/test-cluster/test_harness.py
python3 -O native/test-cluster/test_harness.py
python3 native/test-cluster/test_acceptance.py
python3 -O native/test-cluster/test_acceptance.py
python3 native/test-cluster/test_cleanup.py
python3 -O native/test-cluster/test_cleanup.py
```

Do not force-delete resources with ordinary kubectl or infer ownership from a name.
Transport failures, expired watch history, 429, auth failures and delayed generations
should use the adapter's fake-API tests; these fixtures do not claim to manufacture
all those conditions on a real API server. No exec or port-forward is required.

## Historical short-crash readiness attempts (superseded)

The original3-second crash interval exposed a real kubelet history condition:
while the current instance was terminated, `previous=true` sometimes returned
HTTP200 with a kubelet log-retrieval error body instead of application output.
The initial verification failed and that observation is preserved in the report.
The fixture now runs30s before exit42, providing an observable active interval
where a previous terminated instance is still retained. This is a fixture change,
not an adapter error suppression or a Kubernetes history guarantee.

`wait-ready` polls for at most120s: healthy2containers ready; the current30s
fixture Pod running with restartCount>0 and previous termination42; and actual
current-start/previous-failure markers. It fails if those conditions do not occur.
Run `verify` promptly afterwards. The next exit/backoff/GC may change log history;
preserve unavailability honestly. API validation is distinct from the app Service
integration and native investigation journey. No native real-cluster pass is
claimed while the Mac is locked.

## Deterministic previous-exit42 / current-unready lifecycle

The3s and30s repeated-exit fixtures both exposed genuine history-unavailability:
during CrashLoop backoff, previous logs could return HTTP200 with a kubelet
retrieval-error body. A33.31s actual component failure was preserved by the main
agent. Widening the running interval was insufficient; its historical positive
API/service checks remain observations of their recorded interval only.

The current `crashing` Deployment uses a1Mi memory-backed emptyDir and fsGroup65534.
The nonroot, read-only-rootFS container's first incarnation writes a sentinel in
that volume, emits the synthetic failure marker and exits42. The next incarnation
emits a current heartbeat every2s indefinitely. An HTTP readiness probe to its
intentionally unserved65535 port fails: Pod/Container Ready=False, Deployment
unavailable, and actual `Unhealthy` Events remain factual current failures.
There is no liveness probe, restart-loop timer, fabricated status or cluster
configuration change. The Deployment uses Recreate so an old ready rolling-update
Pod cannot coexist indefinitely with the deliberately unready new fixture.

This deliberately tests **previous termination plus current readiness failure**,
not a continuously recurring CrashLoop. The emptyDir survives container restarts
but resets on Pod replacement, so each new Pod repeats the one exit42 lifecycle.
An unexpected later current-container exit is a fixture readiness failure;
`wait-ready` and `verify` require exactly one restart and previous exit42.

`wait-ready` has a120s observable-condition deadline and requires the scenario
label, current running/unready state, restart1, prior exit42, healthy2containers,
actual current/previous markers and a real readiness-probe-failure Event. It does
not treat an HTTP200 error body as log readiness. Current heartbeats recur so
finite tail requests remain valid after the startup line rotates out.
`verify` checks these facts for all three read-only identities. A bounded read-only
stability observation is recorded separately, spanning more than the superseded
30s interval. No native UI, allocator, frame, IME or accessibility acceptance is
implied by this deterministic fixture or the headless component tests.

## Explicit editing fixture identity (daily-use milestone)

Provisioning also creates `editor.kubeconfig`. It has the inspector reads and
namespace enumeration, plus **update only** on `kithscope-lab/Pod/same-name` and
`kithscope-lab/Deployment/healthy`. It cannot create/delete/patch workloads, update
other resources or update a status subresource. Kubernetes RBAC cannot limit Pod
updates to metadata fields; application verification uses only metadata on the
stand-alone Pod and `spec.minReadySeconds` on the healthy Deployment. Existing
`inspector`, `namespace-denied` and `list-only` permissions remain read-only.

The ignored Rust adapter test `owned_cluster_edit_journey` invokes this harness's
full ownership/config/context/loopback guard before every dry-run and real update.
It verifies exact backend dry-run/review/Apply, a Pod metadata edit, Deployment
spec change, stale resourceVersion rejection, read-only identity denial and an
immutable Pod field rejection. Successful edits are restored using new drafts,
not forced updates. It reports only boolean checks and fixture identities.
Coordinate this run with the main agent; never run alongside native measurements.

```sh
python3 native/scripts/kithscope-test-cluster identity
python3 native/scripts/kithscope-test-cluster provision
native/scripts/cargo-local test -p kithscope-kube owned_cluster_edit_journey -- --ignored --nocapture
```

## Backend acceptance preparation and cleanup (requires live approval)

`acceptance.py` prepares one new namespace on the same explicitly selected UUID.
Preparing the harness and passing offline tests do not authorize execution. No
live acceptance action was performed by its implementation tests. After explicit
approval, choose one1–20-character lowercase DNS-safe run ID and pass it on every
command. The complete cleanup path below is offline-tested and still requires
review plus explicit live approval before creation. The following are command
shapes, not instructions to run immediately:

```sh
python3 native/test-cluster/acceptance.py namespace-create --uuid UUID --run-id RUN
python3 native/test-cluster/acceptance.py identity --uuid UUID --run-id RUN
python3 native/test-cluster/acceptance.py ready --uuid UUID --run-id RUN
python3 native/test-cluster/acceptance.py create --uuid UUID --run-id RUN --kind Pod
python3 native/test-cluster/acceptance.py guard-resource --uuid UUID --run-id RUN --kind Pod
python3 native/test-cluster/acceptance.py annotate --uuid UUID --run-id RUN --kind Pod
python3 native/test-cluster/acceptance.py delete --uuid UUID --run-id RUN --kind Pod
python3 native/test-cluster/acceptance.py cleanup --uuid UUID --run-id RUN
```

The live suites in `kithscope-kube` read `KITHSCOPE_BACKEND_ACCEPTANCE_UUID` and
`KITHSCOPE_BACKEND_ACCEPTANCE_RUN`. `owned_backend_acceptance_retained_service_forward`
uses the Pod and `http` Service that `owned_backend_acceptance_workloads_and_sessions`
leaves, so run it after that test in the same run.

The app's own session journey (`kithscope-app`
`owned_run_app_shell_forward_and_replaced_pod`) needs a run holding only the
harness's `fixture-service`, `KITHSCOPE_TEST_CLUSTER_UUID` as well, and the admin
config. The app creates `fixture-pod` and `fixture-statefulset` through New
resource, reserving each just before Create and claiming the UID its tab shows,
and runs `ready` before its reviewed Delete so the replaced Pod's Events stay
traceable. Busybox 1.29's interactive shell crashes on arm64 at the first key,
so the shell containers run bash from kind's cached
`kindest/local-path-helper` image; busybox serves HTTP. Nothing is pulled.

Only `0e4fdba0-50bf-4c0a-bc66-8c898ce4c403` is accepted. One durable run record
under ignored private state prevents a second namespace or automatic retries of
incomplete creation. Existing namespaces are never adopted. Every subsequent
write rechecks the cluster and recorded namespace UID plus owner/run labels.
CLI commands hold a private exclusive journal lock; a concurrent command fails
before starting rather than overwriting another caller's reservations or cleanup.
Creates are POSTs of ten fixed templates (one each ConfigMap, Secret, Pod, Service,
Deployment, StatefulSet, DaemonSet, Job, CronJob and PodDisruptionBudget), with no
arbitrary manifest/input-command facility. Same-name objects cannot be adopted by
apply. Updates/deletes additionally require the recorded resource UID and run
labels; updates carry the current resourceVersion, and deletes send both UID and
resourceVersion preconditions. A conflict or failed/ambiguous outcome never retries.

Containers use only the existing busybox fixture image with `imagePullPolicy:
Never`, one container each,10m/16Mi requests and100m/32Mi limits, nonroot security,
read-only rootfs and no mounted credentials, host mounts or host networking.
Deployments/StatefulSets have one replica, DaemonSets are bounded by the verified
single-node cluster, Jobs have a30s deadline/no retries, and CronJobs are suspended.
The exact templates are checked offline; actual cached-image availability and
runtime conditions remain live prerequisites. These templates are a small bounded
fixture set, not evidence for every acceptance scenario or backend operation.

Namespace creation first checks complete supported discovery without writing.
It durably captures its returned UID before waiting for a complete
inventory containing only `ServiceAccount/default` and `ConfigMap/kube-root-ca.crt`.
Their exact observed UIDs become the automatic baseline; no baseline object is
adopted by name later. Missing/unknown objects or failed discovery leave the
namespace in `baseline-pending`, with no workloads permitted and no automatic
recreation/resume. Baseline capture observes initial system objects; it does not
claim cryptographic proof of their creating controller.

`ready` returns only UUID, run ID, namespace/UID, context, loopback endpoint,
counts and booleans. It verifies the captured endpoint against the immutable
cluster guard and validates a fresh complete namespace inventory. Discovery reads
all served core/group versions and inventories every discovered listable namespaced
GVR (excluding subresources), including unknown GVRs so foreign objects cannot
hide behind the write allowlist. Every page has a stable snapshot RV, unique names,
progressing continuation tokens and no omitted remainder. Discovery must match
again after inventory. Denied/partial discovery, missing expected GVRs, unsupported
list formats (including no snapshot RV), unknown objects, changed baselines and
capacity limits all fail closed. API output is bounded before UTF-8 decoding at
4 MiB per response; inventory is capped at8 MiB,256 object observations,128 GVRs
and8 pages per GVR. Inventory observation has a30s deadline (an already-running
bounded kubectl read may finish after that deadline). Cleanup state stays at most
1 MiB and omits Secret/ConfigMap bodies.
Unknown unlistable namespaced APIs also block inventory. The two explicit
create-only virtual exceptions are core Bindings and LocalSubjectAccessReviews;
they do not provide persistent collections to list or delete.

Before namespace creation, readiness and each create reservation, a bounded
read-only `docker exec RECORDED_CONTAINER_ID ctr -n k8s.io images ls -q` requires
the exact cached busybox fixture image. It never pulls an image or accepts a
same-name replacement container; `ready` emits only a cached-image boolean.

The fixed Rust acceptance journey can reserve a create before submitting its
actual non-dry-run POST and claim its returned UID afterwards:

```sh
python3 native/test-cluster/acceptance.py reserve-resource --uuid UUID --run-id RUN --kind ConfigMap --name fixture-configmap
python3 native/test-cluster/acceptance.py claim-resource --uuid UUID --run-id RUN --kind ConfigMap --name fixture-configmap --uid RETURNED_UID
```

An unresolved reservation blocks readiness and cleanup; it never allows adoption
or an automatic create replay. Once the creating process has exited, the manual
observation it asks for is `release-reservation` (same arguments as
`reserve-resource`): a complete bounded name list must prove the object absent,
and the reservation is marked released, which readiness, cleanup and a new
reservation of that name accept. A present object stays reserved; claim its
UID instead. Before recording a reservation, a complete bounded
`metadata.name` list must prove the exact name absent. A present object is refused
even when its run labels match; denied, failed or partial absence reads leave the
record unchanged. Only the ten fixed fixture names, Job
`fixture-cronjob-now`, ConfigMap `fixture-helm-configmap`, and Helm release-storage
Secrets `sh.helm.release.v1.kithscope-acceptance.v1` through `.v3` can be recorded.
Helm storage alone has a narrow run-label exception: its exact returned UID,
namespace/name, `type: helm.sh/release.v1`, `owner=helm` and
`name=kithscope-acceptance` are required. This recorder cannot enforce each internal
Helm request; the Rust test broker must apply the corresponding write policy.

`cleanup` first inventories everything and verifies every directly recorded
resource UID/run label. Generated ReplicaSets, ControllerRevisions, Pods and Jobs
need run labels plus a controller owner-reference chain rooted in a recorded UID,
including exact group/kind/name/UID. It freezes only this identity/owner evidence
before deleting controllers, then children, with orphan propagation. Fresh
cluster/namespace and target UID/labels/owner checks run before each DELETE;
current UID and resourceVersion are sent as server preconditions. Each deletion
is observed to complete before proceeding. No force, finalizer changes, blind
replay or adoption occurs. A failed/ambiguous cleanup retains its private plan and
requested-delete journal as `cleanup-incomplete` / `failed-no-retry`.

Service children require separate controller evidence. EndpointSlices need the
exact recorded Service UID/controller owner reference, namespace, Service-name
label and `endpointslice-controller.k8s.io` managed-by label. Legacy Endpoints
copy Service run/owner labels and use `endpoint-controller` managed-by, but have
no native UID owner reference. They require that full label set, exact Service
name and a still-observed Service matching the recorded UID before cleanup freezes
their own UID and derived Service association. A replacement Service blocks their
last deletion guard. Service is removed before these exact captured child UIDs;
neither kind is adopted by name alone. The different guarantees follow the
upstream [EndpointSlice controller library](https://github.com/kubernetes/endpointslice/blob/master/utils.go)
and [legacy Endpoints controller](https://github.com/kubernetes/kubernetes/blob/master/pkg/controller/endpoint/endpoints_controller.go).
These source checks do not establish the running cluster's behavior.

After workload cleanup, a second complete inventory must contain only the exact
automatic baseline and factual Events whose referenced name/kind/UID belongs to
the verified run. Events are never individually deleted. A fresh namespace
UID/RV/run-label check precedes its conditioned DELETE. New/foreign/unknown
objects block that DELETE; namespace replacement, partial lists and failed cleanup
remain explicit failures. The final inventory and namespace DELETE are separate
API operations: Kubernetes offers no atomic precondition on all contained resource
collections. A concurrent writer could add an object in that interval. This
residual list-to-delete race is documented, not presented as an atomic global
inventory lock. The harness is intended for the one isolated disposable namespace,
without other writers. The final deletion is observed; incomplete termination
preserves the record and requires inspection rather than force/retry.

All preparation and cleanup operations here use kubectl. They do not themselves
exercise Rust backend services or NSH contracts and cannot establish real-service
acceptance. No live action ran in the offline tests. Real Rust/Helm journeys,
actual cached-image availability, permissions, Kubernetes API compatibility and
successful cleanup still require explicit live approval and real observations.
No RBAC/CRD/storage/node writes, image pulls, monitoring installation,
cordon/drain/evictions, desktop focus or remote publishing are introduced.
