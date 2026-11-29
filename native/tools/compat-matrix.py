#!/usr/bin/env python3
"""Kubernetes compatibility matrix: one kind version per run, through the
owned-cluster harness only. Never reads or connects to a default kubeconfig.

    python3 native/tools/compat-matrix.py --profile v1.36 [--keep]

A profile (v1.35, v1.36, v1.37: the minor versions upstream supports) is its
own throwaway UUID-owned cluster: the harness creates it from kind v0.33.0's
pinned node image (already pulled), provisions the fixtures, and deletes it at
the end unless --keep. Without a
profile it uses the long-lived 1.37 cluster, whose read-only tokens must be
current. Writes go only to harness run namespaces, each cleaned up.

Output (logs and summary.json) goes under the ignored
native/artifacts/compat-matrix/<profile>/. Test logs never contain
credentials; the harness prints identities only.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
HARNESS = ROOT / "native/scripts/kithscope-test-cluster"
ACCEPTANCE = ROOT / "native/test-cluster/acceptance.py"
CARGO = ROOT / "native/scripts/cargo-local"

READ_ONLY = [
    "owned_cluster_tests::owned_cluster_readonly_investigation",
    "owned_cluster_tests::owned_cluster_component_investigation",
    "owned_cluster_tests::owned_cluster_component_inspector_opens_specific_container_and_previous_instance",
    "owned_cluster_tests::owned_cluster_component_log_modes_survive_source_changes",
    "owned_cluster_tests::owned_cluster_component_preserves_sessions_across_modes",
    "owned_cluster_tests::owned_cluster_component_yaml_search_survives_unrelated_publication",
    "owned_cluster_tests::owned_cluster_component_permission_recovery",
    "owned_cluster_tests::owned_cluster_component_authentication_recovery",
    "owned_cluster_tests::owned_cluster_multicontainer_logs",
    "owned_cluster_tests::owned_cluster_referenced_ca_and_token_files",
    "owned_cluster_tests::owned_tsx_subscription_and_target_action",
    "owned_cluster_tests::owned_cluster_sustained_watch_recovery",
    "owned_cluster_tests::owned_cluster_component_same_name_replacement",
]
EDITS = [
    ("kithscope-kube", "tests::owned_cluster_edit_journey"),
    ("kithscope-app", "owned_cluster_tests::owned_cluster_component_safe_edit_journey"),
    ("kithscope-app", "owned_cluster_tests::owned_cluster_edit_uses_accepted_client_without_config_reread"),
]
# One run namespace, in this order: later suites use what earlier ones leave.
RUN_A = [
    "acceptance_live_tests::owned_backend_acceptance_crud_conflict_and_original_transport",
    "acceptance_live_tests::owned_backend_acceptance_workloads_and_sessions",
    "acceptance_live_tests::owned_backend_acceptance_observed_terminal_resize",
    "acceptance_live_tests::owned_backend_acceptance_retained_service_forward",
    "acceptance_live_tests::owned_backend_acceptance_terminal_fixture_differential",
    "acceptance_live_tests::owned_backend_acceptance_helm_lifecycle",
]
RUN_B = ["acceptance_live_tests::owned_backend_acceptance_crud_recovery_after_delete_preview_failure"]
SESSIONS = "owned_session_tests::owned_run_app_shell_forward_and_replaced_pod"


def env(profile, **extra):
    e = dict(os.environ, KITHSCOPE_TEST_CLUSTER_PROFILE=profile,
             KITHSCOPE_OWNED_HELM=str(ROOT / ".tools/helm-backend-v3.22.1/helm"))
    e.update(extra)
    return e


def harness(profile, *args, script=HARNESS):
    out = subprocess.run(["python3", str(script), *args], env=env(profile), capture_output=True, text=True, timeout=600)
    if out.returncode != 0:
        raise RuntimeError(f"{script.name} {args[0]} refused: {out.stderr.strip()[-400:]}")
    return out.stdout


class Matrix:
    def __init__(self, profile):
        self.profile = profile
        self.out = ROOT / "native/artifacts/compat-matrix" / (profile or "long-lived")
        self.out.mkdir(parents=True, exist_ok=True)
        self.results = []

    def record(self, name, ok, seconds, note=""):
        self.results.append(dict(name=name, ok=ok, seconds=round(seconds, 1), note=note))
        print(f"{'PASS' if ok else 'FAIL'} {name} ({seconds:.0f}s){' ' + note if note else ''}", flush=True)

    def step(self, name, action):
        start = time.monotonic()
        try:
            note = action() or ""
            self.record(name, True, time.monotonic() - start, note)
            return True
        except Exception as error:  # noqa: BLE001 - every failure is recorded, never hidden
            self.record(name, False, time.monotonic() - start, str(error)[-300:])
            return False

    def cargo(self, crate, test, **extra):
        log = self.out / (test.split("::")[-1] + ".log")
        with open(log, "w") as f:
            done = subprocess.run([str(CARGO), "test", "-p", crate, "--lib", test, "--", "--ignored", "--exact",
                                   "--test-threads=1", "--nocapture"], env=env(self.profile, **extra),
                                  stdout=f, stderr=subprocess.STDOUT, timeout=1800, cwd=ROOT / "native")
        text = log.read_text(errors="replace")
        if done.returncode != 0 or "test result: ok. 1 passed" not in text:
            reason = next((l for l in text.splitlines() if "panicked" in l), "test failed")
            raise RuntimeError(reason)

    def run_namespace(self, run, tests, *, service=False):
        uuid = self.uuid
        if not self.step(f"namespace {run}", lambda: harness(
                self.profile, "namespace-create", "--uuid", uuid, "--run-id", run, script=ACCEPTANCE).strip()):
            return
        try:
            if service:
                harness(self.profile, "create", "--uuid", uuid, "--run-id", run, "--kind", "Service", script=ACCEPTANCE)
            for crate, test in tests:
                self.step(test.split("::")[-1], lambda c=crate, t=test: self.cargo(
                    c, t, KITHSCOPE_BACKEND_ACCEPTANCE_UUID=uuid, KITHSCOPE_BACKEND_ACCEPTANCE_RUN=run,
                    KITHSCOPE_TEST_CLUSTER_UUID=uuid))
        finally:
            self.step(f"cleanup {run}", lambda: harness(self.profile, "cleanup", "--uuid", uuid, "--run-id", run,
                                                        script=ACCEPTANCE).strip())

    def server_version(self):
        out = subprocess.run(["python3", "-I", "-c", (
            "import importlib.machinery, importlib.util, json, sys\n"
            f"l = importlib.machinery.SourceFileLoader('h', {str(HARNESS)!r})\n"
            "s = importlib.util.spec_from_loader(l.name, l); h = importlib.util.module_from_spec(s); l.exec_module(h)\n"
            "r = h.guard(); v = json.loads(h.kubectl(r, 'get', '--raw', '/version'))\n"
            "print(json.dumps(dict(gitVersion=v['gitVersion'], platform=v['platform'])))")],
            env=env(self.profile), capture_output=True, text=True, timeout=120)
        if out.returncode != 0:
            raise RuntimeError(out.stderr.strip()[-300:])
        return json.loads(out.stdout)

    def run(self, keep):
        p = self.profile
        created = False
        try:
            if p:
                created = self.step("create", lambda: harness(p, "create").strip().splitlines()[-1])
                if not created:
                    return
                if not self.step("provision", lambda: harness(p, "provision").strip().splitlines()[-1]):
                    return
            identity = json.loads(harness(p, "identity"))
            self.uuid = identity["uuid"]
            version = self.server_version()
            self.version = version["gitVersion"]
            print(f"cluster {identity['context']} server {self.version} {version['platform']}", flush=True)
            ready = False
            for _ in range(3):
                if self.step("wait-ready", lambda: "fixtures ready" if harness(p, "wait-ready") else ""):
                    ready = True
                    break
            if ready:
                self.step("verify", lambda: "protocol fixtures verified" if harness(p, "verify") else "")
            for test in READ_ONLY:
                self.step(test.split("::")[-1], lambda t=test: self.cargo("kithscope-app", t, KITHSCOPE_TEST_CLUSTER_UUID=self.uuid))
            for crate, test in EDITS:
                self.step(test.split("::")[-1], lambda c=crate, t=test: self.cargo(c, t, KITHSCOPE_TEST_CLUSTER_UUID=self.uuid))
            # A run ID is never reused; this cluster's UUID keeps them apart.
            tag = (p or "v1.37").replace("v", "").replace(".", "") + "-" + self.uuid[:6]
            self.run_namespace(f"m{tag}a", [("kithscope-kube", t) for t in RUN_A])
            self.run_namespace(f"m{tag}b", [("kithscope-kube", t) for t in RUN_B])
            self.run_namespace(f"m{tag}c", [("kithscope-app", SESSIONS)], service=True)
        finally:
            if p and created and not keep:
                self.step("delete", lambda: harness(p, "delete").strip())
            summary = dict(profile=p or "v1.37", server=getattr(self, "version", None),
                           passed=sum(r["ok"] for r in self.results), failed=sum(not r["ok"] for r in self.results),
                           results=self.results)
            (self.out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
            print(f"summary {summary['profile']} server {summary['server']}: {summary['passed']} passed, {summary['failed']} failed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--profile", default="", choices=("", "v1.35", "v1.36", "v1.37"))
    parser.add_argument("--keep", action="store_true", help="leave a profile's cluster running")
    args = parser.parse_args()
    Matrix(args.profile).run(args.keep)


if __name__ == "__main__":
    sys.exit(main())
