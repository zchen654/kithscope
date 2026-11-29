#!/usr/bin/env python3
"""Owned isolated acceptance preparation/cleanup; live approval remains required.

No invocation is authorized by preparing this file. Never reads default kubeconfig.
Only this run's namespace and explicitly recorded, UID-matched fixtures may change.
"""
import argparse
import copy
from contextlib import contextmanager
import fcntl
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import re
import time
from urllib.parse import urlencode

SOURCE = Path(__file__).resolve().parents[1] / "scripts/kithscope-test-cluster"
loader = importlib.machinery.SourceFileLoader("kithscope_owned_harness", str(SOURCE))
spec = importlib.util.spec_from_loader(loader.name, loader)
h = importlib.util.module_from_spec(spec)
loader.exec_module(h)

RUN_LABEL = "kithscope.test/acceptance-run"
IMAGE = "registry.k8s.io/e2e-test-images/busybox:1.29-4"
# Exact GVRs: no RBAC, CRDs, storage, nodes, subresources or arbitrary raw URLs.
RESOURCES = {
    "ConfigMap": ("v1", "configmaps"), "Secret": ("v1", "secrets"),
    "Pod": ("v1", "pods"), "Service": ("v1", "services"),
    "Deployment": ("apps/v1", "deployments"), "StatefulSet": ("apps/v1", "statefulsets"),
    "DaemonSet": ("apps/v1", "daemonsets"), "Job": ("batch/v1", "jobs"),
    "CronJob": ("batch/v1", "cronjobs"), "PodDisruptionBudget": ("policy/v1", "poddisruptionbudgets"),
}
GENERATED = {"ReplicaSet": ("apps/v1", "replicasets"), "ControllerRevision": ("apps/v1", "controllerrevisions"),
             "EndpointSlice": ("discovery.k8s.io/v1", "endpointslices"), "Endpoints": ("v1", "endpoints")}
BASELINE = {"ServiceAccount/default", "ConfigMap/kube-root-ca.crt"}
BASELINE_GVRS = {"ServiceAccount/default": ("v1", "serviceaccounts"), "ConfigMap/kube-root-ca.crt": ("v1", "configmaps")}
MAX_API_BYTES = 4 * 1024 * 1024
MAX_INVENTORY_BYTES = 8 * 1024 * 1024
MAX_INVENTORY_OBJECTS = 256
MAX_GVRS = 128
MAX_PAGES = 8
MAX_READ_SECONDS = 30
MAX_GENERATED_HISTORY = 128
GENERATED_PARENTS = {"ReplicaSet": {"Deployment"}, "ControllerRevision": {"StatefulSet", "DaemonSet"},
                     "Pod": {"ReplicaSet", "StatefulSet", "DaemonSet", "Job"}, "Job": {"CronJob"}}


def run_identity(run_id):
    h.require(isinstance(run_id, str) and re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,18}[a-z0-9])?", run_id),
              "run-id must be1-20 lowercase DNS-safe characters")
    return "kithscope-backend-acceptance-" + run_id


def record_path(run_id):
    run_identity(run_id)
    return h.STATE / ("acceptance-" + run_id + ".json")


def save(run):
    text = json.dumps(run, indent=2) + "\n"
    h.require(len(text.encode("utf-8")) <= 1024 * 1024, "acceptance ownership record exceeds1MiB bound")
    h.private_write(record_path(run["run_id"]), text)


def metadata(run, name):
    return dict(name=name, namespace=run["namespace"], labels={h.LABEL: run["uuid"], RUN_LABEL: run["run_id"]})


def ownership(run, obj):
    meta = obj["metadata"]
    h.require(meta.get("namespace", run["namespace"]) == run["namespace"]
              and meta.get("labels", {}).get(h.LABEL) == run["uuid"]
              and meta.get("labels", {}).get(RUN_LABEL) == run["run_id"]
              and not meta.get("deletionTimestamp"), "resource run ownership changed")


def namespace_guard(r, run):
    ns = json.loads(h.kubectl(r, "get", "namespace", run["namespace"], "-o", "json"))
    ownership(run, ns)
    h.require(ns["metadata"]["name"] == run["namespace"]
              and ns["metadata"]["uid"] == run["namespace_uid"], "acceptance namespace UID changed")
    return ns


def load(expected_uuid, run_id, statuses=("ready",)):
    r = h.selected_guard(expected_uuid)
    h.private_state()
    path = record_path(run_id)
    h.private_file(path)
    run = json.loads(path.read_text())
    h.require(run["status"] in statuses and run["uuid"] == r["uuid"]
              and run["namespace"] == run_identity(run_id) and run["run_id"] == run_id
              and run["context"] == r["context"] and run["endpoint"] == r["endpoint"]
              and run["kube_system_uid"] == r["kube_system_uid"],
              "acceptance run identity mismatch or incomplete creation")
    namespace_guard(r, run)
    return r, run


def path_for(run, kind, name=None):
    h.require(kind in RESOURCES, "resource kind is not acceptance-allowed")
    version, resource = RESOURCES[kind]
    prefix = "/api/" if version == "v1" else "/apis/"
    result = prefix + version + "/namespaces/" + run["namespace"] + "/" + resource
    if name is not None:
        h.require(re.fullmatch(r"[a-z0-9][a-z0-9-]{0,62}", name), "invalid resource name")
        result += "/" + name
    return result


def finished(path):
    """An earlier run whose owned namespace was deleted and whose cleanup completed."""
    if path.is_symlink() or not path.is_file():
        return False
    try:
        run = json.loads(path.read_text())
    except (OSError, ValueError):
        return False
    return run.get("status") == "deleted" and (run.get("cleanup") or {}).get("phase") == "complete"


