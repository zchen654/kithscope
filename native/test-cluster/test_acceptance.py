"""Offline adversarial acceptance guards. No subprocess, Docker or Kubernetes use."""
import copy
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("acceptance", Path(__file__).with_name("acceptance.py"))
a = importlib.util.module_from_spec(spec)
spec.loader.exec_module(a)
h = a.h


class AcceptanceSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.state = Path(self.tmp.name)
        self.state.chmod(0o700)
        self.addCleanup(patch.stopall)
        patch.object(h, "STATE", self.state).start()
        self.r = dict(uuid=h.ACCEPTANCE_UUID, context="kind-kithscope-alpha-0e4fdba0", kube_system_uid="system", endpoint="https://127.0.0.1:12345")
        self.run = dict(self.r, run_id="offline-01", namespace=a.run_identity("offline-01"),
                        namespace_uid="namespace-original", status="ready", resources={})
        self.ns = dict(metadata=a.metadata(self.run, self.run["namespace"]))
        self.ns["metadata"].update(uid=self.run["namespace_uid"])
        del self.ns["metadata"]["namespace"]
        self.guard = patch.object(h, "selected_guard", return_value=self.r).start()
        self.live = patch.object(h, "run", side_effect=AssertionError("unmocked live command")).start()
        self.read = patch.object(h, "kubectl", return_value=json.dumps(self.ns)).start()
        self.cached = patch.object(a, "cached_image", return_value=True).start()
        self.discovery = patch.object(a, "discover", return_value=[]).start()
        a.save(self.run)

    def test_run_names_reject_paths_and_selector_injection(self):
        for run_id in ("", "../foreign", "x/y", "x?dryRun=All", "-foreign", "a" * 21, "UPPER", "foreign-"):
            with self.subTest(run_id=run_id), self.assertRaises(RuntimeError):
                a.run_identity(run_id)

    def test_one_namespace_and_no_incomplete_run_adoption(self):
        for status in ("ready", "creating"):
            self.run["status"] = status
            a.save(self.run)
            with self.assertRaisesRegex(RuntimeError, "run record exists"):
                a.create_namespace(h.ACCEPTANCE_UUID, self.run["run_id"])
            with self.assertRaisesRegex(RuntimeError, "one acceptance namespace"):
                a.create_namespace(h.ACCEPTANCE_UUID, "another-run")
        self.live.assert_not_called()

    def test_namespace_replacement_or_foreign_label_blocks_all_writes(self):
        for key, value in (("uid", "replacement"), ("labels", {h.LABEL: "foreign", a.RUN_LABEL: "offline-01"})):
            altered = copy.deepcopy(self.ns)
            altered["metadata"][key] = value
            self.read.return_value = json.dumps(altered)
            with self.assertRaises(RuntimeError):
                a.create_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def test_a_deleted_and_cleaned_run_allows_the_next_namespace(self):
        for cleanup, allowed in ((dict(phase="failed-no-retry"), False), (dict(phase="complete"), True)):
            self.run.update(status="deleted", cleanup=cleanup)
            a.save(self.run)
            # Past the single-run guard, the next check refuses the mocked
            # pre-existing namespace; before it, the guard refuses.
            with self.subTest(cleanup=cleanup), self.assertRaisesRegex(
                    RuntimeError, "refusing adoption" if allowed else "one acceptance namespace"):
                a.create_namespace(h.ACCEPTANCE_UUID, "offline-02")
        self.live.assert_not_called()

    def test_namespace_preexisting_is_never_adopted(self):
        a.record_path("offline-01").unlink()
        with self.assertRaisesRegex(RuntimeError, "refusing adoption"):
            a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        self.live.assert_not_called()
        self.assertFalse(a.record_path("offline-01").exists())

    def test_failed_namespace_creation_preserves_incomplete_intent_without_retry(self):
        a.record_path("offline-01").unlink()
        self.read.return_value = ""
        self.live.side_effect = RuntimeError("response lost")
        with self.assertRaisesRegex(RuntimeError, "response lost"):
            a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        record = json.loads(a.record_path("offline-01").read_text())
        self.assertEqual(record["status"], "creating")
        self.assertNotIn("namespace_uid", record)
        self.assertEqual(self.live.call_count, 1)
        with self.assertRaisesRegex(RuntimeError, "run record exists"):
            a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        self.assertEqual(self.live.call_count, 1)

    def test_namespace_creation_records_exact_uid_and_rechecks_cluster_before_write(self):
        a.record_path("offline-01").unlink()
        self.read.return_value = ""
        self.live.side_effect = None
        self.live.return_value = h.subprocess.CompletedProcess([], 0, json.dumps(self.ns), "")
        with patch("builtins.print"), patch.object(a, "capture_baseline", return_value={"ServiceAccount/default": "default-uid", "ConfigMap/kube-root-ca.crt": "ca-uid"}):
            a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        self.assertEqual(self.guard.call_count, 2)
        record = json.loads(a.record_path("offline-01").read_text())
        self.assertEqual(record["namespace_uid"], "namespace-original")
        self.assertEqual(record["status"], "ready")
        self.assertEqual(record["resources"], {})
        self.assertEqual(a.record_path("offline-01").stat().st_mode & 0o777, 0o600)

    def test_baseline_capture_failure_keeps_created_namespace_uid_and_blocks_workloads(self):
        a.record_path("offline-01").unlink()
        self.read.return_value = ""
        self.live.side_effect = None
        self.live.return_value = h.subprocess.CompletedProcess([], 0, json.dumps(self.ns), "")
        with patch.object(a, "capture_baseline", side_effect=RuntimeError("partial discovery")):
            with self.assertRaisesRegex(RuntimeError, "partial discovery"):
                a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        record = json.loads(a.record_path("offline-01").read_text())
        self.assertEqual(record["status"], "baseline-pending")
        self.assertEqual(record["namespace_uid"], "namespace-original")
        with self.assertRaisesRegex(RuntimeError, "incomplete creation"):
            a.create_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.assertEqual(self.live.call_count, 1)

    def test_partial_discovery_before_creation_writes_neither_namespace_nor_intent(self):
        a.record_path("offline-01").unlink()
        self.read.return_value = ""
        self.discovery.side_effect = RuntimeError("incomplete discovery")
        with self.assertRaisesRegex(RuntimeError, "incomplete discovery"):
            a.create_namespace(h.ACCEPTANCE_UUID, "offline-01")
        self.live.assert_not_called()
        self.assertFalse(a.record_path("offline-01").exists())

    def test_cluster_guard_failure_stops_before_namespace_or_resource_write(self):
        self.guard.side_effect = RuntimeError("changed cluster")
        for action in (a.create_fixture, a.annotate_fixture, a.delete_fixture):
            with self.assertRaisesRegex(RuntimeError, "changed cluster"):
                action(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def test_exact_allowlist_and_bounded_cached_pod_templates(self):
        self.assertEqual(set(a.RESOURCES), {"ConfigMap", "Secret", "Pod", "Service", "Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob", "PodDisruptionBudget"})
        selectors = []
        for kind in a.RESOURCES:
            fixture = a.fixture(self.run, kind)
            self.assertLess(len(json.dumps(fixture)), 4096)
            a.ownership(self.run, fixture)
            if kind in ("Deployment", "StatefulSet", "DaemonSet"):
                selectors.append(fixture["spec"]["selector"])
                pod = fixture["spec"]["template"]["spec"]
            elif kind == "Pod":
                pod = fixture["spec"]
            elif kind == "Job":
                pod = fixture["spec"]["template"]["spec"]
            elif kind == "CronJob":
                self.assertTrue(fixture["spec"]["suspend"])
                pod = fixture["spec"]["jobTemplate"]["spec"]["template"]["spec"]
            else:
                continue
            self.assertFalse(pod["automountServiceAccountToken"])
            self.assertNotIn("hostNetwork", pod)
            self.assertNotIn("volumes", pod)
            container = pod["containers"][0]
            self.assertEqual(container["image"], a.IMAGE)
            self.assertEqual(container["imagePullPolicy"], "Never")
            self.assertEqual(container["resources"]["limits"], {"cpu": "100m", "memory": "32Mi"})
        self.assertEqual(len({json.dumps(item, sort_keys=True) for item in selectors}), 3)
        for kind in ("Role", "Namespace", "Node", "PersistentVolumeClaim", "CustomResourceDefinition"):
            with self.assertRaises(RuntimeError):
                a.fixture(self.run, kind)

    def test_create_posts_exact_fixture_without_apply_or_adoption(self):
        created = a.fixture(self.run, "Pod")
        created["metadata"].update(uid="original", resourceVersion="7")
        self.live.side_effect = None
        self.live.side_effect = [h.subprocess.CompletedProcess([], 0, json.dumps(dict(apiVersion="v1", kind="PodList", metadata=dict(resourceVersion="empty-snapshot"), items=[])), ""),
                                 h.subprocess.CompletedProcess([], 0, json.dumps(created), ""),
                                 h.subprocess.CompletedProcess([], 0, json.dumps(created), "")]
        with patch("builtins.print"):
            a.create_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        command = self.live.call_args_list[1].args[0]
        self.assertIn("create", command)
        self.assertIn("--raw", command)
        self.assertNotIn("apply", command)
        self.assertEqual(command[1:5], ["--kubeconfig", h.CONFIG, "--context", self.r["context"]])
        self.assertEqual(json.loads(a.record_path("offline-01").read_text())["resources"], {"Pod/fixture-pod": "original"})
        self.live.reset_mock()
        with self.assertRaisesRegex(RuntimeError, "already recorded"):
            a.create_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def resource(self):
        obj = a.fixture(self.run, "Pod")
        obj["metadata"].update(uid="original", resourceVersion="7")
        self.run["resources"] = {"Pod/fixture-pod": "original"}
        a.save(self.run)
        self.read.side_effect = [json.dumps(self.ns), json.dumps(obj), json.dumps(self.ns), json.dumps(obj)]
        return obj

    def test_unrecorded_and_same_name_replacement_cannot_update_or_delete(self):
        for action in (a.annotate_fixture, a.delete_fixture):
            self.run["resources"] = {}
            a.save(self.run)
            self.read.side_effect = None
            with self.assertRaisesRegex(RuntimeError, "not recorded"):
                action(h.ACCEPTANCE_UUID, "offline-01", "Pod")
            obj = self.resource()
            obj["metadata"]["uid"] = "replacement"
            self.read.side_effect = [json.dumps(self.ns), json.dumps(obj)]
            with self.assertRaisesRegex(RuntimeError, "UID changed"):
                action(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def test_same_uid_foreign_run_resource_cannot_update_or_delete(self):
        for action in (a.annotate_fixture, a.delete_fixture):
            obj = self.resource()
            obj["metadata"]["labels"][a.RUN_LABEL] = "foreign-run"
            self.read.side_effect = [json.dumps(self.ns), json.dumps(obj)]
            with self.assertRaisesRegex(RuntimeError, "ownership changed"):
                action(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def test_delete_preserves_checked_uid_version_and_never_cascades_unchecked_children(self):
        self.resource()
        self.live.side_effect = None
        with patch("builtins.print"):
            a.delete_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        body = json.loads(self.live.call_args.kwargs["data"])
        self.assertEqual(body["preconditions"], dict(uid="original", resourceVersion="7"))
        self.assertEqual(body["propagationPolicy"], "Orphan")
        self.assertEqual(json.loads(a.record_path("offline-01").read_text())["resources"], {"Pod/fixture-pod": "original"})

    def test_update_carries_uid_version_and_conflict_is_never_retried(self):
        self.resource()
        self.live.side_effect = RuntimeError("conflict")
        with self.assertRaisesRegex(RuntimeError, "conflict"):
            a.annotate_fixture(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.assertEqual(self.live.call_count, 1)
        body = json.loads(self.live.call_args.kwargs["data"])
        self.assertEqual(body["metadata"]["uid"], "original")
        self.assertEqual(body["metadata"]["resourceVersion"], "7")

    def test_resource_changed_during_body_preparation_blocks_last_write(self):
        for action in (a.annotate_fixture, a.delete_fixture):
            obj = self.resource()
            changed = copy.deepcopy(obj)
            changed["metadata"]["resourceVersion"] = "8"
            self.read.side_effect = [json.dumps(self.ns), json.dumps(obj), json.dumps(self.ns), json.dumps(changed)]
            with self.assertRaisesRegex(RuntimeError, "resource changed before"):
                action(h.ACCEPTANCE_UUID, "offline-01", "Pod")
        self.live.assert_not_called()

    def test_private_symlink_record_refused(self):
        path = a.record_path("offline-01")
        target = self.state / "foreign.json"
        path.rename(target)
        path.symlink_to(target)
        with self.assertRaisesRegex(RuntimeError, "symlinked"):
            a.load(h.ACCEPTANCE_UUID, "offline-01")
        self.live.assert_not_called()


if __name__ == "__main__":
    unittest.main()
