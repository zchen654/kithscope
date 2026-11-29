"""Offline safety invariants. Docker/Kubernetes are always replaced by a fake.

The runner tests invoke only local Python children with synthetic output.
"""
import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('nonui_lab', Path(__file__).with_name('lab.py'))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)


class FakeLab:
    def __init__(self):
        self.calls = []
        self.containers = {}
        self.networks = {}
        self.nodes = {}
        self.system = {}
        self.volumes = {}
        self.image_ids = {'primary': 'sha256:' + 'd' * 64, 'secondary': 'sha256:' + 'e' * 64}
        self.fail = None

    def view(self, role):
        p = h.plan(role)
        return dict(apiVersion='v1', kind='Config', clusters=[dict(name=p['context'], cluster={'server': 'https://127.0.0.1:' + ('44321' if role == 'primary' else '44322'), 'certificate-authority-data': 'synthetic-ca'})],
                    contexts=[dict(name=p['context'], context=dict(cluster=p['context'], user=p['context']))], users=[dict(name=p['context'], user={'client-certificate-data': 'synthetic-certificate', 'client-key-data': 'synthetic-key'})], **{'current-context': p['context']})

    def run(self, role, args, **kwargs):
        args = [str(value) for value in args]
        self.calls.append((role, args))
        if self.fail and self.fail(role, args):
            raise RuntimeError('injected owned-command failure')
        p = h.plan(role)
        if args[0] == str(h.KUBECTL):
            if args[1:] == ['version', '--client', '--output=json']:
                return json.dumps(dict(clientVersion=dict(gitVersion='v1.36.4', platform='darwin/arm64')))
            self.check_config(role, args)
            tail = args[6:]
            if tail[:2] == ['config', 'view']:
                return h.paths(role)['config'].read_text()
            if tail[:3] == ['get', 'namespace', 'kube-system']:
                return json.dumps(dict(metadata=dict(uid=self.system[role])))
            if tail[:2] == ['get', 'nodes']:
                return json.dumps(dict(items=self.nodes[role]))
            if tail[0] in ('wait', 'apply', 'patch', 'drain'):
                return '{}'
            raise AssertionError('unexpected fake kubectl command')
        if args[0] == str(h.KIND):
            self.create_nodes(role)
            return 'synthetic bootstrap complete'
        if args[:3] == ['docker', 'info', '--format']:
            return json.dumps(dict(cpus=18, memory_bytes=16 * 1024 ** 3, architecture='aarch64'))
        if args[:3] == ['docker', 'image', 'inspect']:
            return json.dumps([dict(Id=self.image_ids[role], RepoDigests=['kindest/node@' + p['node_image'].split('@')[1]])])
        if args[:3] == ['docker', 'container', 'ls']:
            selector = args[args.index('--filter') + 1]
            if selector.startswith('id='):
                ids = [value for value in self.containers if value == selector[3:]]
            elif selector.startswith('volume='):
                ids = self.volumes.get(selector[7:], [])
            elif selector.startswith('name='):
                ids = [value for value, obj in self.containers.items() if selector[5:] in obj['Name']]
            else:
                ids = [value for value, obj in self.containers.items() if obj['Config']['Labels'].get('io.x-k8s.kind.cluster') == selector.split('=', 2)[-1]]
            return '\n'.join(ids)
        if args[:3] == ['docker', 'network', 'ls']:
            selector = args[args.index('--filter') + 1]
            return '\n'.join(value for value, obj in self.networks.items() if (selector.startswith('id=') and value == selector[3:]) or (selector.startswith('name=') and selector[5:] in obj['Name']))
        if args[:3] == ['docker', 'network', 'create']:
            network_id = ('a' if role == 'primary' else 'b') * 64
            self.networks[network_id] = dict(Id=network_id, Name=args[-1], Driver='bridge', Scope='local', Labels={h.OWNER: p['uuid'], h.LAB_LABEL: h.LAB}, Containers={})
            return network_id
        if args[:3] == ['docker', 'network', 'inspect']:
            return json.dumps([self.networks[args[-1]]])
        if args[:2] == ['docker', 'inspect']:
            found = self.containers.get(args[-1]) or next((obj for obj in self.containers.values() if obj['Name'] == '/' + args[-1]), None)
            if found is None:
                raise RuntimeError('recorded exact container missing')
            return json.dumps([found])
        if args[:2] == ['docker', 'rm']:
            container_id = args[-1]
            obj = self.containers.pop(container_id)
            for network in self.networks.values():
                network['Containers'].pop(container_id, None)
            for mount in obj['Mounts']:
                self.volumes.pop(mount['Name'], None)
            return container_id
        if args[:3] == ['docker', 'volume', 'ls']:
            name = args[args.index('--filter') + 1].removeprefix('name=')
            return name if name in self.volumes else ''
        if args[:3] == ['docker', 'network', 'rm']:
            network = self.networks.pop(args[-1])
            if network['Containers']:
                raise AssertionError('must never remove a network with endpoints')
            return network['Id']
        raise AssertionError('unexpected fake owned command: ' + repr(args[:3]))

    @staticmethod
    def check_config(role, args):
        if args[1:5] != ['--kubeconfig', str(h.paths(role)['config']), '--context', h.plan(role)['context']]:
            raise AssertionError('explicit lab config/context lost')

    def create_nodes(self, role):
        p = h.plan(role)
        network_id = ('a' if role == 'primary' else 'b') * 64
        network = self.networks[network_id]
        self.nodes[role] = []
        self.system[role] = role + '-kube-system-uid'
        for index, (name, kind_role) in enumerate(h.node_names(p).items()):
            digit = str(index + 1) if role == 'primary' else '3'
            container_id, volume = digit * 64, str(int(digit) + 3) * 64
            ports = {'6443/tcp': [dict(HostIp='127.0.0.1', HostPort='44321' if role == 'primary' else '44322')]} if kind_role == 'control-plane' else {}
            obj = dict(Id=container_id, Name='/' + name, Image=self.image_ids[role], Config=dict(Labels={'io.x-k8s.kind.cluster': p['kind_name'], 'io.x-k8s.kind.role': kind_role}), State=dict(Running=True),
                       NetworkSettings=dict(Networks={network['Name']: dict(NetworkID=network_id)}, Ports=ports), Mounts=[dict(Type='volume', Name=volume, Source='/var/lib/docker/volumes/' + volume + '/_data', Destination='/var', RW=True)])
            self.containers[container_id] = obj
            self.volumes[volume] = [container_id]
            network['Containers'][container_id] = dict(Name=name)
            self.nodes[role].append(dict(metadata=dict(name=name, uid=name + '-uid', labels={h.OWNER: p['uuid'], h.LAB_LABEL: h.LAB}), status=dict(conditions=[dict(type='Ready', status='True')])))
        h.paths(role)['config'].write_text(json.dumps(self.view(role)))
        h.paths(role)['config'].chmod(0o600)