def create_namespace(expected_uuid, run_id):
    r = h.selected_guard(expected_uuid)
    cached_image(r)
    h.private_state()
    namespace = run_identity(run_id)
    path = record_path(run_id)
    h.require(not path.exists() and not path.is_symlink(), "run record exists; never retry/adopt an incomplete run")
    h.require(all(finished(p) for p in h.STATE.glob("acceptance-*.json")),
              "one acceptance namespace at a time; an earlier run record is not deleted and cleaned up")
    existing = h.kubectl(r, "get", "namespace", namespace, "--ignore-not-found", "-o", "json")
    h.require(not existing.strip(), "namespace already exists; refusing adoption")
    discover(r)  # Reject unsupported/partial discovery before the first namespace write.
    run = dict(uuid=r["uuid"], run_id=run_id, namespace=namespace, context=r["context"], endpoint=r["endpoint"],
               kube_system_uid=r["kube_system_uid"], status="creating", resources={})
    save(run)  # Unknown outcomes remain incomplete, never guessed/recreated.
    obj = dict(apiVersion="v1", kind="Namespace", metadata=metadata(run, namespace))
    del obj["metadata"]["namespace"]
    h.selected_guard(expected_uuid)  # Immediately before this single namespace create.
    created = json.loads(h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"],
                                "--request-timeout=30s", "create", "-f", "-", "-o", "json"],
                               data=json.dumps(obj)).stdout)
    ownership(run, created)
    h.require(created["metadata"]["name"] == namespace and bool(created["metadata"]["uid"]), "created namespace identity mismatch")
    run.update(status="baseline-pending", namespace_uid=created["metadata"]["uid"], reservations={})
    save(run)
    # Capture exact automatic object UIDs before any workload is allowed. Failed
    # or partial capture retains the original namespace UID and incomplete state.
    run["baseline"] = capture_baseline(r, run)
    run["status"] = "ready"
    save(run)
    print(json.dumps(dict(namespace=namespace, uid=run["namespace_uid"], created=True)))


def fixture(run, kind):
    """One bounded known template per kind. No supplied manifest or arbitrary command."""
    h.require(kind in RESOURCES, "resource kind is not acceptance-allowed")
    version, _ = RESOURCES[kind]
    name = "fixture-" + kind.lower()
    labels = metadata(run, name)["labels"]
    labels["kithscope.test/fixture"] = kind.lower()
    pod = dict(automountServiceAccountToken=False, restartPolicy="Always",
               securityContext=dict(runAsNonRoot=True, runAsUser=65534, fsGroup=65534),
               containers=[dict(name="app", image=IMAGE, imagePullPolicy="Never",
                                command=["sh", "-c", "while true; do echo kithscope-acceptance; sleep 2; done"],
                                resources=dict(requests=dict(cpu="10m", memory="16Mi"), limits=dict(cpu="100m", memory="32Mi")),
                                securityContext=dict(allowPrivilegeEscalation=False, readOnlyRootFilesystem=True,
                                                     capabilities=dict(drop=["ALL"]), seccompProfile=dict(type="RuntimeDefault")))])
    template = dict(metadata=dict(labels=labels), spec=pod)
    obj = dict(apiVersion=version, kind=kind, metadata=metadata(run, name))
    obj["metadata"]["labels"] = labels
    if kind == "ConfigMap":
        obj["data"] = {"synthetic": "kithscope-acceptance"}
    elif kind == "Secret":
        obj.update(type="Opaque", stringData={"synthetic": "not-a-real-credential"})
    elif kind == "Service":
        obj["spec"] = dict(type="ClusterIP", selector=dict(labels, **{"kithscope.test/fixture": "pod"}), ports=[dict(name="synthetic", port=8080, targetPort=8080)])
    elif kind == "Pod":
        obj["spec"] = pod
    elif kind == "PodDisruptionBudget":
        obj["spec"] = dict(minAvailable=0, selector=dict(matchLabels=labels))
    elif kind in ("Deployment", "StatefulSet", "DaemonSet"):
        obj["spec"] = dict(selector=dict(matchLabels=labels), template=template)
        if kind != "DaemonSet":
            obj["spec"]["replicas"] = 1
        if kind == "StatefulSet":
            obj["spec"]["serviceName"] = "fixture-service"
    else:
        pod["restartPolicy"] = "Never"
        pod["containers"][0]["command"] = ["sh", "-c", "echo kithscope-acceptance-job"]
        job = dict(template=template, backoffLimit=0, activeDeadlineSeconds=30, ttlSecondsAfterFinished=300)
        if kind == "Job":
            obj["spec"] = job
        else:
            obj["spec"] = dict(schedule="0 0 1 1 *", suspend=True, concurrencyPolicy="Forbid",
                               successfulJobsHistoryLimit=1, failedJobsHistoryLimit=1, jobTemplate=dict(metadata=dict(labels=labels), spec=job))
    return obj


def resource_guard(expected_uuid, run_id, kind):
    r, run = load(expected_uuid, run_id)
    name = fixture(run, kind)["metadata"]["name"]
    key = kind + "/" + name
    h.require(key in run["resources"], "resource is not recorded for this run")
    obj = json.loads(h.kubectl(r, "get", "--raw", path_for(run, kind, name)))
    ownership(run, obj)
    h.require(obj["kind"] == kind and obj["metadata"]["name"] == name
              and obj["metadata"]["namespace"] == run["namespace"]
              and obj["metadata"]["uid"] == run["resources"][key], "resource UID changed")
    return r, run, obj


