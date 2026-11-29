"""Offline artifact safety; no Docker, kubeconfig, network or Kubernetes calls."""
import copy
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('provider_render', Path(__file__).with_name('render.py'))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)


class Providers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.index = json.loads((h.HERE / 'SOURCE_INDEX.json').read_text())
        cls.objects = {stage: h.yaml_parse((h.HERE / item['file']).read_bytes()) for stage, item in cls.index['stages'].items()}

    def test_original_sources_and_each_rendered_receipt_match_exact_reviewed_bytes(self):
        for provider, (filename, url, digest) in h.SOURCES.items():
            self.assertEqual(h.sha((h.HERE / 'upstream' / filename).read_bytes()), digest)
            self.assertEqual(self.index['upstream'][provider]['url'], url)
        for stage, metadata in self.index['stages'].items():
            path = h.HERE / metadata['file']
            self.assertEqual(h.sha(path.read_bytes()), metadata['sha256'])
            self.assertEqual(len(self.objects[stage]), metadata['object_count'])
            h.validate(self.objects[stage], h.PRIMARY_UUID)

    def test_source_digest_failure_precedes_yaml_parser_or_any_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'upstream').mkdir()
            filename = h.SOURCES['metrics-server'][0]
            shutil.copyfile(h.HERE / 'upstream' / filename, root / 'upstream' / filename)
            with (root / 'upstream' / filename).open('ab') as output:
                output.write(b'\n')
            with patch.object(h, 'HERE', root), patch.object(h, 'yaml_parse') as parse:
                with self.assertRaisesRegex(RuntimeError, 'digest mismatch'):
                    h.load_source('metrics-server')
                parse.assert_not_called()

    def test_metrics_tls_default_and_alternative_differ_only_at_explicit_kubelet_flag(self):
        strict = self.objects['01-metrics-server']
        alternate = copy.deepcopy(self.objects['01-metrics-server-kind-insecure-kubelet'])
        pod = next(obj for obj in alternate if obj['kind'] == 'Deployment')['spec']['template']['spec']
        self.assertIn('--kubelet-insecure-tls', pod['containers'][0]['args'])
        pod['containers'][0]['args'].remove('--kubelet-insecure-tls')
        self.assertEqual(strict, alternate)
        self.assertTrue(next(obj for obj in strict if obj['kind'] == 'APIService')['spec']['insecureSkipTLSVerify'])
        self.assertIn('/alternatives/', self.index['stages']['01-metrics-server-kind-insecure-kubelet']['file'])

    def test_prometheus_is_single_self_scrape_emptydir_and_finite_query_storage_fixture(self):
        objects = self.objects['02-prometheus']
        self.assertEqual({obj['kind'] for obj in objects}, {'Namespace', 'ConfigMap', 'Deployment', 'Service'})
        config = next(obj for obj in objects if obj['kind'] == 'ConfigMap')['data']['prometheus.yml']
        self.assertEqual(config.count('job_name:'), 1)
        self.assertIn('127.0.0.1:9090', config)
        pod = next(obj for obj in objects if obj['kind'] == 'Deployment')['spec']['template']['spec']
        self.assertFalse(pod['automountServiceAccountToken'])
        self.assertEqual(next(volume for volume in pod['volumes'] if volume['name'] == 'data')['emptyDir'], {'sizeLimit': '512Mi'})
        flags = pod['containers'][0]['args']
        for flag in ('--storage.tsdb.retention.time=1h', '--storage.tsdb.retention.size=128MB', '--storage.tsdb.wal-segment-size=16MB', '--query.max-concurrency=2', '--query.max-samples=100000'):
            self.assertIn(flag, flags)

    def test_argocd_has_only_three_core_workloads_and_project_denies_unselected_sources(self):
        core = self.objects['03-argocd-core']
        self.assertEqual({obj['metadata']['name'] for obj in core if obj['kind'] in ('Deployment', 'StatefulSet')}, {'argocd-application-controller', 'argocd-repo-server', 'argocd-redis'})
        self.assertFalse(any('applicationset' in obj['metadata']['name'] for obj in core))
        for obj in core:
            if obj['kind'] not in h.CLUSTER_KINDS:
                self.assertEqual(obj['metadata']['namespace'], 'argocd')
            self.assertTrue(all(subject.get('namespace') == 'argocd' for subject in obj.get('subjects', []) if subject.get('kind') == 'ServiceAccount'))
        projects = self.objects['03-argocd-project']
        self.assertEqual(len(projects), 1)
        self.assertEqual(projects[0]['spec']['sourceRepos'], [])
        self.assertEqual(projects[0]['spec']['namespaceResourceWhitelist'], [{'group': '', 'kind': 'ConfigMap'}])
        self.assertEqual(projects[0]['spec']['clusterResourceWhitelist'], [])
        self.assertEqual(projects[0]['spec']['destinations'], [{'server': 'https://kubernetes.default.svc', 'namespace': 'kithscope-gitops'}])

    def test_flux_omits_unselected_controllers_crd_groups_bindings_and_notification_endpoint(self):
        objects = self.objects['04-flux']
        self.assertEqual({obj['metadata']['name'] for obj in objects if obj['kind'] == 'Deployment'}, h.SELECTED_FLUX)
        self.assertEqual({obj['spec']['group'] for obj in objects if obj['kind'] == 'CustomResourceDefinition'}, h.FLUX_GROUPS)
        for obj in objects:
            if obj['kind'] == 'ClusterRoleBinding':
                self.assertTrue(all(subject['name'] in h.SELECTED_FLUX for subject in obj['subjects']))
            if obj['kind'] == 'ClusterRole':
                for rule in obj['rules']:
                    self.assertFalse(any(group in ('notification.toolkit.fluxcd.io', 'image.toolkit.fluxcd.io', 'source.extensions.fluxcd.io') for group in rule.get('apiGroups', [])))
            if obj['kind'] == 'Deployment':
                args = obj['spec']['template']['spec']['containers'][0]['args']
                self.assertFalse(any(arg.startswith('--events-addr=') for arg in args))
                self.assertIn('--concurrent=2', args)
        self.assertFalse(any(obj['kind'] == 'ResourceQuota' for obj in objects))

    def test_bad_image_unbounded_resource_public_port_and_host_mount_fail_closed(self):
        for change in ('image', 'quantity', 'host', 'port'):
            objects = copy.deepcopy(self.objects['02-prometheus'])
            deployment = next(obj for obj in objects if obj['kind'] == 'Deployment')
            pod = deployment['spec']['template']['spec']
            if change == 'image': pod['containers'][0]['image'] = 'prometheus:latest'
            if change == 'quantity': pod['containers'][0]['resources']['limits']['memory'] = 'unlimited'
            if change == 'host': pod['volumes'].append({'name': 'host', 'hostPath': {'path': '/Users'}})
            if change == 'port': next(obj for obj in objects if obj['kind'] == 'Service')['spec']['type'] = 'LoadBalancer'
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                h.validate(objects, h.PRIMARY_UUID)

    def test_secondary_or_protected_owner_cannot_render_provider_install(self):
        for owner in ('fb49c8be-4639-4540-a769-c5a3f217d9f1', '0e4fdba0-50bf-4c0a-bc66-8c898ce4c403'):
            with tempfile.TemporaryDirectory() as temporary:
                destination = Path(temporary) / 'must-not-exist'
                with self.assertRaisesRegex(RuntimeError, 'approved primary'):
                    h.render(owner, destination)
                self.assertFalse(destination.exists())


if __name__ == '__main__':
    unittest.main()