class Safety(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(patch.stopall)
        directory = Path(self.tmp.name).resolve()
        self.state = directory / 'private-state'
        self.state.mkdir(mode=0o700)
        patch.object(h, 'STATE', self.state).start()
        kind = directory / 'kind'
        kind.write_text('synthetic-kind')
        kubectl = directory / 'kubectl'
        kubectl.write_text('synthetic-kubectl')
        patch.object(h, 'KIND', kind).start()
        patch.object(h, 'KUBECTL', kubectl).start()
        patch.object(h, 'KIND_SHA256', h.digest(kind)).start()
        patch.object(h, 'KUBECTL_SHA256', h.digest(kubectl)).start()
        approval = directory / 'approval.json'
        approval.write_text(json.dumps(dict(approval_text='Approve this local lab', protected_existing_cluster=dict(uuid=h.PROTECTED_UUID), clusters=list(h.PLANS.values()))))
        patch.object(h, 'APPROVAL', approval).start()
        self.fake = FakeLab()
        self.run = patch.object(h, 'run', side_effect=self.fake.run).start()
        patch('builtins.print').start()

    def bootstrap(self, role='primary'):
        h.bootstrap(role)
        return json.loads(h.paths(role)['record'].read_text())

    def mutations(self):
        return [args for _, args in self.fake.calls if args[:3] in (['docker', 'network', 'create'], ['docker', 'network', 'rm']) or args[:2] == ['docker', 'rm'] or args[0] == str(h.KIND)]

    def test_two_fixed_plans_private_configs_node_labels_and_independent_networks(self):
        first, second = self.bootstrap(), self.bootstrap('secondary')
        self.assertEqual(len(first['container_ids']), 2)
        self.assertEqual(len(second['container_ids']), 1)
        self.assertNotEqual(first['network_id'], second['network_id'])
        self.assertNotEqual(first['kubeconfig'], second['kubeconfig'])
        self.assertNotEqual(first['node_image'], second['node_image'])
        for role in ('primary', 'secondary'):
            record = h.guard(role)
            cfg = json.loads(h.paths(role)['kind_config'].read_text())
            self.assertEqual(cfg['networking'], dict(apiServerAddress='127.0.0.1'))
            self.assertTrue(all(node['labels'][h.OWNER] == record['uuid'] for node in cfg['nodes']))
            self.assertEqual(h.paths(role)['config'].stat().st_mode & 0o777, 0o600)
            self.assertEqual(h.paths(role)['record'].stat().st_mode & 0o777, 0o600)
            self.assertNotEqual(record['uuid'], h.PROTECTED_UUID)

    def test_preexisting_record_config_or_symlink_refuses_before_runtime(self):
        for key in ('record', 'config', 'kind_config'):
            path = h.paths('primary')[key]
            path.write_text('preserved')
            with self.assertRaisesRegex(RuntimeError, 'no automatic retry'):
                h.bootstrap('primary')
            path.unlink()
        h.paths('primary')['config'].symlink_to(self.state / 'absent')
        with self.assertRaises(RuntimeError):
            h.bootstrap('primary')
        self.run.assert_not_called()

    def test_state_symlink_and_private_file_mode_and_hardlink_are_refused(self):
        foreign = self.state / 'foreign'
        foreign.write_text('private')
        foreign.chmod(0o644)
        with self.assertRaises(RuntimeError):
            h.private_file(foreign)
        foreign.chmod(0o600)
        other = self.state / 'hardlink'
        other.hardlink_to(foreign)
        with self.assertRaises(RuntimeError):
            h.private_file(foreign)
        link = self.state.parent / 'linked-state'
        link.symlink_to(self.state, target_is_directory=True)
        with patch.object(h, 'STATE', link), self.assertRaisesRegex(RuntimeError, 'symlinked'):
            h.bootstrap('primary')
        self.run.assert_not_called()

    def test_approval_or_tool_digest_change_fails_before_runtime(self):
        value = json.loads(h.APPROVAL.read_text())
        value['clusters'][0]['uuid'] = h.PROTECTED_UUID
        h.APPROVAL.write_text(json.dumps(value))
        with self.assertRaisesRegex(RuntimeError, 'approval|approved'):
            h.bootstrap('primary')
        self.run.assert_not_called()

    def test_changed_tools_and_missing_cached_digest_never_create(self):
        h.KUBECTL.write_text('changed')
        with self.assertRaisesRegex(RuntimeError, 'kubectl binary digest'):
            h.bootstrap('primary')
        self.run.assert_not_called()
        h.KUBECTL.write_text('synthetic-kubectl')
        original = self.fake.run
        def missing(role, args, **kwargs):
            if list(args)[:3] == ['docker', 'image', 'inspect']:
                return json.dumps([dict(Id=self.fake.image_ids[role], RepoDigests=['kindest/node@sha256:foreign'])])
            return original(role, args, **kwargs)
        self.run.side_effect = missing
        with self.assertRaisesRegex(RuntimeError, 'not locally cached'):
            h.bootstrap('primary')
        self.assertEqual(self.mutations(), [])
        self.assertFalse(h.paths('primary')['record'].exists())

    def test_name_or_label_collision_and_daemon_failure_are_not_absence(self):
        for kind in ('collision', 'daemon'):
            def reject(role, args, **kwargs):
                if list(args)[:3] == ['docker', 'container', 'ls']:
                    if kind == 'daemon':
                        raise RuntimeError('daemon unavailable')
                    return 'foreign-container'
                return self.fake.run(role, args, **kwargs)
            self.run.side_effect = reject
            with self.assertRaises(RuntimeError):
                h.bootstrap('primary')
            self.assertEqual(self.mutations(), [])
            self.assertFalse(h.paths('primary')['record'].exists())

    def test_failed_bootstrap_retains_durable_intent_and_never_retries_or_adopts(self):
        self.fake.fail = lambda role, args: args[0] == str(h.KIND)
        with self.assertRaises(RuntimeError):
            h.bootstrap('primary')
        record = json.loads(h.paths('primary')['record'].read_text())
        self.assertEqual(record['status'], 'bootstrap-incomplete')
        self.assertEqual(record['phase'], 'failed-no-retry')
        self.assertIn('network_id', record)
        self.assertIn(record['network_id'], self.fake.networks)
        before = list(self.mutations())
        self.fake.fail = None
        with self.assertRaises(RuntimeError):
            h.bootstrap('primary')
        with self.assertRaises(RuntimeError):
            h.guard('primary')
        self.assertEqual(self.mutations(), before)

    def test_same_name_replacement_container_foreign_network_and_public_port_refuse(self):
        record = self.bootstrap()
        cid = next(iter(record['container_ids'].values()))
        original = copy.deepcopy(self.fake.containers[cid])
        obj = self.fake.containers.pop(cid)
        obj['Id'] = 'f' * 64
        self.fake.containers[obj['Id']] = obj
        with self.assertRaises(RuntimeError):
            h.guard('primary')
        self.fake.containers.pop(obj['Id'])
        self.fake.containers[cid] = original
        self.fake.networks[record['network_id']]['Labels'][h.OWNER] = 'foreign'
        with self.assertRaises(RuntimeError):
            h.guard('primary')
        self.fake.networks[record['network_id']]['Labels'][h.OWNER] = record['uuid']
        self.fake.containers[cid]['NetworkSettings']['Ports']['6443/tcp'][0]['HostIp'] = '0.0.0.0'
        with self.assertRaisesRegex(RuntimeError, 'loopback'):
            h.guard('primary')

    def test_node_uid_system_uid_or_uuid_drift_blocks_every_mutation(self):
        self.bootstrap()
        initial = len(self.mutations())
        original = copy.deepcopy(self.fake.nodes['primary'])
        for change in ('node-uid', 'owner-label', 'system-uid'):
            self.fake.nodes['primary'] = copy.deepcopy(original)
            self.fake.system['primary'] = 'primary-kube-system-uid'
            if change == 'node-uid': self.fake.nodes['primary'][0]['metadata']['uid'] = 'replacement'
            if change == 'owner-label': self.fake.nodes['primary'][0]['metadata']['labels'][h.OWNER] = 'foreign'
            if change == 'system-uid': self.fake.system['primary'] = 'replacement'
            with self.assertRaises(RuntimeError):
                h.guarded_kubectl('primary', ['apply', '-f', '/owned-reviewed.json'])
            self.assertEqual(len(self.mutations()), initial)

    def test_config_tamper_and_helper_or_foreign_context_are_not_executed(self):
        record = self.bootstrap()
        before = len(self.fake.calls)
        path = h.paths('primary')['config']
        path.write_text('changed')
        with self.assertRaisesRegex(RuntimeError, 'kubeconfig changed'):
            h.guard('primary')
        self.assertEqual(len(self.fake.calls), before)
        for kind in ('helper', 'context'):
            config = self.fake.view('primary')
            if kind == 'helper': config['users'][0]['user']['exec'] = dict(command='untrusted')
            else: config['contexts'][0]['context']['user'] = 'foreign'
            path.write_text(json.dumps(config))
            with self.assertRaises(RuntimeError):
                h.config_identity('primary', record, initial=True)

    def test_cleanup_removes_only_exact_owned_ids_worker_first_then_empty_owned_network(self):
        primary = self.bootstrap()
        secondary = self.bootstrap('secondary')
        h.cleanup('primary')
        deletes = [args for _, args in self.fake.calls if args[:2] == ['docker', 'rm']]
        self.assertEqual([args[-1] for args in deletes], [primary['container_ids'][primary['kind_name'] + '-worker'], primary['container_ids'][primary['kind_name'] + '-control-plane']])
        self.assertTrue(all(args[2:4] == ['--force', '--volumes'] for args in deletes))
        self.assertNotIn(primary['network_id'], self.fake.networks)
        self.assertIn(secondary['network_id'], self.fake.networks)
        self.assertEqual(h.guard('secondary')['uuid'], secondary['uuid'])
        self.assertFalse(h.paths('primary')['config'].exists())
        tombstone = json.loads(h.paths('primary')['record'].read_text())
        self.assertEqual(tombstone['status'], 'deleted')
        self.assertEqual(tombstone['container_ids'], primary['container_ids'])
        self.assertEqual(tombstone['network_id'], primary['network_id'])
        with self.assertRaises(RuntimeError):
            h.bootstrap('primary')

    def test_foreign_network_endpoint_or_shared_volume_blocks_cleanup_without_deletion(self):
        record = self.bootstrap()
        self.fake.networks[record['network_id']]['Containers']['f' * 64] = dict(Name='foreign')
        before = len(self.mutations())
        with self.assertRaisesRegex(RuntimeError, 'unexpected/missing endpoints'):
            h.cleanup('primary')
        self.assertEqual(len(self.mutations()), before)
        del self.fake.networks[record['network_id']]['Containers']['f' * 64]
        worker = record['container_ids'][record['kind_name'] + '-worker']
        volume = self.fake.containers[worker]['Mounts'][0]['Name']
        self.fake.volumes[volume].append('f' * 64)
        with self.assertRaisesRegex(RuntimeError, 'shared or changed'):
            h.cleanup('primary')
        self.assertEqual(len(self.mutations()), before)

    def test_ambiguous_cleanup_failure_preserves_requested_ids_and_never_replays(self):
        record = self.bootstrap()
        self.fake.fail = lambda role, args: args[:2] == ['docker', 'rm']
        with self.assertRaises(RuntimeError):
            h.cleanup('primary')
        failed = json.loads(h.paths('primary')['record'].read_text())
        self.assertEqual(failed['status'], 'cleanup-incomplete')
        self.assertEqual(failed['phase'], 'failed-no-retry')
        self.assertEqual(len(failed['requested']), 1)
        self.assertEqual(failed['removed'], [])
        before = len(self.fake.calls)
        with self.assertRaises(RuntimeError):
            h.cleanup('primary')
        self.assertEqual(len(self.fake.calls), before)
        self.assertIn(record['network_id'], self.fake.networks)

    def test_kubectl_override_remote_authority_plugin_and_context_writes_refused_before_guard(self):
        cases = [['get', 'pods', '--context', 'foreign'], ['get', 'pods', '-shttps://foreign'], ['get', 'pods', '--token=private'], ['config', 'use-context', 'foreign'], ['untrusted-plugin'], ['apply', '-f', 'https://foreign/manifest'], ['get', '--raw', '//foreign/api']]
        with patch.object(h, 'guard') as guard:
            for args in cases:
                with self.subTest(args=args), self.assertRaises(RuntimeError):
                    h.guarded_kubectl('primary', args)
            guard.assert_not_called()
        self.run.assert_not_called()

    def test_each_guarded_command_rechecks_and_uses_only_fixed_config_context_tool(self):
        with patch.object(h, 'guard', return_value={}) as guard, patch.object(h, 'kubectl', return_value='{}') as kubectl:
            h.guarded_kubectl('primary', ['apply', '-f', '/owned.json'])
            h.guarded_kubectl('primary', ['patch', 'pod', 'synthetic', '-p', '{}'])
            self.assertEqual(guard.call_count, 2)
            self.assertEqual(kubectl.call_count, 2)
        with self.assertRaises(RuntimeError):
            h.plan(h.PROTECTED_UUID)

    def test_lock_serializes_cli_and_does_not_follow_symlinks(self):
        with h.lock():
            with self.assertRaisesRegex(RuntimeError, 'another lab command'):
                with h.lock():
                    self.fail('journal lock was not exclusive')
        (self.state / '.lock').unlink()
        (self.state / '.lock').symlink_to(self.state / 'unrelated')
        with self.assertRaises(OSError):
            with h.lock():
                self.fail('symlink lock must not open')
        self.run.assert_not_called()


class Runner(unittest.TestCase):
    def test_successful_parent_cannot_leave_owned_descendant_or_kill_unrelated_group(self):
        with tempfile.TemporaryDirectory() as temporary:
            owned_marker = Path(temporary) / 'owned-descendant'
            unrelated_marker = Path(temporary) / 'unrelated'
            later = 'import pathlib,sys,time;time.sleep(0.5);pathlib.Path(sys.argv[1]).write_text("finished")'
            unrelated = subprocess.Popen([sys.executable, '-c', later, str(unrelated_marker)], start_new_session=True,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                parent = 'import subprocess,sys;subprocess.Popen([sys.executable,"-c",sys.argv[1],sys.argv[2]],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL);print("parent-finished")'
                self.assertEqual(h.run('primary', [sys.executable, '-c', parent, later, str(owned_marker)]), 'parent-finished\n')
                self.assertEqual(unrelated.wait(timeout=2), 0)
                self.assertTrue(unrelated_marker.exists(), 'a different process group must remain untouched')
                self.assertFalse(owned_marker.exists(), 'the successful parent must not leave a surviving owned descendant')
            finally:
                if unrelated.poll() is None:
                    unrelated.kill()
                    unrelated.wait(timeout=2)

    def test_ignored_term_is_killed_and_final_reap_always_has_a_deadline(self):
        started = time.monotonic()
        with self.assertRaisesRegex(RuntimeError, 'deadline exceeded'):
            h.run('primary', [sys.executable, '-c', 'import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);print("ready",flush=True);time.sleep(10)'], timeout=0.15)
        self.assertLess(time.monotonic() - started, 3, 'TERM grace plus final reap must be bounded')
        child = unittest.mock.Mock(pid=1234567, returncode=None)
        child.wait.side_effect = subprocess.TimeoutExpired('synthetic', h.REAP_TIMEOUT)
        with patch.object(h.os, 'waitid', return_value=object()), patch.object(h.os, 'killpg') as signal_group:
            with self.assertRaisesRegex(RuntimeError, 'could not be reaped within2s'):
                h.stop_owned_group(child, terminate=False)
            child.wait.assert_called_once_with(timeout=h.REAP_TIMEOUT)
            signal_group.assert_called_once_with(child.pid, h.signal.SIGKILL)

    def test_externally_reaped_child_never_signals_a_reusable_process_group(self):
        child = unittest.mock.Mock(pid=1234567, returncode=None)
        with patch.object(h.os, 'waitid', side_effect=ChildProcessError), patch.object(h.os, 'killpg') as signal_group:
            with self.assertRaisesRegex(RuntimeError, 'reaped externally'):
                h.stop_owned_group(child, terminate=True)
            signal_group.assert_not_called()
            child.wait.assert_not_called()

    def test_macos_zombie_only_permission_error_requires_verified_group_membership(self):
        for zombies_only in (True, False):
            child = unittest.mock.Mock(pid=1234567, returncode=None)
            with patch.object(h.os, 'waitid', return_value=object()), patch.object(h.os, 'killpg', side_effect=PermissionError), \
                    patch.object(h, 'group_contains_only_zombies', return_value=zombies_only) as inspect:
                if zombies_only:
                    h.stop_owned_group(child, terminate=False)
                else:
                    with self.assertRaisesRegex(RuntimeError, 'cannot stop'):
                        h.stop_owned_group(child, terminate=False)
                inspect.assert_called_once_with(child)
                child.wait.assert_called_once_with(timeout=h.REAP_TIMEOUT)

    def test_local_python_runner_isolates_config_provider_network_and_caps_output(self):
        with patch.dict(os.environ, {'KUBECONFIG': '/never-read'}):
            result = h.run('primary', [sys.executable, '-c', 'import json,os;print(json.dumps({k:os.environ[k] for k in ("KUBECONFIG","KIND_EXPERIMENTAL_PROVIDER","KIND_EXPERIMENTAL_DOCKER_NETWORK")}))'])
        value = json.loads(result)
        self.assertEqual(value['KUBECONFIG'], str(h.paths('primary')['config']))
        self.assertEqual(value['KIND_EXPERIMENTAL_PROVIDER'], 'docker')
        self.assertEqual(value['KIND_EXPERIMENTAL_DOCKER_NETWORK'], h.plan('primary')['kind_name'] + '-network')
        with patch.object(h, 'MAX_OUTPUT', 1024), self.assertRaisesRegex(RuntimeError, 'output exceeds'):
            h.run('primary', [sys.executable, '-c', 'import sys,time;sys.stdout.write("x"*65536);sys.stdout.flush();time.sleep(1)'])
        with self.assertRaisesRegex(RuntimeError, 'deadline exceeded'):
            h.run('primary', [sys.executable, '-c', 'import time;time.sleep(2)'], timeout=0.03)


if __name__ == '__main__':
    unittest.main()