def create_fixture(expected_uuid, run_id, kind):
    r, run = load(expected_uuid, run_id)
    obj = fixture(run, kind)
    key = kind + "/" + obj["metadata"]["name"]
    h.require(key not in run["resources"] and len(run["resources"]) < len(RESOURCES), "fixture already recorded or resource bound reached")
    # Build the fixed body first, then repeat ownership immediately before POST.
    r, checked = load(expected_uuid, run_id)
    h.require(checked == run, "acceptance record changed before fixture creation")
    reserve_resource(expected_uuid, run_id, kind, obj["metadata"]["name"])
    r, run = load(expected_uuid, run_id)
    # POST refuses any existing same-name object atomically; there is no apply/adoption.
    created = json.loads(h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"],
                               "--request-timeout=30s", "create", "--raw", path_for(run, kind), "-f", "-"],
                              data=json.dumps(obj)).stdout)
    ownership(run, created)
    h.require(created["kind"] == kind and created["metadata"]["name"] == obj["metadata"]["name"]
              and bool(created["metadata"]["uid"]), "created fixture identity mismatch")
    claim_resource(expected_uuid, run_id, kind, obj["metadata"]["name"], created["metadata"]["uid"])
    print(json.dumps(dict(resource=key, uid=created["metadata"]["uid"], created=True)))


def annotate_fixture(expected_uuid, run_id, kind):
    """Minimal real conflict-safe update; no unconstrained patch or workload mutation."""
    r, run, obj = resource_guard(expected_uuid, run_id, kind)
    obj = copy.deepcopy(obj)
    obj["metadata"].setdefault("annotations", {})["kithscope.test/acceptance-observed"] = run_id
    path = path_for(run, kind, obj["metadata"]["name"])
    r, _, latest = resource_guard(expected_uuid, run_id, kind)
    h.require(latest["metadata"]["resourceVersion"] == obj["metadata"]["resourceVersion"],
              "resource changed before update; review again")
    # PUT carries the checked UID and server resourceVersion; conflicts never retry.
    h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"], "--request-timeout=30s",
           "replace", "--raw", path, "-f", "-"], data=json.dumps(obj))
    print(json.dumps(dict(resource=kind + "/" + obj["metadata"]["name"], annotated=True)))


def delete_fixture(expected_uuid, run_id, kind):
    r, run, obj = resource_guard(expected_uuid, run_id, kind)
    # Orphan prevents implicit deletion of unverified dependent objects. Generated
    # children remain for separately verified cleanup; never broad-delete a namespace.
    options = dict(apiVersion="v1", kind="DeleteOptions", propagationPolicy="Orphan",
                   gracePeriodSeconds=5, preconditions=dict(uid=obj["metadata"]["uid"], resourceVersion=obj["metadata"]["resourceVersion"]))
    r, _, latest = resource_guard(expected_uuid, run_id, kind)
    h.require(latest["metadata"]["resourceVersion"] == obj["metadata"]["resourceVersion"],
              "resource changed before deletion; review again")
    h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"], "--request-timeout=30s",
           "delete", "--raw", path_for(run, kind, obj["metadata"]["name"]), "-f", "-"], data=json.dumps(options))
    # Keep the original UID tombstone. Never recreate or adopt this name on a retry.
    print(json.dumps(dict(resource=kind + "/" + obj["metadata"]["name"], deletion_requested=True)))


def allowed_name(kind, name):
    h.require(kind in RESOURCES, "resource kind is not acceptance-allowed")
    allowed = {"fixture-" + kind.lower()}
    if kind == "Job":
        allowed.add("fixture-cronjob-now")
    if kind == "ConfigMap":
        allowed.update(("fixture-helm-configmap", "fixture-configmap-recovery"))
    if kind == "Secret":
        allowed.update("sh.helm.release.v1.kithscope-acceptance.v" + str(revision) for revision in range(1, 4))
    h.require(name in allowed, "resource name is not in the fixed acceptance set")


def helm_storage(obj):
    meta = obj["metadata"]
    return (obj["kind"] == "Secret" and re.fullmatch(r"sh\.helm\.release\.v1\.kithscope-acceptance\.v[1-3]", meta["name"])
            and obj.get("type") == "helm.sh/release.v1"
            and meta.get("labels", {}).get("owner") == "helm"
            and meta.get("labels", {}).get("name") == "kithscope-acceptance")


def resource_ownership(run, obj, *, terminating=False):
    if obj["kind"] == "EndpointSlice":
        meta = obj["metadata"]
        labels = meta.get("labels", {})
        service = labels.get("kubernetes.io/service-name", "")
        service_uid = run["resources"].get("Service/" + service)
        saved = run.get("cleanup", {}).get("verified", {}).get(canonical(obj), {})
        owners = meta.get("ownerReferences", [])
        if not owners and saved.get("metadata", {}).get("uid") == meta["uid"]:
            owners = saved["metadata"].get("ownerReferences", [])
        h.require((obj["apiVersion"], obj["resource"]) == GENERATED["EndpointSlice"]
                  and meta.get("namespace") == run["namespace"] and bool(service_uid)
                  and labels.get("endpointslice.kubernetes.io/managed-by") == "endpointslice-controller.k8s.io"
                  and len(owners) == 1 and owners[0].get("apiVersion") == "v1" and owners[0].get("kind") == "Service"
                  and owners[0].get("name") == service and owners[0].get("uid") == service_uid and owners[0].get("controller") is True,
                  "EndpointSlice Service UID/controller ownership changed")
        h.require(labels.get(h.LABEL, run["uuid"]) == run["uuid"] and labels.get(RUN_LABEL, run["run_id"]) == run["run_id"],
                  "EndpointSlice has foreign run labels")
        h.require(terminating or not meta.get("deletionTimestamp"), "EndpointSlice is terminating")
    elif helm_storage(obj):
        h.require(obj["metadata"].get("namespace") == run["namespace"], "Helm storage namespace changed")
        h.require(terminating or not obj["metadata"].get("deletionTimestamp"), "Helm storage is terminating")
    else:
        checked = copy.deepcopy(obj)
        if terminating:
            checked["metadata"].pop("deletionTimestamp", None)
        ownership(run, checked)


