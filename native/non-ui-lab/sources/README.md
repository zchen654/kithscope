# Owned Git and chart source fixture

Prepared only for primary lab UUID `8221c5d1-9a58-48c5-98ad-1c7771b5cbae`.
Root is the only live actor. This preparation ran local Git/Python and an owned
loopback HTTP server; **no Docker/Kubernetes calls or cluster applies ran**.
Frozen `lab.py` and provider files were not changed.

The runtime is the already selected Linux ARM64 image
`docker.io/library/rust@sha256:e566673f94ee3013baae79d08125b5ca1e66e9be2db8d4e07f2e4f81b5b99807`.
Root's separate image preflight observed Git2.39.5, Python3.11.2 and the Git HTTP
backend. That is a prerequisite observation, not a successful Pod/controller test.
Local protocol checks used installed Apple Git2.54.0 and Python3.14.8.

## Exact assets and endpoints

The reviewed [prepared manifest](prepared/source.yaml) has7 objects: namespaces
`kithscope-nonui-source` and `kithscope-gitops`,3 ConfigMaps,1 Deployment and1 ClusterIP
Service. It includes the exact server code, loose Git objects and deterministic
chart bytes. [SOURCE_INDEX](prepared/SOURCE_INDEX.json) captures object/file/hash
provenance; [ref-change](prepared/ref-change.json) is a guarded change description,
**not** an apply manifest.

- Git: `http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080/repo.git`
- Charts: `http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080/charts`
- Chart: `kithscope-provider-fixture`, version `0.1.0`
- Chart SHA256: `e82bbe3f0d9a11e9da6f2e05d55741e4c0bbc7fe4881a7ad3e861ea2a665ecc1`
- Initial commit (`one`): `f396507bd30d70f9c6c38050bc04faa6913ded34`
- Next commit (`two`): `5697a5c401dccad6f5aa94a24424558a4825f89b`

Both commits and all content-addressed objects are present before installation.
`argo/configmap.yaml` contains only `ConfigMap/kithscope-argo-proof`;
`flux/configmap.yaml` contains only `ConfigMap/kithscope-flux-proof`. Both target
`kithscope-gitops` and carry the primary owner/lab labels. Commit1 has data.value
`one`; commit2 changes both values to `two`, with commit1 as its parent. There are
no Secrets, cluster objects, hooks, accounts or external source dependencies.

The chart has only Chart.yaml, values.yaml and a single ConfigMap template:
`kithscope-flux-helm-proof`, namespace from `.Release.Namespace`, value from
`.Values.value | quote`. Its default is `one`; the same immutable chart supports a
values override to `two`. Archive entries are sorted with zero timestamps/UID/GID,
fixed modes and deterministic gzip metadata; index.yaml has a fixed timestamp,
relative chart URL and exact archive digest. No chart repository server framework
or extra operator is needed.

## Read-only layout and ref change

The bare repository's object/config/HEAD data ConfigMap is immutable. A second,
mutable ConfigMap `kithscope-owned-source-ref` contains only `data.main`, initially
commit1 plus a newline. A projected volume combines those two sources into
`/fixtures/repo.git`, including `refs/heads/main`. **No subPath mount is used**;
ConfigMap updates can propagate through kubelet's atomic projected-volume update.
The server reads refs afresh for every CGI invocation and never changes them.

After root verifies the current lab, ConfigMap UID/resourceVersion/owner labels
and original `data.main`, it may replace only that key with commit2 plus newline.
Use a reviewed original-target mutation or JSON Patch tests for UID,
resourceVersion and old data before replacement. Do not overwrite the immutable
object/server ConfigMaps or recreate the repository. Observe the actual ref update
via the source/controller revision and ConfigMap data. Kubelet and controller
refresh/cache delays are real bounded observations; neither a patch200 nor a local
file update is proof of controller acknowledgement.

Root updates the restrictive Argo AppProject's initially empty sourceRepos to
**only** the Git URL above, then creates an Application using project
`kithscope-non-ui-lab`, path `argo`, destination `kithscope-gitops` and explicit revision.
Flux gets an owned GitRepository and Kustomization path `./flux`, plus the chart
HelmRepository/HelmRelease with an explicit target namespace. Those custom
resources are deliberately not pre-created here. Root must record their actual
conditions, observed revision/generation and rendered data.

