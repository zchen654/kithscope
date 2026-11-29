"""Owned-loopback Git/HTTP protocol checks. Never invokes Docker or Kubernetes."""
import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import tarfile
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from unittest.mock import patch

HERE = Path(__file__).resolve().parent

def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, HERE / filename)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value

b = module('owned_source_builder', 'build.py')
s = module('owned_source_server', 'server.py')


def client_env(home):
    return dict(PATH='/usr/bin:/bin', HOME=str(home), LANG='C', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null', GIT_CONFIG_SYSTEM='/dev/null', GIT_TERMINAL_PROMPT='0')


class Sources(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.info = b.write_assets(self.root)
        (self.root / 'tmp').mkdir()
        backend_root = subprocess.run(['/usr/bin/git', '--exec-path'], check=True, stdout=subprocess.PIPE, timeout=5).stdout.decode().strip()
        self.server = s.FixtureServer(('127.0.0.1', 0), self.root, self.root / 'assets', Path(backend_root) / 'git-http-backend', self.root / 'tmp')
        self.thread = threading.Thread(target=self.server.serve_forever, kwargs=dict(poll_interval=0.02), daemon=True)
        self.thread.start()
        self.addCleanup(self.close)
        self.url = 'http://127.0.0.1:' + str(self.server.server_address[1])

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)

    def git(self, *args):
        return subprocess.run(['/usr/bin/git', *args], env=client_env(self.root), stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)

    def get(self, path, *, data=None, headers=None):
        return urllib.request.urlopen(urllib.request.Request(self.url + path, data=data, headers=headers or {}), timeout=5)

    def object_hashes(self):
        return {str(path.relative_to(self.root)): b.sha(path.read_bytes()) for path in sorted((self.root / 'repo.git/objects').glob('*/*')) if path.is_file()}

    def test_smart_git_clone_fetch_two_commits_keeps_database_immutable(self):
        before = self.object_hashes()
        remote = self.url + '/repo.git'
        first = self.git('ls-remote', remote)
        self.assertEqual(first.returncode, 0, first.stderr.decode())
        self.assertIn(self.info['commits']['one'].encode(), first.stdout)
        clone = self.root / 'clone'
        result = self.git('clone', '--depth=1', remote, str(clone))
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        value = json.loads((clone / 'argo/configmap.yaml').read_text())
        self.assertEqual(value['data']['value'], 'one')
        self.assertEqual(value['metadata']['namespace'], 'kithscope-gitops')
        self.assertEqual(value['metadata']['labels']['kithscope.test/owner'], b.OWNER)
        ref = self.root / 'repo.git/refs/heads/main'
        replacement = ref.with_name('main.next')
        replacement.write_text(self.info['commits']['two'] + '\n')
        replacement.replace(ref)  # Models a projected volume update without subPath.
        fetched = self.git('-C', str(clone), 'fetch', 'origin', 'main')
        self.assertEqual(fetched.returncode, 0, fetched.stderr.decode())
        current = self.git('-C', str(clone), 'rev-parse', 'FETCH_HEAD')
        self.assertEqual(current.stdout.decode().strip(), self.info['commits']['two'])
        second = self.git('-C', str(clone), 'show', 'FETCH_HEAD:flux/configmap.yaml')
        self.assertEqual(json.loads(second.stdout)['data']['value'], 'two')
        self.assertEqual(self.object_hashes(), before)

    def test_receive_pack_unknown_paths_credentials_and_oversized_body_are_refused(self):
        before = self.object_hashes()
        for path, data, headers in [('/repo.git/info/refs?service=git-receive-pack', None, {}),
                                    ('/repo.git/git-receive-pack', b'payload', {}),
                                    ('/../server.py', None, {}),
                                    ('/repo.git/info/refs?service=git-upload-pack', None, {'Authorization': 'Bearer not-a-credential'}),
                                    ('/repo.git/git-upload-pack', b'x' * (s.MAX_BODY + 1), {'Content-Type': 'application/x-git-upload-pack-request'})]:
            with self.subTest(path=path), self.assertRaises(urllib.error.URLError) as refused:
                self.get(path, data=data, headers=headers)
            if isinstance(refused.exception, urllib.error.HTTPError):
                self.assertGreaterEqual(refused.exception.code, 400)
                refused.exception.close()
            else:
                self.assertTrue(data and len(data) > s.MAX_BODY, 'only the early oversized-upload close may precede an HTTP reply')
        push = self.git('-C', str(self.root / 'repo.git'), 'push', self.url + '/repo.git', 'main')
        self.assertNotEqual(push.returncode, 0)
        self.assertEqual(self.object_hashes(), before)
        current = self.git('--git-dir=' + str(self.root / 'repo.git'), 'rev-parse', 'refs/heads/main')
        self.assertEqual(current.stdout.decode().strip(), self.info['commits']['one'])

    def test_chart_is_exact_deterministic_archive_and_internal_index(self):
        expected = b.chart_bytes()
        self.assertEqual(b.chart_bytes(), expected)
        with self.get('/charts/kithscope-provider-fixture-0.1.0.tgz') as response:
            actual = response.read()
        self.assertEqual(actual, expected)
        self.assertEqual(b.sha(actual), self.info['chart']['sha256'])
        with self.get('/charts/index.yaml') as response:
            index = response.read().decode()
        self.assertIn(self.info['chart']['sha256'], index)
        self.assertIn('kithscope-provider-fixture-0.1.0.tgz', index)
        with tarfile.open(self.root / 'assets/charts/kithscope-provider-fixture-0.1.0.tgz', 'r:gz') as chart:
            self.assertEqual(set(chart.getnames()), {'kithscope-provider-fixture/Chart.yaml', 'kithscope-provider-fixture/values.yaml', 'kithscope-provider-fixture/templates/configmap.yaml'})
            template = chart.extractfile('kithscope-provider-fixture/templates/configmap.yaml').read().decode()
            self.assertIn('kind: ConfigMap', template)
            self.assertIn('name: kithscope-flux-helm-proof', template)
            self.assertIn('{{ .Release.Namespace }}', template)
            self.assertIn('{{ .Values.value | quote }}', template)
            self.assertTrue(all(item.mtime == 0 and item.uid == item.gid == 0 and item.isfile() for item in chart.getmembers()))

    def test_manifest_repo_ref_is_projected_without_subpath_and_budgets_are_bounded(self):
        objects = [json.loads(document) for document in (self.root / 'source.yaml').read_text().split('\n---\n')]
        deployment = next(obj for obj in objects if obj['kind'] == 'Deployment')
        self.assertEqual(deployment['spec']['replicas'], 1)
        pod = deployment['spec']['template']['spec']
        self.assertFalse(pod['automountServiceAccountToken'])
        self.assertNotIn('hostNetwork', pod)
        container = pod['containers'][0]
        self.assertEqual(container['image'], b.IMAGE)
        self.assertTrue(container['securityContext']['readOnlyRootFilesystem'])
        self.assertFalse(any('subPath' in item for item in container['volumeMounts']))
        repository = next(volume for volume in pod['volumes'] if volume['name'] == 'repository')['projected']
        self.assertEqual(len(repository['sources']), 2)
        self.assertEqual(repository['sources'][1]['configMap']['items'], [{'key': 'main', 'path': 'repo.git/refs/heads/main'}])
        self.assertEqual(next(volume for volume in pod['volumes'] if volume['name'] == 'tmp')['emptyDir']['sizeLimit'], '64Mi')
        self.assertEqual(container['resources']['limits'], {'cpu': '500m', 'memory': '256Mi', 'ephemeral-storage': '128Mi'})
        for obj in objects:
            self.assertEqual(obj['metadata']['labels']['kithscope.test/owner'], b.OWNER)
            if obj['kind'] == 'ConfigMap':
                self.assertLess(len(json.dumps(obj).encode()), 1024 * 1024)
        refs = next(obj for obj in objects if obj['kind'] == 'ConfigMap' and obj['metadata']['name'] == 'kithscope-owned-source-ref')
        self.assertEqual(refs['data']['main'], self.info['commits']['one'] + '\n')
        self.assertFalse(refs.get('immutable', False))
        service = next(obj for obj in objects if obj['kind'] == 'Service')
        self.assertEqual(service['spec']['type'], 'ClusterIP')
        self.assertNotIn('externalIPs', service['spec'])

    def test_git_environment_has_only_exact_owned_safe_directory_and_no_global_changes(self):
        import urllib.parse
        with patch.object(s, 'bounded_cgi', return_value=b'Content-Type: application/x-git-upload-pack-advertisement\r\n\r\n0000') as cgi:
            with self.get('/repo.git/info/refs?service=git-upload-pack', headers={'Git-Protocol': 'version=2'}) as response:
                self.assertEqual(response.status, 200)
            environment = cgi.call_args.args[1]
            self.assertEqual(environment['GIT_CONFIG_KEY_0'], 'safe.directory')
            self.assertEqual(environment['GIT_CONFIG_VALUE_0'], str(self.root / 'repo.git'))
            self.assertEqual(environment['GIT_CONFIG_COUNT'], '2')
            self.assertEqual(environment['GIT_CONFIG_KEY_1'], 'safe.directory')
            self.assertEqual(environment['GIT_CONFIG_VALUE_1'], '.')
            self.assertEqual(cgi.call_args.kwargs['cwd'], (self.root / 'repo.git').resolve())
            self.assertEqual(environment['GIT_CONFIG_GLOBAL'], '/dev/null')
            self.assertEqual(environment['GIT_CONFIG_SYSTEM'], '/dev/null')
            self.assertEqual(environment['HTTP_GIT_PROTOCOL'], 'version=2')
            self.assertNotIn('HTTP_AUTHORIZATION', environment)

    def test_projected_generation_resolves_once_and_rejects_outside_repository(self):
        generation = self.root / '..owned-generation'
        generation.mkdir()
        repository = self.root / 'repo.git'
        repository.rename(generation / 'repo.git')
        repository.symlink_to(generation / 'repo.git', target_is_directory=True)
        with patch.object(s, 'bounded_cgi', return_value=b'Content-Type: application/x-git-upload-pack-advertisement\r\n\r\n0000') as cgi:
            with self.get('/repo.git/info/refs?service=git-upload-pack') as response:
                self.assertEqual(response.status, 200)
            environment = cgi.call_args.args[1]
            self.assertEqual(environment['GIT_CONFIG_VALUE_0'], str(generation / 'repo.git'))
            self.assertEqual(environment['GIT_PROJECT_ROOT'], str(generation))
            self.assertEqual(cgi.call_args.kwargs['cwd'], generation / 'repo.git')
            repository.unlink()
            repository.symlink_to(self.root.parent / 'foreign-repo.git', target_is_directory=True)
            with self.assertRaises(urllib.error.HTTPError) as refused:
                self.get('/repo.git/info/refs?service=git-upload-pack')
            refused.exception.close()
            self.assertEqual(cgi.call_count, 1)

    def test_output_and_process_deadlines_fail_without_unbounded_reap(self):
        environment = dict(PATH='/usr/bin:/bin', TMPDIR=str(self.root / 'tmp'))
        helper = self.root / 'too-much-output'
        helper.write_text('#!' + os.sys.executable + '\nimport sys\nsys.stdout.write("x"*65536)\n')
        helper.chmod(0o700)
        with patch.object(s, 'MAX_OUTPUT', 1024), self.assertRaises(RuntimeError):
            s.bounded_cgi(helper, environment, b'')
        helper.write_text('#!' + os.sys.executable + '\nimport signal,time\nsignal.signal(signal.SIGTERM,signal.SIG_IGN)\ntime.sleep(10)\n')
        started = time.monotonic()
        with patch.object(s, 'CGI_TIMEOUT', 0.15), self.assertRaises(RuntimeError):
            s.bounded_cgi(helper, environment, b'')
        self.assertLess(time.monotonic() - started, 3)

    def test_connection_admission_is_finite_and_health_never_needs_git(self):
        sockets = [socket.create_connection(self.server.server_address, timeout=1) for _ in range(s.MAX_CONNECTIONS)]
        try:
            deadline = time.monotonic() + 1
            while self.server.slots._value and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertEqual(self.server.slots._value, 0)
            extra = socket.create_connection(self.server.server_address, timeout=1)
            try:
                extra.sendall(b'GET /healthz HTTP/1.1\r\nHost: owned\r\n\r\n')
                try:
                    self.assertEqual(extra.recv(1), b'')
                except ConnectionResetError:
                    pass
            finally:
                extra.close()
        finally:
            for client in sockets:
                client.close()
        deadline = time.monotonic() + 1
        while self.server.slots._value != s.MAX_CONNECTIONS and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertEqual(self.server.slots._value, s.MAX_CONNECTIONS)
        with patch.object(s, 'bounded_cgi', side_effect=AssertionError('health must not invoke Git')):
            with self.get('/healthz') as response:
                self.assertEqual(response.read(), b'ok\n')


if __name__ == '__main__':
    unittest.main()