def reserve_resource(expected_uuid, run_id, kind, name):
    allowed_name(kind, name)
    r, run = load(expected_uuid, run_id)
    cached_image(r)
    key = kind + "/" + name
    released = run.setdefault("reservations", {}).get(key) == {"state": "released"}
    h.require(key not in run["resources"] and (key not in run["reservations"] or released),
              "resource already reserved or recorded; never retry/adopt a create")
    h.require(len(run["reservations"]) < 16, "acceptance resource reservation bound reached")
    descriptor = dict(apiVersion=RESOURCES[kind][0], resource=RESOURCES[kind][1], kind=kind)
    # Prove absence using a complete, bounded metadata.name list. Only a later
    # successful CREATE response may supply the UID claim; matching labels on an
    # already-present object are never an adoption grant.
    h.require(not list_resource(r, run, descriptor, name=name), "resource already exists; refusing reservation/adoption")
    run["reservations"][key] = {"state": "reserved"}
    save(run)
    print(json.dumps(dict(resource=key, reserved=True)))


def release_reservation(expected_uuid, run_id, kind, name):
    """The manual observation an unresolved reservation asks for: run only once
    the creating process has exited. A complete bounded name list must prove the
    object absent; anything present stays reserved and blocks cleanup."""
    allowed_name(kind, name)
    r, run = load(expected_uuid, run_id)
    key = kind + "/" + name
    h.require(run.get("reservations", {}).get(key) == {"state": "reserved"}
              and key not in run["resources"], "resource has no unresolved original create reservation")
    descriptor = dict(apiVersion=RESOURCES[kind][0], resource=RESOURCES[kind][1], kind=kind)
    h.require(not list_resource(r, run, descriptor, name=name), "reserved resource exists; claim its UID instead")
    run["reservations"][key] = {"state": "released"}
    save(run)
    print(json.dumps(dict(resource=key, released=True)))


def claim_resource(expected_uuid, run_id, kind, name, uid):
    allowed_name(kind, name)
    h.require(isinstance(uid, str) and 0 < len(uid) <= 128, "returned resource UID required")
    r, run = load(expected_uuid, run_id)
    key = kind + "/" + name
    h.require(run.get("reservations", {}).get(key) == {"state": "reserved"}
              and key not in run["resources"], "resource has no unresolved original create reservation")
    obj = read_api(r, resource_path(run, dict(apiVersion=RESOURCES[kind][0], resource=RESOURCES[kind][1], kind=kind), name))
    h.require(obj.get("kind") == kind and obj["metadata"].get("name") == name
              and obj["metadata"].get("namespace") == run["namespace"]
              and obj["metadata"].get("uid") == uid, "returned create UID does not match current resource")
    resource_ownership(run, obj)
    run["resources"][key] = uid
    run["reservations"][key] = {"state": "claimed", "uid": uid}
    save(run)
    print(json.dumps(dict(resource=key, uid=uid, claimed=True)))


def read_api(r, path):
    text = h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"],
                  "--request-timeout=15s", "get", "--raw", path], max_stdout_bytes=MAX_API_BYTES).stdout
    h.require(len(text.encode("utf-8")) <= MAX_API_BYTES, "API response exceeds inventory byte bound")
    obj = json.loads(text)
    h.require(isinstance(obj, dict), "API response is not a JSON object")
    return obj


def group_version(value):
    h.require(isinstance(value, str) and re.fullmatch(r"(?:[a-z0-9][a-z0-9.-]{0,252}/)?v[0-9][a-z0-9]{0,30}", value),
              "invalid discovery group/version")
    return value


def resource_path(run, descriptor, name=None):
    version = group_version(descriptor["apiVersion"])
    resource = descriptor["resource"]
    h.require(re.fullmatch(r"[a-z][a-z0-9.-]{0,252}", resource), "invalid discovery resource")
    path = ("/api/" if "/" not in version else "/apis/") + version + "/namespaces/" + run["namespace"] + "/" + resource
    if name is not None:
        h.require(re.fullmatch(r"[a-z0-9][a-z0-9.-]{0,252}", name), "invalid discovered object name")
        path += "/" + name
    return path


def discover(r):
    core, groups = read_api(r, "/api"), read_api(r, "/apis")
    h.require(core.get("kind") == "APIVersions" and isinstance(core.get("versions"), list) and core["versions"],
              "incomplete core API discovery")
    h.require(groups.get("kind") == "APIGroupList" and isinstance(groups.get("groups"), list), "incomplete API group discovery")
    versions = list(core["versions"])
    h.require(len(groups["groups"]) <= MAX_GVRS, "API group bound exceeded")
    for group in groups["groups"]:
        h.require(isinstance(group.get("versions"), list) and group["versions"], "incomplete API group versions")
        for version in group["versions"]:
            value = group_version(version["groupVersion"])
            h.require(value.startswith(group["name"] + "/"), "API group identity mismatch")
            versions.append(value)
    h.require(len(versions) <= MAX_GVRS and len(versions) == len(set(versions)), "duplicate or excessive API versions")
    descriptors = []
    for version in versions:
        version = group_version(version)
        path = ("/apis/" if "/" in version else "/api/") + version
        listing = read_api(r, path)
        h.require(listing.get("kind") == "APIResourceList" and listing.get("groupVersion") == version
                  and isinstance(listing.get("resources"), list), "partial or mismatched API resource discovery")
        for resource in listing["resources"]:
            h.require(isinstance(resource.get("namespaced"), bool) and isinstance(resource.get("verbs"), list),
                      "invalid API resource discovery")
            if resource["namespaced"] and "/" not in resource["name"] and "list" in resource["verbs"]:
                descriptor = dict(apiVersion=version, resource=resource["name"], kind=resource["kind"])
                resource_path({"namespace": "validation"}, descriptor)
                h.require(re.fullmatch(r"[A-Za-z][A-Za-z0-9]{0,63}", descriptor["kind"]), "invalid discovered kind")
                descriptors.append(descriptor)
            elif resource["namespaced"] and "/" not in resource["name"]:
                h.require((version, resource["name"]) in {("v1", "bindings"), ("authorization.k8s.io/v1", "localsubjectaccessreviews")}
                          and set(resource["verbs"]) <= {"create"}, "unknown unlistable namespaced API blocks inventory")
    h.require(len(descriptors) <= MAX_GVRS and len({(d["apiVersion"], d["resource"]) for d in descriptors}) == len(descriptors),
              "duplicate or excessive discovered resources")
    needed = {(version, resource) for version, resource in [*RESOURCES.values(), *GENERATED.values(), ("v1", "serviceaccounts")]}
    h.require(needed <= {(d["apiVersion"], d["resource"]) for d in descriptors}, "required acceptance GVR missing from complete discovery")
    return sorted(descriptors, key=lambda d: (d["apiVersion"], d["resource"]))


