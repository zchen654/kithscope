"""Safety regressions. No Docker, kubeconfig or network use."""
import base64
import copy
import importlib.machinery
from contextlib import ExitStack
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / 'scripts/kithscope-test-cluster'
loader = importlib.machinery.SourceFileLoader('harness', str(SOURCE))
spec = importlib.util.spec_from_loader(loader.name, loader)
h = importlib.util.module_from_spec(spec)
loader.exec_module(h)


class Safety(unittest.TestCase):
    def test_bounded_read_limits_before_decoding_and_rejects_invalid_invocation_before_spawn(self):
        result = h.run([h.sys.executable, '-c', 'print("offline-fixture")'], max_stdout_bytes=1024)
        self.assertEqual(result.stdout, 'offline-fixture\n')
        with self.assertRaisesRegex(RuntimeError, 'output limit'):
            h.run([h.sys.executable, '-c', 'import sys;sys.stdout.write("x"*65536)'], max_stdout_bytes=1024)
        with patch.object(h.subprocess, 'Popen') as spawn:
            with self.assertRaisesRegex(RuntimeError, 'bounded-read invocation'):
                h.run(['never-start'], data='private', max_stdout_bytes=1024)
            spawn.assert_not_called()

    def test_guard_denial_never_mutates(self):
        with patch.object(h, 'guard', side_effect=RuntimeError('mismatch')), patch.object(h, 'run') as run:
            with self.assertRaises(RuntimeError):
                h.mutate('delete', 'pod', 'same-name')
            run.assert_not_called()

    def test_each_mutation_rechecks(self):
        with patch.object(h, 'guard', return_value={'context': 'explicit'}) as guard, patch.object(h, 'run') as run:
            h.mutate('apply', '-f', '-', data='{}')
            h.mutate('delete', 'pod', 'same-name')
            self.assertEqual(guard.call_count, 2)
            self.assertEqual(run.call_args.args[0][1:5], ['--kubeconfig', h.CONFIG, '--context', 'explicit'])

    def test_deleted_and_incomplete_records_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / 'ownership.json'
            with patch.object(h, 'RECORD', record), patch.object(h, 'config_identity') as config:
                for status in ('creating', 'deleted'):
                    record.write_text(json.dumps({'status': status}))
                    with self.assertRaises(RuntimeError):
                        h.guard()
                config.assert_not_called()

    def test_same_name_changed_container_rejected(self):
        response = type('R', (), {'stdout': json.dumps([{'Id': 'replacement', 'Config': {'Labels': {'io.x-k8s.kind.cluster': 'owned'}}}])})()
        with patch.object(h, 'run', return_value=response):
            with self.assertRaises(RuntimeError):
                h.inspect_container({'name': 'owned', 'container_id': 'original'})

    def test_config_tamper_rejected_before_kubectl(self):
        with tempfile.TemporaryDirectory() as tmp:
            config = Path(tmp) / 'admin.kubeconfig'
            config.write_text('changed')
            with patch.object(h, 'CONFIG', config), patch.object(h, 'kubectl') as kubectl:
                with self.assertRaises(RuntimeError):
                    h.config_identity({'kubeconfig_sha256': 'original'})
                kubectl.assert_not_called()

    def test_a_matrix_profile_sets_aside_only_a_deleted_tombstone(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            record, config = state / 'ownership.json', state / 'admin.kubeconfig'
            with ExitStack() as stack:
                stack.enter_context(patch.object(h, 'STATE', state))
                stack.enter_context(patch.object(h, 'RECORD', record))
                stack.enter_context(patch.object(h, 'CONFIG', config))
                stack.enter_context(patch.object(h, 'PROFILE', 'v1.36'))
                run = stack.enter_context(patch.object(h, 'run'))
                for status in ('ready', 'creating'):
                    record.write_text(json.dumps({'uuid': '12345678-aaaa', 'status': status}))
                    with self.assertRaisesRegex(RuntimeError, 'one-cluster record already exists'):
                        h.create()
                    run.assert_not_called()
                record.write_text(json.dumps({'uuid': '12345678-aaaa', 'status': 'deleted'}))
                with patch.object(h, 'KIND', state / 'missing-kind'), self.assertRaisesRegex(RuntimeError, 'kind'):
                    h.create()
                self.assertTrue((state / 'ownership-12345678.deleted.json').is_file())
                self.assertFalse(record.exists())
                run.assert_not_called()
            record.write_text(json.dumps({'uuid': '12345678-bbbb', 'status': 'deleted'}))
            with patch.object(h, 'STATE', state), patch.object(h, 'RECORD', record), patch.object(h, 'CONFIG', config), \
                    patch.object(h, 'PROFILE', ''), patch.object(h, 'run') as run:
                with self.assertRaisesRegex(RuntimeError, 'one-cluster record already exists'):
                    h.create()
                run.assert_not_called()

    def test_create_refuses_existing_record_before_runtime(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / 'ownership.json'
            record.write_text('{}')
            with patch.object(h, 'RECORD', record), patch.object(h, 'run') as run:
                with self.assertRaises(RuntimeError):
                    h.create()
                run.assert_not_called()

    def test_foreign_node_uuid_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = Path(tmp) / 'ownership.json'
            record.write_text(json.dumps(dict(status='ready', project=str(h.ROOT), kubeconfig=str(h.CONFIG),
                                             uuid='c063f4b2-42e5-4423-b2fe-5bb746830be4', kube_system_uid='system')))
            with patch.object(h, 'RECORD', record), patch.object(h, 'config_identity'), \
                    patch.object(h, 'inspect_container'), patch.object(h, 'kubectl', side_effect=[
                        json.dumps({'metadata': {'uid': 'system'}}),
                        json.dumps({'items': [{'metadata': {'labels': {h.LABEL: 'foreign'}}}]})]):
                with self.assertRaisesRegex(RuntimeError, 'ownership UUID mismatch'):
                    h.guard()

    def test_deadline_stops_owned_process_group(self):
        child = unittest.mock.Mock(pid=654321)
        child.communicate.side_effect = [h.subprocess.TimeoutExpired(['kind'], 600), ('', '')]
        with patch.object(h.subprocess, 'Popen', return_value=child), patch.object(h.os, 'killpg') as kill:
            with self.assertRaisesRegex(RuntimeError, 'deadline'):
                h.run(['kind', 'create'])
            kill.assert_called_once_with(654321, h.signal.SIGTERM)

    def test_subprocess_environment_always_isolates_config(self):
        result = type('R', (), {'returncode': 0, 'communicate': lambda self, **kw: ('', '')})()
        with patch.object(h.subprocess, 'Popen', return_value=result) as run:
            h.run(['docker', 'version'])
            self.assertEqual(run.call_args.kwargs['env']['KUBECONFIG'], str(h.CONFIG))


class EditorSafety(unittest.TestCase):
    def test_editor_updates_only_named_synthetic_resources_and_inspector_is_unchanged(self):
        fixtures = json.loads((SOURCE.parents[1] / 'test-cluster/fixtures.json').read_text())['items']
        role = next(item for item in fixtures if item['kind'] == 'Role' and item['metadata']['name'] == 'edit-synthetic')
        self.assertEqual(role['metadata']['namespace'], 'kithscope-lab')
        self.assertEqual(role['rules'], [
            {'apiGroups': [''], 'resources': ['pods'], 'resourceNames': ['same-name'], 'verbs': ['update']},
            {'apiGroups': ['apps'], 'resources': ['deployments'], 'resourceNames': ['healthy'], 'verbs': ['update']},
        ])
        binding = next(item for item in fixtures if item['kind'] == 'RoleBinding' and item['metadata']['name'] == 'edit-synthetic')
        self.assertEqual(binding['subjects'], [{'kind': 'ServiceAccount', 'name': 'editor', 'namespace': 'kithscope-lab'}])
        inspect = next(item for item in fixtures if item['kind'] == 'Role' and item['metadata']['name'] == 'inspect')
        self.assertTrue(all(set(rule['verbs']) <= {'get', 'list', 'watch'} for rule in inspect['rules']))


class ReadinessSafety(unittest.TestCase):
    @staticmethod
    def pods():
        return json.dumps({'items': [
            {'metadata': {'name': 'healthy', 'labels': {'app': 'healthy'}},
             'status': {'containerStatuses': [{'ready': True}, {'ready': True}]}},
            {'metadata': {'name': 'crashing', 'uid': 'actual-uid', 'labels': {'app': 'crashing', 'kithscope.test/scenario': 'previous-exit42-current-unready'}},
             'spec': {'containers': [{'command': ['sh', '-c', 'sleep 30; exit 42']}]},
             'status': {'containerStatuses': [{'restartCount': 1, 'ready': False, 'state': {'running': {}},
                                               'lastState': {'terminated': {'exitCode': 42}}}]}}
        ]})

    def test_readiness_requires_both_actual_log_markers(self):
        with patch.object(h, 'guard', return_value={}), patch.object(h, 'kubectl', side_effect=[
                self.pods(), 'kithscope synthetic current sequence=1', 'kithscope synthetic failure exit=42',
                json.dumps({'items': [{'reason': 'Unhealthy', 'message': 'Readiness probe failed: synthetic'}]})]), \
                patch.object(h.time, 'monotonic', return_value=0), patch('builtins.print') as output:
            h.wait_ready()
            self.assertTrue(json.loads(output.call_args.args[0])['previous_marker'])

    def test_http200_kubelet_error_body_does_not_count_as_previous_logs(self):
        with patch.object(h, 'guard', return_value={}), patch.object(h, 'kubectl', side_effect=[
                self.pods(), 'kithscope synthetic current sequence=1', 'unable to retrieve container logs for fixture-id',
                json.dumps({'items': [{'reason': 'Unhealthy', 'message': 'Readiness probe failed: synthetic'}]})]), \
                patch.object(h.time, 'monotonic', side_effect=[0, 0, 121]), patch.object(h.time, 'sleep'), \
                patch('builtins.print') as output:
            with self.assertRaisesRegex(RuntimeError, 'current/previous marker'):
                h.wait_ready()
            output.assert_not_called()

    def test_ready_container_is_not_accepted_as_failure_fixture(self):
        values = json.loads(self.pods())
        values['items'][1]['status']['containerStatuses'][0]['ready'] = True
        with patch.object(h, 'guard', return_value={}), patch.object(h, 'kubectl', return_value=json.dumps(values)), \
                patch.object(h.time, 'monotonic', side_effect=[0, 0, 121]), patch.object(h.time, 'sleep'), \
                patch('builtins.print') as output:
            with self.assertRaisesRegex(RuntimeError, 'readiness deadline'):
                h.wait_ready()
            output.assert_not_called()

    def test_readiness_requires_actual_probe_failure_event(self):
        with patch.object(h, 'guard', return_value={}), patch.object(h, 'kubectl', side_effect=[
                self.pods(), 'kithscope synthetic current sequence=1', 'kithscope synthetic failure exit=42', '{"items":[]}']), \
                patch.object(h.time, 'monotonic', side_effect=[0, 0, 121]), patch.object(h.time, 'sleep'), \
                patch('builtins.print') as output:
            with self.assertRaisesRegex(RuntimeError, 'Event unavailable'):
                h.wait_ready()
            output.assert_not_called()


class ResumeSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        state = Path(self.tmp.name)
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        for attr, value in (('STATE', state), ('RECORD', state / 'ownership.json'),
                            ('CONFIG', state / 'admin.kubeconfig'), ('KIND', state / 'kind')):
            self.stack.enter_context(patch.object(h, attr, value))
        h.KIND.write_text('verified-test-tool')
        self.stack.enter_context(patch.object(h, 'KIND_SHA256', h.digest(h.KIND)))
        self.identity = '0e4fdba0-50bf-4c0a-bc66-8c898ce4c403'
        name = 'kithscope-alpha-' + self.identity[:8]
        self.record = dict(uuid=self.identity, name=name, context='kind-' + name,
                           project=str(h.ROOT), kubeconfig=str(h.CONFIG), status='creating', node_image=h.IMAGE)
        self.write_record()
        (h.STATE / 'kind.json').write_text(json.dumps(h.expected_kind(self.record)))

    def write_record(self):
        h.RECORD.write_text(json.dumps(self.record))

    @staticmethod
    def response(stdout=''):
        return h.subprocess.CompletedProcess([], 0, stdout, '')

    def cached_image(self):
        return self.response(json.dumps(['kindest/node@' + h.IMAGE.split('@')[1]]))

    def test_exact_resume_keeps_intent_and_uses_two_successful_inventories(self):
        before = h.RECORD.read_bytes()
        with patch.object(h, 'run', side_effect=[self.cached_image(), self.response(), self.response()]) as run, patch.object(h, 'bootstrap') as bootstrap:
            h.resume(self.identity)
            bootstrap.assert_called_once_with(self.record)
            self.assertEqual(h.RECORD.read_bytes(), before)
            self.assertIn('name=' + self.record['name'], run.call_args_list[1].args[0])
            self.assertIn('label=io.x-k8s.kind.cluster=' + self.record['name'], run.call_args_list[2].args[0])

    def test_changed_intent_and_ready_identity_refuse_before_runtime(self):
        for key, value in (('uuid', 'foreign'), ('name', 'foreign'), ('context', 'foreign'),
                           ('project', '/foreign'), ('kubeconfig', '/foreign'), ('status', 'ready'),
                           ('node_image', 'foreign'), ('endpoint', 'https://127.0.0.1:1')):
            with self.subTest(key=key):
                changed = dict(self.record, **{key: value})
                h.RECORD.write_text(json.dumps(changed))
                with patch.object(h, 'run') as run, patch.object(h, 'bootstrap') as bootstrap:
                    with self.assertRaises(RuntimeError):
                        h.resume(self.identity)
                    run.assert_not_called()
                    bootstrap.assert_not_called()

    def test_existing_admin_configuration_refuses(self):
        h.CONFIG.write_text('never-read')
        with patch.object(h, 'run') as run:
            with self.assertRaisesRegex(RuntimeError, 'admin kubeconfig'):
                h.resume(self.identity)
            run.assert_not_called()

    def test_changed_persisted_kind_config_refuses(self):
        (h.STATE / 'kind.json').write_text('{}')
        with patch.object(h, 'run') as run:
            with self.assertRaisesRegex(RuntimeError, 'persisted kind configuration'):
                h.resume(self.identity)
            run.assert_not_called()

    def test_failed_inventory_is_not_absence(self):
        with patch.object(h, 'run', side_effect=[self.cached_image(), RuntimeError('daemon unavailable')]), patch.object(h, 'bootstrap') as bootstrap:
            with self.assertRaisesRegex(RuntimeError, 'daemon unavailable'):
                h.resume(self.identity)
            bootstrap.assert_not_called()

    def test_name_or_label_collision_is_never_adopted(self):
        for values in ([self.cached_image(), self.response('occupied')],
                       [self.cached_image(), self.response(), self.response('labelled-node')]):
            with patch.object(h, 'run', side_effect=values), patch.object(h, 'bootstrap') as bootstrap:
                with self.assertRaisesRegex(RuntimeError, 'refusing adoption'):
                    h.resume(self.identity)
                bootstrap.assert_not_called()

    def test_wrong_cached_digest_refuses(self):
        with patch.object(h, 'run', return_value=self.response('["kindest/node@sha256:foreign"]')), patch.object(h, 'bootstrap') as bootstrap:
            with self.assertRaisesRegex(RuntimeError, 'node digest'):
                h.resume(self.identity)
            bootstrap.assert_not_called()


class RenewalSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.state = Path(self.tmp.name)
        self.state.chmod(0o700)
        self.stack.enter_context(patch.object(h, 'STATE', self.state))
        self.r = dict(uuid=h.ACCEPTANCE_UUID, name='kithscope-alpha-0e4fdba0',
                      context='kind-kithscope-alpha-0e4fdba0', endpoint='https://127.0.0.1:12345')
        self.guard = self.stack.enter_context(patch.object(h, 'guard', return_value=self.r))
        self.configs = {}
        self.tokens = []
        self.clusters = [dict(name='owned', cluster={'server': self.r['endpoint'], 'certificate-authority-data': 'synthetic-ca'})]
        for account in h.READONLY_ACCOUNTS:
            cfg = dict(apiVersion='v1', kind='Config', clusters=self.clusters,
                       contexts=[dict(name=self.r['context'], context=dict(cluster='owned', user=account, namespace='kithscope-lab'))],
                       users=[dict(name=account, user=dict(token=self.token(account)))],
                       **{'current-context': self.r['context']})
            self.configs[account] = cfg
            self.write(account, cfg)
        self.kubectl = self.stack.enter_context(patch.object(h, 'kubectl', side_effect=self.fake_kubectl))
        self.run = self.stack.enter_context(patch.object(h, 'run', side_effect=AssertionError('unexpected command')))
        self.stack.enter_context(patch('builtins.print'))

    @staticmethod
    def token(account, uid=None, **changes):
        claims = {'sub': 'system:serviceaccount:kithscope-lab:' + account,
                  'kubernetes.io': {'namespace': 'kithscope-lab', 'serviceaccount': {'name': account, 'uid': uid or account + '-uid'}}}
        claims.update(changes)
        payload = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=')
        return 'synthetic.' + payload + '.signature'

    def write(self, account, cfg):
        path = h.STATE / (account + '.kubeconfig')
        path.write_text(json.dumps(cfg))
        path.chmod(0o600)

    def fake_kubectl(self, record, *args):
        if args[0] == 'config':
            return json.dumps({'clusters': self.clusters})
        account = args[4]
        if args[2:4] == ('get', 'serviceaccount'):
            return json.dumps({'metadata': {'name': account, 'namespace': 'kithscope-lab', 'uid': account + '-uid'}})
        if args[2:4] == ('create', 'token'):
            self.tokens.append(account)
            self.assertEqual(args, ('-n', 'kithscope-lab', 'create', 'token', account, '--duration=24h'))
            return self.token(account) + '\n'
        raise AssertionError('unexpected kubectl operation')

    def test_only_three_exact_token_requests_and_private_local_configs(self):
        editor = h.STATE / 'editor.kubeconfig'
        editor.write_text('preserved-editor')
        h.renew_readonly(h.ACCEPTANCE_UUID)
        self.assertEqual(self.tokens, list(h.READONLY_ACCOUNTS))
        self.assertEqual(editor.read_text(), 'preserved-editor')
        self.assertEqual(self.guard.call_count, 4)
        self.run.assert_not_called()
        for account in h.READONLY_ACCOUNTS:
            path = h.STATE / (account + '.kubeconfig')
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(json.loads(path.read_text()), self.configs[account])
        self.assertFalse(list(h.STATE.glob('.private-*')))

    def test_missing_or_changed_last_identity_blocks_all_token_requests(self):
        for mode in ('missing', 'uid'):
            path = h.STATE / 'list-only.kubeconfig'
            if mode == 'missing':
                path.unlink()
            else:
                cfg = copy.deepcopy(self.configs['list-only'])
                cfg['users'][0]['user']['token'] = self.token('list-only', uid='replacement')
                self.write('list-only', cfg)
            with self.assertRaises(RuntimeError):
                h.renew_readonly(h.ACCEPTANCE_UUID)
            self.assertEqual(self.tokens, [])

    def test_config_context_transport_or_helper_tamper_blocks_before_issuance(self):
        changes = []
        for kind in ('context', 'ca', 'helper', 'foreign-user', 'foreign-namespace'):
            cfg = copy.deepcopy(self.configs['inspector'])
            if kind == 'context': cfg['current-context'] = 'foreign'
            if kind == 'ca': cfg['clusters'][0]['cluster']['certificate-authority-data'] = 'foreign'
            if kind == 'helper': cfg['users'][0]['user']['exec'] = {'command': 'untrusted'}
            if kind == 'foreign-user': cfg['contexts'][0]['context']['user'] = 'editor'
            if kind == 'foreign-namespace': cfg['contexts'][0]['context']['namespace'] = 'foreign'
            changes.append(cfg)
        for cfg in changes:
            self.write('inspector', cfg)
            with self.assertRaises(RuntimeError):
                h.renew_readonly(h.ACCEPTANCE_UUID)
            self.assertEqual(self.tokens, [])

    def test_no_uuid_foreign_uuid_or_changed_record_cannot_renew(self):
        for identity in (None, 'foreign', 'c063f4b2-42e5-4423-b2fe-5bb746830be4'):
            with self.assertRaises(RuntimeError):
                h.renew_readonly(identity)
        self.r['context'] = 'foreign'
        with self.assertRaises(RuntimeError):
            h.renew_readonly(h.ACCEPTANCE_UUID)
        self.assertEqual(self.tokens, [])

    def test_symlink_or_public_credentials_are_not_replaced(self):
        path = h.STATE / 'list-only.kubeconfig'
        path.chmod(0o644)
        with self.assertRaises(RuntimeError):
            h.renew_readonly(h.ACCEPTANCE_UUID)
        path.chmod(0o600)
        target = h.STATE / 'foreign'
        path.rename(target)
        path.symlink_to(target)
        with self.assertRaises(RuntimeError):
            h.renew_readonly(h.ACCEPTANCE_UUID)
        self.assertEqual(self.tokens, [])

    def test_token_failure_preserves_all_original_configs_without_retry(self):
        originals = {account: (h.STATE / (account + '.kubeconfig')).read_bytes() for account in h.READONLY_ACCOUNTS}
        def denied(record, *args):
            if args[2:4] == ('create', 'token') and args[4] == 'namespace-denied':
                raise RuntimeError('token refused')
            return self.fake_kubectl(record, *args)
        self.kubectl.side_effect = denied
        with self.assertRaisesRegex(RuntimeError, 'token refused'):
            h.renew_readonly(h.ACCEPTANCE_UUID)
        self.assertEqual(self.tokens, ['inspector'])
        for account, original in originals.items():
            self.assertEqual((h.STATE / (account + '.kubeconfig')).read_bytes(), original)

    def test_changed_guard_between_token_requests_stops_issuance(self):
        self.guard.side_effect = [self.r, self.r, RuntimeError('container changed')]
        with self.assertRaisesRegex(RuntimeError, 'container changed'):
            h.renew_readonly(h.ACCEPTANCE_UUID)
        self.assertEqual(self.tokens, ['inspector'])


if __name__ == '__main__':
    unittest.main()
