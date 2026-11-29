# Fresh non-UI lab ownership harness

This is a dedicated harness for the two explicitly approved fresh clusters
recorded in a local, ignored `native/artifacts/non-ui-lab/LAB_APPROVAL.json`
(each operator writes their own before a run).
It never reads the old cluster's state/config or changes its shared `kind` network.
Root is the sole live actor. Agents prepare and review source and run offline tests.
**Root must finish independent source review before invoking bootstrap.**

| Role | Immutable UUID | Kind name / context | Nodes | Exact node image |
| --- | --- | --- | --- | --- |
| primary | `8221c5d1-9a58-48c5-98ad-1c7771b5cbae` | `kithscope-nonui-8221c5d1` / `kind-kithscope-nonui-8221c5d1` | control plane + worker | `kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed` |
| secondary | `fb49c8be-4639-4540-a769-c5a3f217d9f1` | `kithscope-nonui-fb49c8be` / `kind-kithscope-nonui-fb49c8be` | control plane | `kindest/node:v1.35.8@sha256:07b2536e30b803ed61d1677a79df6115f798ce64c80f9e22f6ed45afd09323c0` |

Pins come from the [official kind v0.33.0 release](https://github.com/kubernetes-sigs/kind/releases/tag/v0.33.0).
The existing project-local darwin/arm64 kind binary must match SHA256
`0c8c7dbe5e23594a198b786c4bc13dacc101fa6196b0cb0b23a1ca44e61f4b4f`.
The fixed project-local `.tools/kubectl-v1.36.4/kubectl` must match
`c9e4f713d6fee0043a3d835cca13077cda2bc0973840eb9779360df0b5bdfc69`
and report `v1.36.4` / `darwin/arm64`. Its provenance is in the new readiness report.
Kubectl 1.36 remains within one minor of both server pins. No PATH kubectl,
fallback binary/image, automatic pull, tool download or host allocation change
is performed by this harness.

## Private intent and bootstrap

Private state is only ignored `native/artifacts/non-ui-lab-20261107/`, mode0700:
`primary.json`, `secondary.json`, unique `.kubeconfig` files and kind JSON inputs
are mode0600. Symlinked ancestors/files, nonregular files, hard links, wrong modes,
existing role records/configs and competing CLI journal owners are refused.
The approval file's exact digest is bound into the immutable role intent; finalize
that file before bootstrap and preserve it afterwards.

A preflight checks the fresh Docker allocation (at least6 CPUs/8 GiB allocated,
ARM64), the selected cached image's exact RepoDigest and image ID, and successful
inventories proving no planned container names/kind labels/network names exist.
A daemon failure is not absence. The resource floor measures Docker's configured
allocation, **not available free memory or provider resource admission**. Root must
also review current utilization and the finite provider/workload budgets before
bootstrap or sequential installs. The harness changes no Docker/host settings.

Each role first records intent, then creates a unique UUID/lab-labeled bridge
network and captures its returned full ID. Kind receives only that network through
per-process `KIND_EXPERIMENTAL_DOCKER_NETWORK`; there is no shared-network fallback.
Pinned kind [implements this override but calls it experimental/unsupported](https://github.com/kubernetes-sigs/kind/blob/v0.33.0/pkg/cluster/internal/providers/docker/provider.go#L63-L70).
Its actual compatibility still requires the owned live bootstrap. The kind input
has loopback-only API publication, all node UUID/lab labels, exactly the approved
roles/count, and no `extraMounts`/extra host ports. Kind's own required Docker node
runtime and anonymous `/var` volume are infrastructure; the harness adds no host
workspace mounts. Workload/provider manifests need their own bounded/pinned review.

Kind runs with `--retain`: failures preserve owned diagnostics/resources rather
than deleting or recreating an uncertain environment. Before `ready`, the harness
captures/verifies exact container IDs, mount/anonymous-volume identities, network
ID/membership, single explicit context/config SHA, original embedded client/CA
identity, HTTPS loopback endpoint matching the actual published port, kube-system
UID, exact Node names/UIDs/UUID labels and observable initial Node readiness.
Neither config inspection nor launch discovers a default kubeconfig or runs a
credential helper. Output contains identity values only, never credential bodies.

After root's review, the following are **explicit root-operated command shapes**:

```sh
python3 native/non-ui-lab/lab.py preflight --role primary
python3 native/non-ui-lab/lab.py bootstrap --role primary
python3 native/non-ui-lab/lab.py identity --role primary
python3 native/non-ui-lab/lab.py preflight --role secondary
python3 native/non-ui-lab/lab.py bootstrap --role secondary
python3 native/non-ui-lab/lab.py identity --role secondary
```

The node images must already be cached through root's separately recorded pinned
pulls. Preflight/bootstrap never pulls. Bootstrap/cleanup errors retain a durable
`bootstrap-incomplete` or `cleanup-incomplete` / `failed-no-retry` record. No resume,
name adoption, intent clearing, automatic recreation or automatic write retry is
implemented. A partial bootstrap may lack sufficient captured API/container
identity to authorize cleanup; preserve that state for explicit root investigation.
A failed gate is not an owned-live success.

## Guarded lab operations

`guard(role)` rechecks the immutable plan/approval/tool/input/config hashes,
container IDs/names/images/mounts, exact network/membership/ownership, endpoint,
kube-system UID and Node UID/UUID labels. Readiness after bootstrap is not required:
owned node failures may be the deliberate subject of the approved tests, while
identities must still match. API unavailability fails closed.

`guarded-kubectl` rechecks that guard before each command and uses only the pinned
binary with the role's explicit private config/context. Connection, credential,
proxy/TLS/impersonation overrides, config writes, plugin dispatch, remote manifest
URLs/raw authorities and stdin adoption are refused. Prepare pinned manifests as
local files first. CLI output is just success metadata; full API/Secret bodies are
never printed. The Python function returns bounded stdout to its trusted caller
for sanitized evidence if needed.

```sh
python3 native/non-ui-lab/lab.py guarded-kubectl --role primary -- \
  apply -f /absolute/path/to/reviewed-lab-manifest.yaml
```

This is a trusted root/admin test facility, not a sandbox for untrusted commands or
manifests. The whole new lab is the selected target. Provider RBAC/CRDs/storage,
owned-node operations and fixtures remain limited to the separately approved
finite matrix. Actual Rust service journeys must use the original production
clients with these explicit verified connections; the harness does not rewrite
production requests to strengthen their mutation semantics. Root must invoke the
identity guard immediately before each externally orchestrated mutation too.

## Exact cleanup

```sh
python3 native/non-ui-lab/lab.py cleanup --role secondary
python3 native/non-ui-lab/lab.py cleanup --role primary
```

Cleanup begins only from a fully verified `ready` record. It journals each requested
container ID before its DELETE. Workers are removed first, retaining API access to
recheck original kube-system/Node identities immediately before deleting the final
control plane. Every remaining container/mount and exact network endpoint set is
reverified before each removal. Only captured anonymous volumes attached solely to
that exact container can be removed with it; shared/nonanonymous volume evidence
blocks cleanup. No host bind source is deleted.

The last control plane's removal necessarily ends API access. Network cleanup then
uses the immutable private config/input plus exact owned network ID/labels, proven
empty endpoints and successful inventories proving every original container absent.
Only that exact network ID is removed; the shared original kind network and the
other role's network are untouched. Anonymous volumes/container/network absence
are observed; dedicated credentials are removed only if their original hash still
matches. A tombstone retains IDs and requested/completed progress. Unknown outcomes
freeze; no force-retry/finalizer bypass or adoption follows a failure.

Kubernetes/provider collections are not individually force-deleted during cluster
cleanup: they reside only inside these freshly owned disposable node containers.
This does not authorize deleting another cluster merely because its name matches.
The lab has no other writers; checking and deleting are separate Docker/API calls,
so a concurrent administrative writer can still cause a conservative failure.

## Offline verification

```sh
python3 -W error::ResourceWarning native/non-ui-lab/test_lab.py
python3 -O -W error::ResourceWarning native/non-ui-lab/test_lab.py
python3 -m py_compile native/non-ui-lab/lab.py native/non-ui-lab/test_lab.py
```

Docker, kind, kubectl and Kubernetes are always faked by the safety suite. Runner
checks invoke only local Python children. Tests cover both approved plans, unique
private sources/networks, symlink/mode/hardlink refusal, missing image/tool/approval,
name/daemon failures, immutable-ID/UID/labels/config drift, loopback exposure,
uncertain bootstrap/cleanup journals, worker-first exact cleanup, shared volumes,
foreign network endpoints, connection/plugin overrides, exclusive journal ownership,
output/deadline bounds and ambient-config isolation. Offline success is not live
bootstrap, provider/runtime compatibility or production readiness.

The command runner retains the exited group leader with `waitid(WNOWAIT)` until
its original process group is stopped, preventing PID/PGID reuse from directing a
late signal at an unrelated group. It also stops descendants left by a successful
parent. TERM grace and every final reap have deadlines; an unreapable child leaves
an explicit failure. macOS can return EPERM for zombie-only groups: only a bounded
exact-PGID `/bin/ps` check proving all members are zombies permits reaping without
another signal. Live/unknown/changed-UID groups are never silently accepted. This
controls the inherited group of the trusted commands; it is not a sandbox for a
process that deliberately escapes that session/group.