def object_identity(obj, descriptor, run):
    # Typed Kubernetes lists omit per-item TypeMeta. The caller has already
    # validated the outer List against this complete-discovery descriptor.
    obj = dict(obj)
    obj.setdefault("apiVersion", descriptor["apiVersion"])
    obj.setdefault("kind", descriptor["kind"])
    meta = obj["metadata"]
    h.require(obj.get("apiVersion") == descriptor["apiVersion"] and obj.get("kind") == descriptor["kind"]
              and meta.get("namespace") == run["namespace"] and isinstance(meta.get("name"), str)
              and isinstance(meta.get("uid"), str) and 0 < len(meta["uid"]) <= 128
              and isinstance(meta.get("resourceVersion"), str) and bool(meta["resourceVersion"]), "invalid inventory object identity")
    resource_path(run, descriptor, meta["name"])
    identity = dict(apiVersion=descriptor["apiVersion"], resource=descriptor["resource"], kind=descriptor["kind"],
                    metadata={key: copy.deepcopy(meta[key]) for key in ("name", "namespace", "uid", "resourceVersion", "labels", "ownerReferences", "deletionTimestamp") if key in meta})
    # Never retain Secret/ConfigMap bodies in cleanup state or output.
    if descriptor["kind"] == "Secret":
        identity["type"] = obj.get("type")
    if descriptor["kind"] == "Event":
        identity["involvedObject"] = copy.deepcopy(obj.get("involvedObject", obj.get("regarding", {})))
    return identity


def list_resource(r, run, descriptor, *, name=None, budget=None):
    budget = budget if budget is not None else {"objects": 0, "bytes": 0, "deadline": time.monotonic() + MAX_READ_SECONDS}
    token, seen_tokens, items, version = "", set(), [], None
    names = set()
    for _ in range(MAX_PAGES):
        h.require(time.monotonic() < budget["deadline"], "inventory observation deadline exceeded")
        query = dict(limit="64")
        if token:
            query["continue"] = token
        if name is not None:
            query["fieldSelector"] = "metadata.name=" + name
        page = read_api(r, resource_path(run, descriptor) + "?" + urlencode(query))
        h.require(page.get("apiVersion") == descriptor["apiVersion"]
                  and page.get("kind") == descriptor["kind"] + "List", "resource list TypeMeta does not match discovered GVR")
        budget["bytes"] += len(json.dumps(page).encode("utf-8"))
        h.require(budget["bytes"] <= MAX_INVENTORY_BYTES and isinstance(page.get("items"), list), "incomplete or oversized resource list")
        meta = page.get("metadata", {})
        h.require(isinstance(meta.get("resourceVersion"), str) and meta["resourceVersion"], "list has no snapshot resourceVersion")
        h.require(version is None or version == meta["resourceVersion"], "list snapshot changed between pages")
        version = meta["resourceVersion"]
        for obj in page["items"]:
            identity = object_identity(obj, descriptor, run)
            key = identity["metadata"]["name"]
            h.require(key not in names and (name is None or key == name), "duplicate or unfiltered inventory object")
            names.add(key)
            budget["objects"] += 1
            h.require(budget["objects"] <= MAX_INVENTORY_OBJECTS, "inventory object bound exceeded")
            items.append(identity)
        token = meta.get("continue", "") or ""
        h.require(isinstance(token, str) and len(token) <= 4096, "invalid continuation token")
        if not token:
            h.require(meta.get("remainingItemCount", 0) in (None, 0), "list claims omitted remaining objects")
            return items
        h.require(token not in seen_tokens, "repeated continuation token")
        seen_tokens.add(token)
    raise RuntimeError("inventory pagination incomplete at page bound")


def canonical(obj):
    version = obj["apiVersion"]
    group = version.split("/", 1)[0] if "/" in version else "core"
    return group + "/" + obj["resource"] + "/" + obj["metadata"]["name"]


def inventory(r, run):
    before = discover(r)
    budget = dict(objects=0, bytes=0, deadline=time.monotonic() + MAX_READ_SECONDS)
    objects = {}
    for descriptor in before:
        for obj in list_resource(r, run, descriptor, budget=budget):
            key = canonical(obj)
            if key in objects:
                prior = objects[key]
                h.require(prior["kind"] == obj["kind"] and prior["metadata"] == obj["metadata"],
                          "served versions disagree on resource identity")
            else:
                objects[key] = obj
    h.require(discover(r) == before, "API discovery changed during namespace inventory")
    return objects


