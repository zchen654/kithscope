"""Deterministic, adversarial fake-API cleanup tests. Never opens a cluster."""
import copy
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit, parse_qs

spec = importlib.util.spec_from_file_location("cleanup_acceptance", Path(__file__).with_name("acceptance.py"))
a = importlib.util.module_from_spec(spec)
spec.loader.exec_module(a)
h = a.h
REAL_CACHED_IMAGE = a.cached_image


class CleanupSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(patch.stopall)
        patch.object(h, "STATE", Path(self.tmp.name)).start()
        h.STATE.chmod(0o700)
        self.r = dict(uuid=h.ACCEPTANCE_UUID, context="kind-kithscope-alpha-0e4fdba0", kube_system_uid="system", endpoint="https://127.0.0.1:12345")
        self.run = dict(self.r, run_id="cleanup-01", namespace=a.run_identity("cleanup-01"), namespace_uid="namespace-uid",
                        status="ready", resources={}, reservations={}, baseline={"ServiceAccount/default": "default-uid", "ConfigMap/kube-root-ca.crt": "ca-uid"})
        self.ns = dict(apiVersion="v1", kind="Namespace", metadata=a.metadata(self.run, self.run["namespace"]))
        self.ns["metadata"].update(uid="namespace-uid", resourceVersion="ns-rv")
        del self.ns["metadata"]["namespace"]
        self.namespace_present = True
        self.guard = patch.object(h, "selected_guard", return_value=self.r).start()
        self.read = patch.object(h, "kubectl", side_effect=self.namespace_read).start()
        self.descriptors = [dict(kind=kind, apiVersion=version, resource=resource) for kind, (version, resource) in dict(a.RESOURCES, **a.GENERATED).items()]
        self.descriptors += [dict(kind="ServiceAccount", apiVersion="v1", resource="serviceaccounts"), dict(kind="Event", apiVersion="v1", resource="events")]
        self.objects = {}
        self.add(dict(apiVersion="v1", kind="ServiceAccount", metadata=dict(name="default", namespace=self.run["namespace"], uid="default-uid", resourceVersion="1")))
        self.add(dict(apiVersion="v1", kind="ConfigMap", metadata=dict(name="kube-root-ca.crt", namespace=self.run["namespace"], uid="ca-uid", resourceVersion="1")))
        self.api = patch.object(a, "read_api", side_effect=self.api_read).start()
        self.writes = []
        self.write = patch.object(h, "run", side_effect=self.delete).start()
        self.cached = patch.object(a, "cached_image", return_value=True).start()
        patch("builtins.print").start()
        self.save()

    def save(self):
        a.save(self.run)

    def descriptor(self, kind):
        return next(d for d in self.descriptors if d["kind"] == kind)

    def add(self, obj):
        descriptor = self.descriptor(obj["kind"])
        obj = copy.deepcopy(obj)
        obj["resource"] = descriptor["resource"]
        self.objects[a.canonical(obj)] = obj
        return obj

    def owned(self, kind, name=None, *, parent=None, recorded=True):
        if kind in a.RESOURCES:
            obj = a.fixture(self.run, kind)
        else:
            descriptor = self.descriptor(kind)
            obj = dict(apiVersion=descriptor["apiVersion"], kind=kind, metadata=a.metadata(self.run, name))
        if name:
            obj["metadata"]["name"] = name
        obj["metadata"].update(uid=obj["metadata"]["name"] + "-uid", resourceVersion="1")
        if parent:
            obj["metadata"]["ownerReferences"] = [dict(apiVersion=parent["apiVersion"], kind=parent["kind"], name=parent["metadata"]["name"], uid=parent["metadata"]["uid"], controller=True)]
        obj = self.add(obj)
        if recorded:
            self.run["resources"][kind + "/" + obj["metadata"]["name"]] = obj["metadata"]["uid"]
            self.save()
        return obj

    def namespace_read(self, record, *args):
        if not self.namespace_present and "--ignore-not-found" in args:
            return ""
        return json.dumps(self.ns)

    def api_read(self, record, path):
        parsed = urlsplit(path)
        versions = sorted({d["apiVersion"] for d in self.descriptors})
        if parsed.path == "/api":
            return dict(kind="APIVersions", versions=[v for v in versions if "/" not in v])
        if parsed.path == "/apis":
            groups = sorted({v.split("/")[0] for v in versions if "/" in v})
            return dict(kind="APIGroupList", groups=[dict(name=group, versions=[dict(groupVersion=v) for v in versions if v.startswith(group + "/")]) for group in groups])
        for version in versions:
            discovery = ("/apis/" if "/" in version else "/api/") + version
            if parsed.path == discovery:
                return dict(kind="APIResourceList", groupVersion=version,
                            resources=[dict(name=d["resource"], kind=d["kind"], namespaced=True, verbs=["get", "list", "delete"]) for d in self.descriptors if d["apiVersion"] == version])
        for descriptor in self.descriptors:
            base = a.resource_path(self.run, descriptor)
            if parsed.path == base:
                values = [copy.deepcopy(obj) for obj in self.objects.values() if obj["apiVersion"] == descriptor["apiVersion"] and obj["resource"] == descriptor["resource"]]
                query = parse_qs(parsed.query)
                if "fieldSelector" in query:
                    name = query["fieldSelector"][0].removeprefix("metadata.name=")
                    values = [obj for obj in values if obj["metadata"]["name"] == name]
                return dict(apiVersion=descriptor["apiVersion"], kind=descriptor["kind"] + "List", metadata=dict(resourceVersion="snapshot"), items=values)
            if parsed.path.startswith(base + "/"):
                name = parsed.path[len(base) + 1:]
                return next(copy.deepcopy(obj) for obj in self.objects.values() if obj["apiVersion"] == descriptor["apiVersion"] and obj["resource"] == descriptor["resource"] and obj["metadata"]["name"] == name)
        raise AssertionError("unexpected offline API route: " + path)

    def delete(self, args, *, data=None, **kwargs):
        self.assertEqual(args[1:5], ["--kubeconfig", h.CONFIG, "--context", self.r["context"]])
        self.assertIn("delete", args)
        self.assertIn("--raw", args)
        path = args[args.index("--raw") + 1]
        options = json.loads(data)
        self.assertEqual(options["propagationPolicy"], "Orphan")
        if path == "/api/v1/namespaces/" + self.run["namespace"]:
            self.assertEqual(options["preconditions"], dict(uid="namespace-uid", resourceVersion="ns-rv"))
            self.namespace_present = False
            self.writes.append("Namespace")
            return h.subprocess.CompletedProcess(args, 0, "{}", "")
        key, obj = next((key, obj) for key, obj in self.objects.items() if a.resource_path(self.run, obj, obj["metadata"]["name"]) == path)
        self.assertEqual(options["preconditions"], dict(uid=obj["metadata"]["uid"], resourceVersion=obj["metadata"]["resourceVersion"]))
        self.writes.append(obj["kind"] + "/" + obj["metadata"]["name"])
        del self.objects[key]
        # Model Kubernetes orphan propagation removing deleted owner references.
        for child in self.objects.values():
            owners = child["metadata"].get("ownerReferences", [])
            child["metadata"]["ownerReferences"] = [owner for owner in owners if owner["uid"] != obj["metadata"]["uid"]]
        return h.subprocess.CompletedProcess(args, 0, "{}", "")

    def test_complete_inventory_and_exact_automatic_baseline_capture(self):
        result = a.inventory(self.r, self.run)
        self.assertEqual(len(result), 2)
        self.assertEqual(a.capture_baseline(self.r, self.run), self.run["baseline"])
        self.write.assert_not_called()

    def test_actual_typed_list_shape_omits_item_type_meta_but_keeps_trusted_outer_type(self):
        original = self.api_read
        def typed(record, path):
            result = original(record, path)
            for item in result.get("items", []):
                item.pop("apiVersion", None)
                item.pop("kind", None)
            return result
        self.api.side_effect = typed
        self.assertEqual(a.capture_baseline(self.r, self.run), self.run["baseline"])
        deployment = self.owned("Deployment")
        replica = self.owned("ReplicaSet", "typed-replica", parent=deployment, recorded=False)
        pod = self.owned("Pod", "typed-pod", parent=replica, recorded=False)
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        history = json.loads(a.record_path(self.run["run_id"]).read_text())["observed_generated"]
        self.assertEqual(history[pod["metadata"]["uid"]]["apiVersion"], "v1")
        self.assertEqual(history[replica["metadata"]["uid"]]["kind"], "ReplicaSet")
        self.write.assert_not_called()

    def test_explicit_item_or_outer_type_mismatch_is_never_normalized(self):
        obj = self.owned("Pod")
        descriptor = self.descriptor("Pod")
        base = dict(apiVersion="v1", kind="PodList", metadata=dict(resourceVersion="snapshot"), items=[obj])
        for field, value in (("apiVersion", "apps/v1"), ("kind", "Secret")):
            page = copy.deepcopy(base)
            page["items"][0][field] = value
            self.api.side_effect = None
            self.api.return_value = page
            with self.assertRaisesRegex(RuntimeError, "inventory object identity"):
                a.list_resource(self.r, self.run, descriptor)
        for field, value in (("apiVersion", "apps/v1"), ("kind", "SecretList")):
            page = copy.deepcopy(base)
            page[field] = value
            page["items"][0].pop("apiVersion")
            page["items"][0].pop("kind")
            self.api.return_value = page
            with self.assertRaisesRegex(RuntimeError, "list TypeMeta"):
                a.list_resource(self.r, self.run, descriptor)
        self.write.assert_not_called()

    def generated_chain(self):
        deployment = self.owned("Deployment")
        replica = self.owned("ReplicaSet", "history-replica", parent=deployment, recorded=False)
        pod = self.owned("Pod", "history-pod", parent=replica, recorded=False)
        return deployment, replica, pod

    def factual_event(self, name, obj, uid=None):
        return self.add(dict(apiVersion="v1", kind="Event", metadata=dict(name=name, namespace=self.run["namespace"], uid=name + "-uid", resourceVersion="1"), involvedObject=dict(namespace=self.run["namespace"], kind=obj["kind"], name=obj["metadata"]["name"], uid=uid or obj["metadata"]["uid"])))

    def test_verified_history_preserves_factual_events_after_pod_and_replica_vanish(self):
        _, replica, pod = self.generated_chain()
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        del self.objects[a.canonical(replica)]
        del self.objects[a.canonical(pod)]
        self.factual_event("old-pod-event", pod)
        self.factual_event("old-replica-event", replica)
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(set(record["observed_generated"]), {replica["metadata"]["uid"], pod["metadata"]["uid"]})
        a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.writes, ["Deployment/fixture-deployment", "Namespace"])

    def test_same_name_new_uid_keeps_both_incarnations_but_foreign_event_is_not_adopted(self):
        _, replica, old = self.generated_chain()
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        new = self.owned("Pod", old["metadata"]["name"], parent=replica, recorded=False)
        new["metadata"]["uid"] = "new-pod-incarnation"
        self.factual_event("prior-pod-event", old)
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        path = a.record_path(self.run["run_id"])
        record = json.loads(path.read_text())
        self.assertIn(old["metadata"]["uid"], record["observed_generated"])
        self.assertIn(new["metadata"]["uid"], record["observed_generated"])
        before = path.read_bytes()
        self.factual_event("foreign-pod-event", old, uid="unseen-same-name-uid")
        with self.assertRaisesRegex(RuntimeError, "unknown object"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(path.read_bytes(), before)
        self.write.assert_not_called()

    def test_history_never_grants_current_new_uid_ownership_or_accepts_changed_owner_chain(self):
        deployment, replica, old = self.generated_chain()
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        before = a.record_path(self.run["run_id"]).read_bytes()
        replacement = self.owned("Pod", old["metadata"]["name"], recorded=False)
        replacement["metadata"]["uid"] = "unverified-new-uid"
        with self.assertRaisesRegex(RuntimeError, "unknown object"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.objects[a.canonical(old)] = old
        other = self.owned("ReplicaSet", "other-replica", parent=deployment, recorded=False)
        old["metadata"]["ownerReferences"][0].update(uid=other["metadata"]["uid"], name=other["metadata"]["name"])
        with self.assertRaisesRegex(RuntimeError, "differs from original"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(a.record_path(self.run["run_id"]).read_bytes(), before)
        self.write.assert_not_called()

    def test_generated_history_count_and_private_record_byte_bounds_preserve_prior_proofs(self):
        _, replica, _ = self.generated_chain()
        a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        path = a.record_path(self.run["run_id"])
        before = path.read_bytes()
        pod = self.owned("Pod", "extra-pod", parent=replica, recorded=False)
        with patch.object(a, "MAX_GENERATED_HISTORY", 2), self.assertRaisesRegex(RuntimeError, "history exceeds"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(path.read_bytes(), before)
        pod["metadata"]["labels"]["large"] = "x" * (1024 * 1024)
        with self.assertRaisesRegex(RuntimeError, "record exceeds1MiB"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(path.read_bytes(), before)
        self.write.assert_not_called()

    def test_failed_complete_classification_does_not_publish_partial_generated_proofs(self):
        self.generated_chain()
        path = a.record_path(self.run["run_id"])
        before = path.read_bytes()
        self.add(dict(apiVersion="v1", kind="ConfigMap", metadata=dict(name="foreign", namespace=self.run["namespace"], uid="foreign", resourceVersion="1")))
        with self.assertRaisesRegex(RuntimeError, "unknown object"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(path.read_bytes(), before)
        self.assertNotIn("observed_generated", json.loads(path.read_text()))
        self.write.assert_not_called()

    def test_cli_journal_lock_refuses_concurrent_owner_and_symlink_without_any_live_call(self):
        with a.command_lock():
            with self.assertRaisesRegex(RuntimeError, "another acceptance command"):
                with a.command_lock():
                    self.fail("a peer must not overwrite an active journal")
        path = h.STATE / ".acceptance.lock"
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        path.unlink()
        target = h.STATE / "foreign-lock"
        target.write_text("preserved")
        path.symlink_to(target)
        with self.assertRaises(OSError):
            with a.command_lock():
                self.fail("a symlink lock must not be followed")
        self.assertEqual(target.read_text(), "preserved")
        self.write.assert_not_called()

    def test_ready_envelope_binds_exact_sanitized_transport_and_namespace(self):
        with patch("builtins.print") as output:
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        envelope = json.loads(output.call_args.args[0])
        for field in ("uuid", "run_id", "namespace", "namespace_uid", "context", "endpoint"):
            self.assertEqual(envelope[field], self.run[field])
        self.assertTrue(envelope["ready"])
        self.assertTrue(envelope["cached_image"])
        self.run["endpoint"] = "https://127.0.0.1:foreign"
        self.save()
        with self.assertRaisesRegex(RuntimeError, "run identity"):
            a.ready(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_cached_image_requires_exact_reference_in_verified_container_without_pull(self):
        self.write.side_effect = None
        container = "a" * 64
        self.write.return_value = h.subprocess.CompletedProcess([], 0, a.IMAGE + "\n", "")
        self.assertTrue(REAL_CACHED_IMAGE(dict(container_id=container)))
        self.assertEqual(self.write.call_args.args[0], ["docker", "exec", container, "ctr", "-n", "k8s.io", "images", "ls", "-q"])
        self.assertEqual(self.write.call_args.kwargs["max_stdout_bytes"], 256 * 1024)
        self.write.return_value = h.subprocess.CompletedProcess([], 0, a.IMAGE + "-foreign\n", "")
        with self.assertRaisesRegex(RuntimeError, "not cached"):
            REAL_CACHED_IMAGE(dict(container_id=container))
        self.cached.side_effect = RuntimeError("not cached")
        self.write.reset_mock()
        self.read.reset_mock()
        with self.assertRaisesRegex(RuntimeError, "not cached"):
            a.create_namespace(h.ACCEPTANCE_UUID, "new-run")
        self.write.assert_not_called()
        self.read.assert_not_called()
        self.assertFalse(a.record_path("new-run").exists())

    def test_cleanup_uses_owner_chains_controller_first_then_final_namespace_preconditions(self):
        deployment = self.owned("Deployment")
        replica = self.owned("ReplicaSet", "deployment-rs", parent=deployment, recorded=False)
        pod = self.owned("Pod", "deployment-child", parent=replica, recorded=False)
        stateful = self.owned("StatefulSet")
        self.owned("ControllerRevision", "stateful-revision", parent=stateful, recorded=False)
        self.owned("Pod", "stateful-child", parent=stateful, recorded=False)
        self.add(dict(apiVersion="v1", kind="Event", metadata=dict(name="factual-event", namespace=self.run["namespace"], uid="event-uid", resourceVersion="1"), involvedObject=dict(namespace=self.run["namespace"], kind="Pod", name=pod["metadata"]["name"], uid=pod["metadata"]["uid"])))
        a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertLess(self.writes.index("Deployment/fixture-deployment"), self.writes.index("ReplicaSet/deployment-rs"))
        self.assertLess(self.writes.index("ReplicaSet/deployment-rs"), self.writes.index("Pod/deployment-child"))
        self.assertLess(self.writes.index("StatefulSet/fixture-statefulset"), self.writes.index("ControllerRevision/stateful-revision"))
        self.assertEqual(self.writes[-1], "Namespace")
        self.assertNotIn("Event/factual-event", self.writes)
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["status"], "deleted")
        self.assertEqual(record["cleanup"]["phase"], "complete")
        self.assertEqual(record["baseline"], self.run["baseline"])
        with self.assertRaises(RuntimeError):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])

    def test_foreign_uid_label_owner_and_baseline_replacement_block_before_any_delete(self):
        for change in ("uid", "labels", "owner", "baseline"):
            with self.subTest(change=change):
                self.objects = {key: obj for key, obj in self.objects.items() if obj["kind"] in ("ConfigMap", "ServiceAccount")}
                self.objects["core/configmaps/kube-root-ca.crt"]["metadata"]["uid"] = "ca-uid"
                obj = self.owned("Pod")
                if change == "uid": obj["metadata"]["uid"] = "foreign-uid"
                if change == "labels": obj["metadata"]["labels"][a.RUN_LABEL] = "foreign-run"
                if change == "owner": obj["metadata"]["ownerReferences"] = [dict(kind="Deployment", name="foreign", uid="foreign", apiVersion="apps/v1", controller=True)]
                if change == "baseline": self.objects["core/configmaps/kube-root-ca.crt"]["metadata"]["uid"] = "replacement-ca"
                with self.assertRaises(RuntimeError):
                    a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
                self.assertEqual(self.writes, [])

    def test_service_children_require_uid_chain_or_captured_labeled_legacy_association(self):
        service = self.owned("Service")
        slice = self.owned("EndpointSlice", "fixture-service-abc", parent=service, recorded=False)
        slice["metadata"]["labels"] = {"kubernetes.io/service-name": "fixture-service", "endpointslice.kubernetes.io/managed-by": "endpointslice-controller.k8s.io"}
        endpoints = self.owned("Endpoints", "fixture-service", recorded=False)
        endpoints["metadata"]["labels"]["endpoints.kubernetes.io/managed-by"] = "endpoint-controller"
        a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertLess(self.writes.index("Service/fixture-service"), self.writes.index("EndpointSlice/fixture-service-abc"))
        self.assertLess(self.writes.index("Service/fixture-service"), self.writes.index("Endpoints/fixture-service"))
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["cleanup"]["verified"]["core/endpoints/fixture-service"]["service_uid"], service["metadata"]["uid"])
        self.assertEqual(self.writes[-1], "Namespace")

    def test_foreign_endpoint_controller_uid_or_legacy_labels_block_before_write(self):
        self.owned("Service")
        endpoints = self.owned("Endpoints", "fixture-service", recorded=False)
        endpoints["metadata"]["labels"]["endpoints.kubernetes.io/managed-by"] = "endpoint-controller"
        endpoints["metadata"]["labels"][a.RUN_LABEL] = "foreign-run"
        with self.assertRaises(RuntimeError):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.objects.pop("core/endpoints/fixture-service")
        service = self.objects["core/services/fixture-service"]
        slice = self.owned("EndpointSlice", "foreign-slice", parent=service, recorded=False)
        slice["metadata"]["labels"] = {"kubernetes.io/service-name": "fixture-service", "endpointslice.kubernetes.io/managed-by": "endpointslice-controller.k8s.io"}
        slice["metadata"]["ownerReferences"][0]["uid"] = "foreign-service-uid"
        with self.assertRaisesRegex(RuntimeError, "EndpointSlice"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_legacy_endpoints_cannot_be_adopted_when_original_service_is_absent(self):
        self.owned("Service")
        self.objects.pop("core/services/fixture-service")
        endpoints = self.owned("Endpoints", "fixture-service", recorded=False)
        endpoints["metadata"]["labels"]["endpoints.kubernetes.io/managed-by"] = "endpoint-controller"
        with self.assertRaisesRegex(RuntimeError, "association unverified"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_unrecognized_gvr_object_and_missing_required_discovery_fail_closed(self):
        self.descriptors.append(dict(apiVersion="unknown.io/v1", resource="unknowns", kind="Unknown"))
        self.add(dict(apiVersion="unknown.io/v1", kind="Unknown", metadata=dict(name="foreign", namespace=self.run["namespace"], uid="foreign", resourceVersion="1")))
        with self.assertRaisesRegex(RuntimeError, "unknown object"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.objects.pop("unknown.io/unknowns/foreign")
        self.descriptors = [d for d in self.descriptors if d["kind"] != "Deployment"]
        with self.assertRaisesRegex(RuntimeError, "GVR missing"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_unknown_event_reference_and_lookalike_generated_gvr_fail_closed(self):
        self.add(dict(apiVersion="v1", kind="Event", metadata=dict(name="foreign-event", namespace=self.run["namespace"], uid="event", resourceVersion="1"), involvedObject=dict(namespace=self.run["namespace"], kind="Pod", name="foreign", uid="foreign")))
        with self.assertRaises(RuntimeError):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.objects.pop("core/events/foreign-event")
        deployment = self.owned("Deployment")
        replica = self.owned("ReplicaSet", "lookalike", parent=deployment, recorded=False)
        replica["apiVersion"] = "unknown.io/v1"
        self.descriptors.append(dict(apiVersion="unknown.io/v1", resource="replicasets", kind="ReplicaSet"))
        with self.assertRaisesRegex(RuntimeError, "GVR not allowed"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_partial_denied_discovery_and_changed_discovery_are_not_empty_namespace(self):
        original = self.api_read
        def partial(record, path):
            if path == "/apis/apps/v1":
                raise RuntimeError("denied discovery")
            return original(record, path)
        self.api.side_effect = partial
        with self.assertRaisesRegex(RuntimeError, "denied discovery"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.api.side_effect = original
        with patch.object(a, "discover", side_effect=[self.descriptors, []]):
            with self.assertRaisesRegex(RuntimeError, "discovery changed"):
                a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_unknown_unlistable_namespaced_resource_is_not_treated_as_empty(self):
        original = self.api_read
        def discovery(record, path):
            result = original(record, path)
            if path == "/api/v1":
                result["resources"].append(dict(name="unlistable-writes", kind="Unknown", namespaced=True, verbs=["create", "delete"]))
            return result
        self.api.side_effect = discovery
        with self.assertRaisesRegex(RuntimeError, "unknown unlistable"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_incomplete_repeating_or_inconsistent_pages_are_never_complete(self):
        descriptor = self.descriptor("Pod")
        self.owned("Pod")
        item = next(obj for obj in self.objects.values() if obj["kind"] == "Pod")
        for mode in ("repeat", "rv", "remaining", "bound"):
            calls = 0
            def page(record, path):
                nonlocal calls
                calls += 1
                meta = dict(resourceVersion=str(calls) if mode == "rv" else "snapshot")
                if mode == "remaining": meta["remainingItemCount"] = 1
                else: meta["continue"] = str(calls) if mode == "bound" else "same"
                return dict(apiVersion=descriptor["apiVersion"], kind=descriptor["kind"] + "List", metadata=meta, items=[item] if calls == 1 else [])
            self.api.side_effect = page
            with self.subTest(mode=mode), self.assertRaises(RuntimeError):
                a.list_resource(self.r, self.run, descriptor)
        self.write.assert_not_called()

    def test_byte_and_object_caps_and_secret_body_redaction(self):
        secret = self.owned("Secret")
        inventory = a.inventory(self.r, self.run)
        retained = inventory[a.canonical(secret)]
        self.assertNotIn("data", retained)
        self.assertNotIn("stringData", retained)
        with patch.object(a, "MAX_INVENTORY_OBJECTS", 1), self.assertRaisesRegex(RuntimeError, "object bound"):
            a.inventory(self.r, self.run)
        with patch.object(a, "MAX_INVENTORY_BYTES", 10), self.assertRaisesRegex(RuntimeError, "oversized"):
            a.inventory(self.r, self.run)
        self.write.assert_not_called()

    def test_oversized_identity_plan_refuses_before_any_write(self):
        pod = self.owned("Pod")
        pod["metadata"]["labels"]["large"] = "x" * (1024 * 1024)
        with self.assertRaisesRegex(RuntimeError, "record exceeds1MiB"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["status"], "ready")

    def test_unknown_create_reservation_prevents_cleanup_and_cannot_be_adopted(self):
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "already reserved"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "unresolved create"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_release_needs_proven_absence_then_allows_cleanup_and_a_new_reservation(self):
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        self.owned("Pod", recorded=False)
        before = a.record_path(self.run["run_id"]).read_bytes()
        with self.assertRaisesRegex(RuntimeError, "exists; claim"):
            a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with patch.object(a, "list_resource", side_effect=RuntimeError("absence read failed")):
            with self.assertRaisesRegex(RuntimeError, "absence read failed"):
                a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        self.assertEqual(a.record_path(self.run["run_id"]).read_bytes(), before)
        del self.objects[next(k for k, v in self.objects.items() if v["kind"] == "Pod")]
        a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "no unresolved"):
            a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "no unresolved"):
            a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Service", "fixture-service")
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "unresolved create"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        a.release_reservation(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.writes, ["Namespace"])

    def test_claim_binds_returned_uid_and_exact_helm_storage_exception(self):
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        obj = self.owned("Pod", recorded=False)
        with self.assertRaisesRegex(RuntimeError, "returned create UID"):
            a.claim_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod", "wrong")
        a.claim_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod", obj["metadata"]["uid"])
        name = "sh.helm.release.v1.kithscope-acceptance.v1"
        secret = dict(apiVersion="v1", kind="Secret", type="helm.sh/release.v1", metadata=dict(name=name, namespace=self.run["namespace"], uid="helm-uid", resourceVersion="1", labels=dict(owner="helm", name="kithscope-acceptance")), data={"release": "never-printed"})
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Secret", name)
        self.add(secret)
        a.claim_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Secret", name, "helm-uid")
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["resources"]["Secret/" + name], "helm-uid")
        self.assertNotIn("never-printed", json.dumps(record))
        with self.assertRaisesRegex(RuntimeError, "fixed acceptance set"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Secret", "sh.helm.release.v1.other.v1")

    def test_exact_recovery_configmap_uses_new_reservation_and_preserves_original_uid_tombstone(self):
        original_uid = "original-configmap-deleted-uid"
        self.run["resources"]["ConfigMap/fixture-configmap"] = original_uid
        self.run["reservations"]["ConfigMap/fixture-configmap"] = dict(state="claimed", uid=original_uid)
        self.save()
        name = "fixture-configmap-recovery"
        a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "ConfigMap", name)
        created = self.owned("ConfigMap", name, recorded=False)
        a.claim_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "ConfigMap", name, created["metadata"]["uid"])
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["resources"]["ConfigMap/fixture-configmap"], original_uid)
        self.assertEqual(record["reservations"]["ConfigMap/fixture-configmap"], dict(state="claimed", uid=original_uid))
        with self.assertRaisesRegex(RuntimeError, "already reserved or recorded"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "ConfigMap", "fixture-configmap")
        with self.assertRaisesRegex(RuntimeError, "fixed acceptance set"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "ConfigMap", name + "-2")
        a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.writes, ["ConfigMap/" + name, "Namespace"])
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["resources"]["ConfigMap/fixture-configmap"], original_uid)

    def test_preexisting_even_correctly_labeled_object_cannot_be_reserved_or_claimed(self):
        obj = self.owned("Pod", recorded=False)
        before = a.record_path(self.run["run_id"]).read_bytes()
        with self.assertRaisesRegex(RuntimeError, "already exists"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        with self.assertRaisesRegex(RuntimeError, "no unresolved"):
            a.claim_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod", obj["metadata"]["uid"])
        self.assertEqual(a.record_path(self.run["run_id"]).read_bytes(), before)
        self.write.assert_not_called()

    def test_reservation_absence_transport_or_partial_list_failure_preserves_record(self):
        before = a.record_path(self.run["run_id"]).read_bytes()
        with patch.object(a, "list_resource", side_effect=RuntimeError("absence read failed")):
            with self.assertRaisesRegex(RuntimeError, "absence read failed"):
                a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        original = self.api_read
        def incomplete(record, path):
            result = original(record, path)
            if path.startswith(a.resource_path(self.run, self.descriptor("Pod")) + "?"):
                result["metadata"]["remainingItemCount"] = 1
            return result
        self.api.side_effect = incomplete
        with self.assertRaisesRegex(RuntimeError, "omitted remaining"):
            a.reserve_resource(h.ACCEPTANCE_UUID, self.run["run_id"], "Pod", "fixture-pod")
        self.assertEqual(a.record_path(self.run["run_id"]).read_bytes(), before)
        self.write.assert_not_called()

    def test_target_or_namespace_replaced_after_inventory_blocks_last_write(self):
        self.owned("Pod")
        original = a.inventory
        def inventory(record, run):
            snapshot = original(record, run)
            self.objects["core/pods/fixture-pod"]["metadata"]["uid"] = "replacement"
            return snapshot
        with patch.object(a, "inventory", side_effect=inventory), self.assertRaisesRegex(RuntimeError, "UID replaced"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["status"], "cleanup-incomplete")
        self.assertEqual(record["cleanup"]["phase"], "failed-no-retry")
        with self.assertRaises(RuntimeError):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()

    def test_foreign_object_appearing_after_owned_delete_blocks_namespace_delete(self):
        self.owned("Pod")
        original_delete = self.delete
        def mutate(args, **kwargs):
            result = original_delete(args, **kwargs)
            if self.writes == ["Pod/fixture-pod"]:
                self.add(dict(apiVersion="v1", kind="ConfigMap", metadata=dict(name="foreign", namespace=self.run["namespace"], uid="foreign", resourceVersion="1")))
            return result
        self.write.side_effect = mutate
        with self.assertRaisesRegex(RuntimeError, "unknown object"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.writes, ["Pod/fixture-pod"])
        self.assertTrue(self.namespace_present)

    def test_last_namespace_uid_check_blocks_delete_after_final_inventory(self):
        original = a.inventory
        calls = 0
        def snapshot(record, run):
            nonlocal calls
            result = original(record, run)
            calls += 1
            if calls == 2:
                self.ns["metadata"]["uid"] = "replacement-namespace"
            return result
        with patch.object(a, "inventory", side_effect=snapshot), self.assertRaisesRegex(RuntimeError, "namespace UID changed"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.write.assert_not_called()
        self.assertTrue(self.namespace_present)

    def test_ambiguous_delete_failure_is_durable_and_never_retried(self):
        self.owned("ConfigMap")
        self.write.side_effect = RuntimeError("response lost")
        with self.assertRaisesRegex(RuntimeError, "response lost"):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.write.call_count, 1)
        record = json.loads(a.record_path(self.run["run_id"]).read_text())
        self.assertEqual(record["cleanup"]["requested"], ["core/configmaps/fixture-configmap"])
        self.assertEqual(record["cleanup"]["phase"], "failed-no-retry")
        with self.assertRaises(RuntimeError):
            a.cleanup(h.ACCEPTANCE_UUID, self.run["run_id"])
        self.assertEqual(self.write.call_count, 1)


if __name__ == "__main__":
    unittest.main()