## Server bounds and trust

`server.py` exposes only GET `/healthz`, GET the2 fixed chart paths, GET
`/repo.git/info/refs?service=git-upload-pack` and POST
`/repo.git/git-upload-pack`. Receive-pack/push, arbitrary CGI/file paths,
authorization headers, encoded paths, unknown query parameters, chunked/compressed
bodies and unknown Git protocol versions are refused. This intentionally serves
only the selected tiny read-only provider fixture, not a general Git host.

CGI resolves the one owned repository's canonical projected generation once,
then binds routing and its initial working directory to that same repository.
Its process-local `safe.directory` entries are that exact canonical path and
literal `.`: Git2.39's upload-pack child re-enters `.` and compares that spelling
without canonical normalization. The relative entry is confined to this fixed
CGI command and exact owned working directory. There is no wildcard, system/global
Git config, credential forwarding or host configuration write.
The repository is a read-only projected volume. A64Mi emptyDir `/tmp` is the only
writable mount. Git HTTP backend/upload-pack work is in its owned process group;
stdin is capped1MiB, stdout4MiB, diagnostics64KiB, CGI duration10s and final reap2s.
Process-group leader reservation prevents unsafe PID reuse; local macOS zombie-only
handling has the same exact PID/PGID/state-only check as the reviewed lab runner.
A deliberately escaped process group remains outside this trusted-command facility.

At most4 connection threads run with a queue of8, a20s connection lifetime and5s
socket idle timeout. Responses close the connection, disclose no arbitrary stderr
or protocol bodies in logs, and use fixed content types. There is no account,
receive-pack, Git daemon, Gitea, public ingress, host port, host mount or Service
load balancer. Internal HTTP contains only owned public fixture objects; it does
not modify Kithscope's verified Kubernetes TLS transport.

The one nonroot Pod has a read-only root filesystem, no mounted ServiceAccount
credentials, dropped capabilities and RuntimeDefault seccomp. Requests100m CPU /
128Mi memory /16Mi ephemeral storage; limits500m /256Mi /128Mi. These are finite
fixture budgets, not measured production sizing. Root must retain any capacity,
image, HTTP interoperability, permission or provider failures rather than call them
passed because these offline tests pass.

## Root preparation and offline checks

After source review, root can reproduce the exact private artifact once:

```sh
python3 native/non-ui-lab/sources/build.py \
  --output native/artifacts/non-ui-source-20261107-v2
```

Only that fresh dedicated ignored path is accepted. Existing destinations and
symlinks are refused; no Git/user config, workspace repository or cluster is
changed. The private artifact keeps the full bare repository, chart, manifest,
ref-change recipe and source index at0700/0600. Compare its hashes/commit IDs to the
prepared receipt before the separately reviewed root-only apply. A partial builder
failure is retained for inspection; it is not overwritten automatically.

```sh
python3 -W error::ResourceWarning native/non-ui-lab/sources/test_sources.py
python3 -O -W error::ResourceWarning native/non-ui-lab/sources/test_sources.py
```

Eight distinct tests prove actual local CGI Smart HTTP ls-remote/clone/shallow
fetch across both commits, immutable object bytes and denied push, deterministic
chart/index bytes, projected ref layout/budgets, exact safe.directory environment,
body/output/process bounds and finite connection admission. The same checks pass
optimized Python. They do not prove in-cluster Git2.39, Argo/Flux/Helm reconciliation,
volume propagation, network policy or successful cleanup. Root retains those live
receipts and removes custom resources while controllers run before provider/source
teardown or final exact lab-container cleanup.

The first in-cluster source attempt and canonical-only CGI control failed Git
ownership validation. Their original manifest/source are preserved at local
commit `8283f52`, with private artifact `non-ui-source-20261107` and report receipts.
A same-original-Pod read-only CGI control passed only after both per-process
exceptions above were bound to the one canonical repository. Version2 uses a new
immutable `kithscope-owned-source-assets-v2` ConfigMap. Root must create it only after
absence proof and change only the original Deployment's assets volume reference
using UID/resourceVersion/old-reference JSON Patch tests. The old immutable assets
object stays recorded for eventual owned cleanup; no source object is adopted or
silently recreated. A successful read-only CGI control is not yet a controller sync.