def capture_baseline(r, run):
    deadline = time.monotonic() + 15
    while True:
        objects = inventory(r, run)
        by_name = {obj["kind"] + "/" + obj["metadata"]["name"]: obj for obj in objects.values()}
        h.require(set(by_name) <= BASELINE, "unexpected object before automatic baseline capture")
        h.require(len(by_name) == len(objects) and all((obj["apiVersion"], obj["resource"]) == BASELINE_GVRS[key]
                  for key, obj in by_name.items()), "automatic baseline GVR collision")
        if set(by_name) == BASELINE:
            h.require(all((obj["apiVersion"], obj["resource"]) == BASELINE_GVRS[key] for key, obj in by_name.items()),
                      "automatic baseline GVR mismatch")
            h.require(all(not obj["metadata"].get("deletionTimestamp") and not obj["metadata"].get("ownerReferences")
                          for obj in by_name.values()), "automatic baseline is terminating or unexpectedly owned")
            return {key: obj["metadata"]["uid"] for key, obj in by_name.items()}
        h.require(time.monotonic() < deadline, "automatic namespace baseline did not become observable")
        time.sleep(0.1)


def historical_identities(run):
    """Validate original UID/owner-chain proofs without granting name adoption."""
    history = run.get("observed_generated", {})
    h.require(isinstance(history, dict) and len(history) <= MAX_GENERATED_HISTORY,
              "verified generated UID history exceeds128 entries")
    known = {uid: key for key, uid in run["resources"].items()}
    pending = dict(history)
    while pending:
        progressed = False
        for uid, obj in list(pending.items()):
            meta, kind = obj["metadata"], obj["kind"]
            h.require(uid == meta["uid"] and uid not in run["resources"].values()
                      and meta.get("namespace") == run["namespace"], "historical generated UID identity changed")
            allowed = dict(RESOURCES, **GENERATED)
            h.require(kind in GENERATED_PARENTS or kind in ("EndpointSlice", "Endpoints"), "unsupported generated UID history kind")
            h.require((obj["apiVersion"], obj["resource"]) == allowed[kind], "historical generated GVR mismatch")
            resource_ownership(run, obj, terminating=True)
            if kind in GENERATED_PARENTS:
                owners = meta.get("ownerReferences", [])
                if not (len(owners) == 1 and owners[0].get("controller") is True
                        and owners[0].get("kind") in GENERATED_PARENTS[kind]
                        and known.get(owners[0].get("uid")) == owners[0].get("kind", "") + "/" + owners[0].get("name", "")):
                    continue
                group = "batch/" if owners[0]["kind"] in ("Job", "CronJob") else "apps/"
                h.require(owners[0].get("apiVersion", "").startswith(group), "historical generated owner group mismatch")
            elif kind == "Endpoints":
                h.require(not meta.get("ownerReferences")
                          and meta.get("labels", {}).get("endpoints.kubernetes.io/managed-by") == "endpoint-controller"
                          and obj.get("service_uid") == run["resources"].get("Service/" + meta["name"])
                          and bool(obj.get("service_uid")), "historical Endpoints Service association changed")
            known[uid] = kind + "/" + meta["name"]
            del pending[uid]
            progressed = True
        h.require(progressed, "historical generated UID has an unverified controller chain")
    return known


def classify(run, objects):
    baseline = run.get("baseline", {})
    h.require(set(baseline) == BASELINE and all(isinstance(uid, str) and uid for uid in baseline.values()), "exact automatic baseline not captured")
    h.require(all(item.get("state") in ("claimed", "released") for item in run.get("reservations", {}).values()),
              "unresolved create reservation; outcome requires manual observation")
    by_name = {obj["kind"] + "/" + obj["metadata"]["name"]: obj for obj in objects.values()}
    for key, uid in baseline.items():
        h.require(key in by_name and by_name[key]["metadata"]["uid"] == uid
                  and not by_name[key]["metadata"].get("deletionTimestamp")
                  and (by_name[key]["apiVersion"], by_name[key]["resource"]) == BASELINE_GVRS[key],
                  "automatic baseline missing or UID replaced")
    h.require(len(set(run["resources"].values())) == len(run["resources"]), "duplicate recorded resource UID")
    known = historical_identities(run)
    previously = run.get("cleanup", {}).get("verified", {})
    for obj in previously.values():
        known[obj["metadata"]["uid"]] = obj["kind"] + "/" + obj["metadata"]["name"]
    result, pending = {}, dict(objects)
    for key, obj in list(pending.items()):
        name = obj["kind"] + "/" + obj["metadata"]["name"]
        if name in baseline:
            h.require((obj["apiVersion"], obj["resource"]) == BASELINE_GVRS[name], "automatic baseline GVR mismatch")
            result[key] = "baseline"
            del pending[key]
        elif name in run["resources"]:
            allowed_name(obj["kind"], obj["metadata"]["name"])
            h.require((obj["apiVersion"], obj["resource"]) == RESOURCES[obj["kind"]], "recorded resource GVR changed")
            h.require(obj["metadata"]["uid"] == run["resources"][name], "recorded resource UID changed")
            resource_ownership(run, obj, terminating=True)
            for owner in obj["metadata"].get("ownerReferences", []):
                h.require(known.get(owner.get("uid")) == owner.get("kind", "") + "/" + owner.get("name", ""),
                          "recorded resource has a foreign owner")
            result[key] = "owned"
            del pending[key]
    parents = GENERATED_PARENTS
    while pending:
        progressed = False
        for key, obj in list(pending.items()):
            meta, kind = obj["metadata"], obj["kind"]
            saved = previously.get(key)
            if saved and saved["metadata"]["uid"] == meta["uid"]:
                resource_ownership(run, obj, terminating=True)
                h.require(not meta.get("ownerReferences") or meta["ownerReferences"] == saved["metadata"].get("ownerReferences"),
                          "verified generated resource owner changed")
            elif kind in parents:
                expected = dict(RESOURCES, **GENERATED)[kind]
                h.require((obj["apiVersion"], obj["resource"]) == expected, "generated resource GVR not allowed")
                resource_ownership(run, obj, terminating=True)
                owners = meta.get("ownerReferences", [])
                if not (len(owners) == 1 and owners[0].get("controller") is True and owners[0].get("kind") in parents[kind]
                        and known.get(owners[0].get("uid")) == owners[0].get("kind", "") + "/" + owners[0].get("name", "")):
                    continue
                expected_group = "batch/" if owners[0]["kind"] in ("Job", "CronJob") else "apps/"
                h.require(owners[0].get("apiVersion", "").startswith(expected_group), "generated owner group mismatch")
            elif kind == "EndpointSlice":
                resource_ownership(run, obj, terminating=True)
            elif kind == "Endpoints":
                resource_ownership(run, obj, terminating=True)
                service_name = meta["name"]
                service_uid = run["resources"].get("Service/" + service_name)
                service = by_name.get("Service/" + service_name)
                h.require((obj["apiVersion"], obj["resource"]) == GENERATED["Endpoints"]
                          and meta.get("labels", {}).get("endpoints.kubernetes.io/managed-by") == "endpoint-controller"
                          and not meta.get("ownerReferences") and bool(service_uid) and service is not None
                          and service["metadata"]["uid"] == service_uid, "legacy Endpoints Service association unverified")
                # Legacy controller copies Service labels but supplies no UID
                # ownerReference. Capture this derived association before Service
                # deletion; never infer it from the endpoint's name alone.
                obj["service_uid"] = service_uid
            elif kind == "Event" and obj["resource"] == "events" and obj["apiVersion"] in ("v1", "events.k8s.io/v1"):
                ref = obj["involvedObject"]
                if not (ref.get("namespace") == run["namespace"] and known.get(ref.get("uid")) == ref.get("kind", "") + "/" + ref.get("name", "")):
                    continue
                result[key] = "event"
                del pending[key]
                progressed = True
                continue
            else:
                continue
            historical = run.get("observed_generated", {}).get(meta["uid"])
            if historical and not saved:
                h.require(meta.get("ownerReferences", []) == historical["metadata"].get("ownerReferences", []),
                          "current generated owner differs from original UID proof")
            known[meta["uid"]] = kind + "/" + meta["name"]
            result[key] = "owned"
            del pending[key]
            progressed = True
        h.require(progressed, "unknown object, foreign owner or unsupported resource blocks cleanup")
    return result


