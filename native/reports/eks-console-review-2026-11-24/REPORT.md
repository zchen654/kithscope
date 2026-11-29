# EKS console comparison — 2026-11-24

Read-only review of the AWS EKS console's Resources pages (list and detail for
every kind group) on the user-authorized EKS context, compared with Kithscope.
No console action other than navigation was used; no cluster data is recorded here.

## What the console does

- Kind navigator grouped as Workloads, Cluster, Service and networking, Config
  and secrets, Storage, Authentication, Authorization, Policy, Extensions;
  it lists every served built-in type, including admission webhooks/policies,
  Leases, FlowSchemas, ControllerRevisions and DRA types.
- Lists: Deployments/ReplicaSets show Namespace, Pod count and a status
  string; Nodes show instance type, capacity type, compute and usage. Nearly
  every other kind shows only Name and Created.
- Detail pages share one template: a Details key/value grid, the kind's own
  tables (Pods for workloads and Nodes, Endpoints and Ports for Services,
  Rules → Paths per host for Ingresses, Bindings for ClusterRoles, instances for
  CRDs, per-webhook sections with rule tables), Labels and Annotations side by
  side, and an Events table on every page.

## Where Kithscope already leads

Per-kind list columns for ~35 kinds (the console mostly has Name/Created),
health and conditions, relationship map, owned-object events, YAML/schema,
gated Secret/ConfigMap reveal (the console prints ConfigMap values and Pod
environment literals inline), usage, actions.

## Changed

- Generic expanded pages load Related with the Overview, so a ReplicaSet,
  StatefulSet, DaemonSet, Job, Node, Service, Role or ClusterRole page shows
  its Pods, endpoints or bindings in the rail (first ten, All N opens
  Related). The inspector does not make these reads.
- Admission: Mutating/Validating webhooks, Admission policies and bindings are
  in the Cluster group with counts, list columns and laid-out pages (they were
  only reachable under All resource types, and webhook configurations showed
  only metadata because their webhooks sit outside `spec`).
- Nodes list: Instance type and Zone from the well-known labels.
- Review fixes: admission selectors keep `key in (a, b)` as one chip; the
  empty API group reads `core` as in RBAC tables; a rail entry whose related
  list was denied shows the reason (and as a tooltip) instead of a bare role.
- Cost: a ClusterRole or Node page now lists its bindings or Pods on open
  (the same bounded scans Related already ran on demand).

## Checked

- New unit tests: admission columns (kube, 2) and pages (app, 2); Node fixture
  asserts Instance type and Zone; the generic-page test asserts the Overview
  lists a related owner without opening Related.
- Gates: fmt clean; clippy `-D warnings` clean; workspace tests pass
  (kithscope-app 578, kithscope-kube 341, ui-build 36; 27 ignored each as
  before). Package built at `native/artifacts/perf/pkg-eks`.

## Not verified

- Admission pages and the Overview relationships against a real cluster
  (fixture only). No packaged capture of a generic page's rail: the owners
  visual fixture serves no apps API, so its ReplicaSet does not open.
- Not adopted: Annotations as their own card (they stay in Metadata), Events
  inline on Overview (kept as a tab), console-only AWS fields (node group,
  auto repair, Fargate profile).
