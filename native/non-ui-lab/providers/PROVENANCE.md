# Pinned provider preparation

These are **prepared, not applied** acceptance fixtures for the approved primary
lab UUID `8221c5d1-9a58-48c5-98ad-1c7771b5cbae`. Root is the only live actor and must
review these files before each sequential stage. No Docker, Kubernetes, kind or
kubectl calls were made during preparation. The old environment and frozen
`lab.py` were not changed.

## Original bytes

The three files in `upstream/` were downloaded by direct public HTTPS on
7 November 2026 and checked against the exact hashes in
`render.py` (`SOURCES`)
**before YAML parsing or changes**. They are preserved byte-for-byte.

| File | Official versioned source | Bytes | SHA256 |
| --- | --- | --- | --- |
| `metrics-server-v0.9.1.yaml` | [metrics-server components](https://github.com/kubernetes-sigs/metrics-server/releases/download/v0.9.1/components.yaml) | 4,330 | `3c7f57cdbee0f57fb0259a150e8f6d6cb4f29d72d1aa5dce8803151dd6d4c2a1` |
| `argocd-core-v3.6.1.yaml` | [Argo Core](https://raw.githubusercontent.com/argoproj/argo-cd/v3.6.1/manifests/core-install.yaml) | 2,079,093 | `0b38189d6e1fd76ef5c3db10355026c48a02020d82bf21a1a1b5ab16dffe4f3c` |
| `flux-v2.10.0.yaml` | [Flux install](https://github.com/fluxcd/flux2/releases/download/v2.10.0/install.yaml) | 383,901 | `a8c838ccd9be5d30eba9df87cd229b7c4eb80c0049fba1bc3b9840829f267f28` |

[Source index](SOURCE_INDEX.json) records source URLs/hashes, exact rendered file
hashes, full object inventories, every removed/added object and a JSON-pointer
patch list with old/new values for each retained vendor object. Original CRD
schemas remain intact; filtering selects CRDs, not schema edits. No object UID,
resourceVersion or managedFields is fabricated. Generated manifests are not the
original upstream bytes.

Every selected image uses the support matrix's exact multiarchitecture index
SHA256; the matching ARM64 descriptors were independently recorded there. These
are digest/architecture pins, not signature or runtime attestations. The renderer
rejects any unreviewed image. Images are external lab tools, not bundled into the
Kithscope application.

## Explicit overlays

Common changes: add primary UUID/lab labels without replacing vendor labels or
selectors; one replica per workload; finite CPU, memory and ephemeral-storage
requests/limits for every main/init container; bounded emptyDir sizes; remove
system-cluster-critical priority so provider Pods do not preempt lab system Pods.
Services remain ClusterIP/headless only; no ingress, host ports, host namespaces,
hostPath, PVC, operator or public load balancer is added.

| File | Objects | Deliberate scope/patches |
| --- | --- | --- |
| `rendered/01-metrics-server.yaml` | 9 | Keep official kube-system namespace, RBAC, Service and APIService; pin image; requests100m/200Mi, limits300m/400Mi; ephemeral128Mi limit and64Mi cert/tmp volume. Strict kubelet certificate verification remains enabled. |
| `rendered/alternatives/01-metrics-server-kind-insecure-kubelet.yaml` | 9 | Mutually exclusive alternative: exactly the strict overlay plus `--kubelet-insecure-tls`. Use only after preserving the real kind kubelet-certificate failure and root's review. |
| `rendered/02-prometheus.yaml` | 4 | Owned standalone Namespace/ConfigMap/Deployment/Service, image3.16.0. One15s self-scrape target; no Kubernetes discovery, remote write, operator, exporters, Grafana or Alertmanager. Requests100m/192Mi, limits500m/512Mi; data emptyDir512Mi; one-hour/128MB retention,16MB WAL segments; query concurrency2,15s timeout,100,000 sample cap. |
| `rendered/03-argocd-core.yaml` | 29 | Add `argocd` Namespace and explicit namespaces/ServiceAccount subjects. Omit all7 ApplicationSet-named objects, including its CRD/controller/RBAC/Service/NetworkPolicy; remove ApplicationSet permissions from retained Role rules. Keep only application-controller, repo-server and Redis workloads. Pin Argo3.6.1 and Redis8.10.1; bound Argo processor/repo/kubectl concurrency through supported existing ConfigMap references. Redis gets64MB maxmemory/allkeys-lru. All original authentication/TLS wiring remains. |
| `rendered/03-argocd-project.yaml` | 1 | Separate owned AppProject after CRDs establish. Only destination `kithscope-gitops` in this cluster and core ConfigMap resources; no cluster resources. **sourceRepos initially empty/deny-all** until root selects exactly the pinned local Git fixture. Do not use the unrestricted default project. |
| `rendered/04-flux.yaml` | 23 | Source1.10.1, kustomize1.10.1 and helm1.7.1 only. Retain8 CRDs belonging to their three API groups, including ExternalArtifact consumed by selected reconcilers; no source-watcher controller. Omit notification/image/source-watcher controllers, SAs, Services, CRDs for unselected groups, webhook policy and critical-pod quota. Prune shared RBAC subjects/rules to selected controllers/groups; preserve official kustomize/helm cluster-admin binding within this fresh lab. Remove events-addr pointing to absent notification controller. Concurrency2 (SSA2), requests100m/64Mi and limits500m/256Mi per controller; source data512Mi/tmp128Mi. |

Argo's application controller and Flux's kustomize/helm retain their upstream
broad lab controller privileges; this is not a production RBAC hardening profile.
The restrictive AppProject constrains the selected Argo fixture, not its controller
ServiceAccount. All installation permissions apply only to the freshly verified
primary cluster.

Argo main-container budgets: application-controller100m/256Mi→1000m/768Mi;
repo-server100m/128Mi→500m/512Mi; Redis50m/64Mi→250m/128Mi. Init containers
50m/64Mi→250m/256Mi. EmptyDirs are128Mi, except repo `var-files`256Mi. These are
proposed finite fixture budgets, not measured requirements. Root must retain any
OOM, copyutil-space or scheduling failure and adjust only with a reviewed bound.
Prometheus retention size/time does not bound head/WAL/temp bytes: the volume,
query and workload caps remain material, as documented by
[Prometheus storage](https://prometheus.io/docs/prometheus/latest/storage/).

## TLS boundary

No Kithscope→Kubernetes TLS setting changes. The metrics-server default upstream
APIService already sets `insecureSkipTLSVerify:true` on the apiserver→metrics-server
hop. The separate optional flag disables only metrics-server→kubelet certificate
verification in this owned kind lab. Neither arrangement establishes end-to-end
provider TLS. Prometheus is plain HTTP behind an internal ClusterIP; production
`through_service` retains the verified Kubernetes API transport. Argo/Flux internal
provider-hop defaults remain those of their pinned manifests.

## Root-operated stage sequence

1. Re-run the fresh primary lab identity guard. Review actual Docker/node utilization
   and budgets; ensure the selected image digests are available through root's
   separately recorded pulls/load operations.
2. Apply **one exact stage file**, never the `upstream/` bundle or the whole rendered
   directory. Use server-side apply with a dedicated field manager: large Argo CRDs
   exceed client-side last-applied annotation budgets. Observe readiness/discovery
   and actual Rust-service evidence before advancing.
3. For Argo, apply Core, wait for `applications.argoproj.io` and
   `appprojects.argoproj.io` to be Established, then apply the separate project.
   Root must create the owned destination namespace and add only the selected local
   repository URL before creating an Application. No repository/source or Application
   is selected by this preparation.
4. For Flux, wait for selected CRDs and all3 controller Deployments; root later
   supplies the pinned owned source/Helm fixture custom resources. No GitRepository,
   Kustomization, HelmRepository or HelmRelease is pre-created here.
5. Delete owned custom resources and observe their rendered children/finalizers while
   the controller still runs. Then remove the exact stage object inventory, including
   cluster-scoped APIService/CRDs/RBAC. Never remove kube-system itself. Confirm
   discovery/provider absence and retained fixture cleanup before the next provider.
   Do not force finalizers or count a successful install as reconciliation proof.

The final cluster harness cleanup is separate. This preparation neither applies nor
removes resources, creates credentials, changes original environment state, or
proves successful live provider behavior.

## Reproduce/verify offline

Python's PyYAML/requests packages were absent. Existing Ruby3.3.11/Psych5.4.0 supplies
`safe_load_stream(aliases:false)`; no dependency installation or new app runtime was
introduced. The renderer checks pins, filters/patches primitive objects, writes YAML
and checks an exact semantic round trip. Renderer and output digests are explicit
in Git/source receipts; no network access occurs when rendering.

```sh
python3 native/non-ui-lab/providers/render.py \
  --owner-uuid 8221c5d1-9a58-48c5-98ad-1c7771b5cbae
python3 native/non-ui-lab/providers/test_render.py
python3 -O native/non-ui-lab/providers/test_render.py
```

Eight distinct tests cover source/output pins, pre-parse tamper rejection, TLS
variant isolation, Prometheus bounds, minimal Argo/project scope, Flux controller/
RBAC filtering, dangerous image/resource/host/public-port refusal and rejection of
secondary/protected ownership. Optimized Python is a second execution of the same
checks, not eight additional tests. Runtime compatibility, positive/negative/stale
provider observations, source fixture trust and cleanup still need root's live
receipts after review.