def ready(expected_uuid, run_id):
    r, run = load(expected_uuid, run_id)
    cached_image(r)
    objects = inventory(r, run)
    classes = classify(run, objects)
    updated = copy.deepcopy(run)
    history = updated.setdefault("observed_generated", {})
    for key, obj in objects.items():
        name = obj["kind"] + "/" + obj["metadata"]["name"]
        if classes[key] == "owned" and name not in run["resources"]:
            history.setdefault(obj["metadata"]["uid"], copy.deepcopy(obj))
    h.require(len(history) <= MAX_GENERATED_HISTORY, "verified generated UID history exceeds128 entries")
    # Publish proofs only after the entire complete inventory classified. Earlier
    # incarnations remain keyed by UID when controllers reuse the same name.
    historical_identities(updated)
    if updated != run:
        save(updated)
    print(json.dumps(dict(uuid=run["uuid"], run_id=run_id, namespace=run["namespace"], namespace_uid=run["namespace_uid"],
                          context=run["context"], endpoint=r["endpoint"], verified_objects=len(objects), cached_image=True, ready=True,
                          boundary="kubectl preparation/cleanup only; not Rust or Helm service proof")))


def cached_image(r):
    h.require(isinstance(r.get("container_id"), str) and re.fullmatch(r"[0-9a-f]{64}", r["container_id"]),
              "verified node container ID unavailable")
    result = h.run(["docker", "exec", r["container_id"], "ctr", "-n", "k8s.io", "images", "ls", "-q"],
                   max_stdout_bytes=256 * 1024)
    h.require(IMAGE in result.stdout.splitlines(), "exact acceptance image is not cached in the verified node; no pull is permitted")
    return True


def delete_options(obj):
    return dict(apiVersion="v1", kind="DeleteOptions", propagationPolicy="Orphan", gracePeriodSeconds=5,
                preconditions=dict(uid=obj["metadata"]["uid"], resourceVersion=obj["metadata"]["resourceVersion"]))


def cleanup(expected_uuid, run_id):
    r, run = load(expected_uuid, run_id)
    objects = inventory(r, run)
    classes = classify(run, objects)
    targets = {key: obj for key, obj in objects.items() if classes[key] == "owned"}
    # Freeze UID/owner-chain proof before controller deletion can orphan children.
    run["status"] = "cleanup-incomplete"
    run["cleanup"] = dict(phase="deleting", verified=targets, requested=[])
    save(run)
    order = {kind: index for index, kind in enumerate(("CronJob", "Deployment", "StatefulSet", "DaemonSet", "ReplicaSet", "Job", "ControllerRevision", "Pod", "Service", "EndpointSlice", "Endpoints", "PodDisruptionBudget", "ConfigMap", "Secret"))}
    try:
        for key in sorted(targets, key=lambda key: (order[targets[key]["kind"]], key)):
            original = targets[key]
            r, run = load(expected_uuid, run_id, ("cleanup-incomplete",))
            current = list_resource(r, run, original, name=original["metadata"]["name"])
            if not current:
                continue  # Observation only; never replay a previously requested DELETE.
            obj = current[0]
            h.require(obj["metadata"]["uid"] == original["metadata"]["uid"], "cleanup target UID replaced")
            resource_ownership(run, obj)
            h.require(not obj["metadata"].get("ownerReferences") or obj["metadata"]["ownerReferences"] == original["metadata"].get("ownerReferences"),
                      "cleanup target owner changed")
            if obj["kind"] == "Endpoints":
                h.require(obj["metadata"].get("labels", {}).get("endpoints.kubernetes.io/managed-by") == "endpoint-controller",
                          "legacy Endpoints controller label changed")
                services = list_resource(r, run, dict(apiVersion="v1", kind="Service", resource="services"), name=obj["metadata"]["name"])
                h.require(not services or services[0]["metadata"]["uid"] == original["service_uid"],
                          "legacy Endpoints Service UID replaced")
            run["cleanup"]["requested"].append(key)
            save(run)  # Failure/unknown outcome remains durable, with no automatic retry.
            h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"], "--request-timeout=30s",
                   "delete", "--raw", resource_path(run, obj, obj["metadata"]["name"]), "-f", "-"], data=json.dumps(delete_options(obj)))
            deadline = time.monotonic() + MAX_READ_SECONDS
            while True:
                observed = list_resource(r, run, obj, name=obj["metadata"]["name"])
                if not observed:
                    break
                h.require(observed[0]["metadata"]["uid"] == obj["metadata"]["uid"], "replacement appeared while observing deletion")
                resource_ownership(run, observed[0], terminating=True)
                h.require(time.monotonic() < deadline, "owned deletion did not complete; no force/retry")
                time.sleep(0.1)
        r, run = load(expected_uuid, run_id, ("cleanup-incomplete",))
        remaining = inventory(r, run)
        remaining_classes = classify(run, remaining)
        h.require(all(value in ("baseline", "event") for value in remaining_classes.values()), "new run objects remain; namespace cleanup requires fresh review")
        # No API transaction locks all resource collections. This final complete
        # inventory plus fresh namespace UID/RV/labels guard is the safety boundary;
        # a concurrent writer can still create an object between list and DELETE.
        r = h.selected_guard(expected_uuid)
        ns = namespace_guard(r, run)
        h.require(isinstance(ns["metadata"].get("resourceVersion"), str) and ns["metadata"]["resourceVersion"], "namespace version unavailable")
        run["cleanup"]["phase"] = "namespace-delete-requested"
        save(run)
        h.run(["kubectl", "--kubeconfig", h.CONFIG, "--context", r["context"], "--request-timeout=30s",
               "delete", "--raw", "/api/v1/namespaces/" + run["namespace"], "-f", "-"], data=json.dumps(delete_options(ns)))
        deadline = time.monotonic() + MAX_READ_SECONDS
        while True:
            text = h.kubectl(r, "get", "namespace", run["namespace"], "--ignore-not-found", "-o", "json")
            if not text.strip():
                break
            observed = json.loads(text)
            h.require(observed["metadata"]["uid"] == run["namespace_uid"], "namespace replacement appeared during deletion")
            checked = copy.deepcopy(observed)
            checked["metadata"].pop("deletionTimestamp", None)
            ownership(run, checked)
            h.require(time.monotonic() < deadline, "namespace deletion incomplete; no force/finalizer changes or retry")
            time.sleep(0.1)
        run["status"] = "deleted"
        run["cleanup"]["phase"] = "complete"
        save(run)
        print(json.dumps(dict(namespace=run["namespace"], deleted=True, owned_deletes=len(run["cleanup"]["requested"]))))
    except (RuntimeError, OSError, KeyError, ValueError, TypeError):
        run["cleanup"]["phase"] = "failed-no-retry"
        save(run)
        raise


@contextmanager
def command_lock():
    """Serialize CLI journals across Rust/Helm callers; never overwrite a peer."""
    h.private_state()
    fd = os.open(h.STATE / ".acceptance.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(fd)
        h.require(info.st_uid == os.getuid() and h.stat.S_IMODE(info.st_mode) == 0o600 and info.st_nlink == 1,
                  "invalid private acceptance lock")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("another acceptance command owns the journal; no operation started") from None
        yield
    finally:
        os.close(fd)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("namespace-create", "identity", "create", "annotate", "delete", "guard-resource", "reserve-resource", "claim-resource", "release-reservation", "ready", "cleanup"))
    parser.add_argument("--uuid", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--kind", choices=tuple(RESOURCES))
    parser.add_argument("--name")
    parser.add_argument("--uid")
    args = parser.parse_args()
    with command_lock():
        execute_args(args)


def execute_args(args):
    if args.command == "namespace-create":
        create_namespace(args.uuid, args.run_id)
    elif args.command == "identity":
        _, run = load(args.uuid, args.run_id)
        print(json.dumps({key: run[key] for key in ("uuid", "namespace", "namespace_uid", "run_id", "context")}))
    elif args.command in ("ready", "cleanup"):
        globals()[args.command](args.uuid, args.run_id)
    else:
        h.require(args.kind is not None, "--kind required")
        if args.command in ("reserve-resource", "claim-resource", "release-reservation"):
            h.require(args.name is not None, "--name required")
            if args.command == "reserve-resource":
                reserve_resource(args.uuid, args.run_id, args.kind, args.name)
            elif args.command == "release-reservation":
                release_reservation(args.uuid, args.run_id, args.kind, args.name)
            else:
                claim_resource(args.uuid, args.run_id, args.kind, args.name, args.uid)
        elif args.command == "guard-resource":
            _, _, obj = resource_guard(args.uuid, args.run_id, args.kind)
            print(json.dumps(dict(kind=obj["kind"], name=obj["metadata"]["name"], uid=obj["metadata"]["uid"], verified=True)))
        else:
            globals()[{"create": "create_fixture", "annotate": "annotate_fixture", "delete": "delete_fixture"}[args.command]](args.uuid, args.run_id, args.kind)


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, KeyError, ValueError, TypeError) as error:
        # Never print malformed untrusted config/API bodies, Secret fields or credentials.
        print("acceptance refused: " + (str(error) if isinstance(error, RuntimeError) else type(error).__name__), file=h.sys.stderr)
        raise SystemExit(1)
