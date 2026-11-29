#!/usr/bin/env python3
"""Only the two explicitly approved fresh non-UI kind clusters. No default config.

Root coordinates all live execution. Importing this module never invokes a tool.
Incomplete bootstrap/cleanup records are durable and cannot be automatically retried.
"""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import signal
import stat
import subprocess
import sys
import time
from urllib.parse import urlsplit
import uuid

ROOT = Path(__file__).resolve().parents[2]
STATE = ROOT / 'native/artifacts/non-ui-lab-20261107'
# Each operator records their own approval locally; it is never committed.
APPROVAL = ROOT / 'native/artifacts/non-ui-lab/LAB_APPROVAL.json'
KIND = ROOT / '.tools/kind-v0.33.0/kind'
KIND_SHA256 = '0c8c7dbe5e23594a198b786c4bc13dacc101fa6196b0cb0b23a1ca44e61f4b4f'
KUBECTL = ROOT / '.tools/kubectl-v1.36.4/kubectl'
KUBECTL_SHA256 = 'c9e4f713d6fee0043a3d835cca13077cda2bc0973840eb9779360df0b5bdfc69'
OWNER = 'kithscope.test/owner'
LAB_LABEL = 'kithscope.test/lab'
LAB = 'non-ui-20261107'
PROTECTED_UUID = '0e4fdba0-50bf-4c0a-bc66-8c898ce4c403'
PLANS = {
    'primary': dict(role='primary', uuid='8221c5d1-9a58-48c5-98ad-1c7771b5cbae', kind_name='kithscope-nonui-8221c5d1', context='kind-kithscope-nonui-8221c5d1', nodes=2,
                    node_image='kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed'),
    'secondary': dict(role='secondary', uuid='fb49c8be-4639-4540-a769-c5a3f217d9f1', kind_name='kithscope-nonui-fb49c8be', context='kind-kithscope-nonui-fb49c8be', nodes=1,
                      node_image='kindest/node:v1.35.8@sha256:07b2536e30b803ed61d1677a79df6115f798ce64c80f9e22f6ed45afd09323c0'),
}
MAX_OUTPUT = 16 * 1024 * 1024
PROCESS_POLL = 0.05
STOP_GRACE = 0.25
REAP_TIMEOUT = 2


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def plan(role):
    require(role in PLANS, 'select primary or secondary explicitly')
    return dict(PLANS[role])


def paths(role):
    plan(role)
    return dict(record=STATE / (role + '.json'), config=STATE / (role + '.kubeconfig'), kind_config=STATE / (role + '-kind.json'))


def private_file(path, *, limit=1024 * 1024):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o600
            and info.st_nlink == 1 and info.st_size <= limit, 'private regular owner-only file required')


def private_state(*, create=False):
    require(STATE.resolve() == STATE and not STATE.is_symlink(), 'symlinked lab state or ancestor')
    if create:
        STATE.mkdir(parents=True, exist_ok=True, mode=0o700)
    info = STATE.stat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700, 'private lab state mode0700 required')


def write_private(path, value, *, new=False):
    private_state()
    require(path.parent == STATE, 'lab output outside dedicated state')
    if path.exists() or path.is_symlink():
        require(not new, 'existing lab output; no overwrite/adoption')
        private_file(path)
    data = (json.dumps(value, indent=2) + '\n').encode()
    require(len(data) <= 1024 * 1024, 'lab journal/input exceeds1MiB')
    temporary = STATE / ('.write-' + str(uuid.uuid4()))
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        with os.fdopen(fd, 'wb') as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def approval():
    require(APPROVAL.is_file() and not APPROVAL.is_symlink() and APPROVAL.stat().st_size <= 65536, 'missing explicit lab approval record')
    value = json.loads(APPROVAL.read_text())
    require(value.get('approval_text') == 'Approve this local lab' and value.get('protected_existing_cluster', {}).get('uuid') == PROTECTED_UUID,
            'lab approval identity changed')
    clusters = value.get('clusters', [])
    require(len(clusters) == 2, 'approval must name exactly two planned clusters')
    for expected in PLANS.values():
        matches = [item for item in clusters if item.get('role') == expected['role']]
        require(len(matches) == 1 and all(matches[0].get(key) == expected[key] for key in ('role', 'uuid', 'kind_name', 'context', 'nodes')),
                'approved lab plan differs from immutable UUID/name/context/node-count intent')
        require('node_image' not in matches[0] or matches[0]['node_image'] == expected['node_image'], 'approved node image differs')
    return digest(APPROVAL)


@contextmanager
def lock():
    private_state(create=True)
    fd = os.open(STATE / '.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(fd)
        require(info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o600 and info.st_nlink == 1, 'invalid lab journal lock')
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError('another lab command is active; no action started') from None
        yield
    finally:
        os.close(fd)


def exited_without_reaping(child):
    """Keep the leader PID reserved until its process group has been stopped."""
    require(child.returncode is None, 'owned child was already reaped; no group signal is safe')
    try:
        return os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None
    except ChildProcessError:
        raise RuntimeError('owned child was reaped externally; no process-group signal attempted') from None


def group_contains_only_zombies(child):
    """macOS may return EPERM when killpg sees only unreaped zombies."""
    probe = subprocess.Popen(['/bin/ps', '-o', 'pid=,pgid=,stat=', '-g', str(child.pid)], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        try:
            output, _ = probe.communicate(timeout=1)
        except subprocess.TimeoutExpired:
            probe.kill()
            try:
                probe.communicate(timeout=1)
            except subprocess.TimeoutExpired:
                pass  # Failed inspection cannot authorize a successful cleanup.
            return False
        if probe.returncode or len(output) > 65536:
            return False
        members = []
        for line in output.decode('ascii').splitlines():
            fields = line.split()
            if len(fields) != 3 or not fields[0].isdigit() or not fields[1].isdigit():
                return False
            if int(fields[1]) == child.pid:
                members.append((int(fields[0]), fields[2]))
        return any(pid == child.pid for pid, _ in members) and all(state.startswith('Z') for _, state in members)
    finally:
        probe.stdout.close()


def stop_owned_group(child, *, terminate):
    # WNOWAIT leaves the leader unreaped, preventing its PID/PGID from being
    # reused for an unrelated process group before our final signal.
    exited_without_reaping(child)
    if terminate:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + STOP_GRACE
        while not exited_without_reaping(child) and time.monotonic() < deadline:
            time.sleep(PROCESS_POLL)
    try:
        os.killpg(child.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except PermissionError:
        # Do not silently accept a live/changed-UID group we cannot signal. Keep
        # the leader unreaped while checking exact PGID membership. No command
        # arguments or unrelated process details are captured or printed.
        if not exited_without_reaping(child) or not group_contains_only_zombies(child):
            try:
                child.wait(timeout=REAP_TIMEOUT)
            except subprocess.TimeoutExpired:
                pass
            raise RuntimeError('cannot stop the owned process group; preserve incomplete state') from None
    try:
        child.wait(timeout=REAP_TIMEOUT)
    except subprocess.TimeoutExpired:
        raise RuntimeError('owned process group was stopped but its leader could not be reaped within2s; preserve incomplete state') from None


def run(role, args, *, timeout=600):
    """Bound stdout/stderr before decoding. Never prints arbitrary command bodies."""
    p = plan(role)
    require(all(hasattr(os, name) for name in ('waitid', 'P_PID', 'WEXITED', 'WNOHANG', 'WNOWAIT')),
            'safe owned-process-group cleanup is unavailable on this platform')
    env = dict(os.environ, KUBECONFIG=str(paths(role)['config']), KIND_EXPERIMENTAL_PROVIDER='docker',
               KIND_EXPERIMENTAL_DOCKER_NETWORK=p['kind_name'] + '-network')
    child = subprocess.Popen([str(arg) for arg in args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             env=env, start_new_session=True)
    output = {'stdout': bytearray(), 'stderr': bytearray()}
    streams = selectors.DefaultSelector()
    group_cleanup_started = False
    try:
        streams.register(child.stdout, selectors.EVENT_READ, 'stdout')
        streams.register(child.stderr, selectors.EVENT_READ, 'stderr')
        deadline = time.monotonic() + timeout
        while streams.get_map():
            require(time.monotonic() < deadline, 'owned lab command deadline exceeded')
            if not group_cleanup_started and exited_without_reaping(child):
                group_cleanup_started = True
                stop_owned_group(child, terminate=False)
            for key, _ in streams.select(timeout=min(PROCESS_POLL, max(0, deadline - time.monotonic()))):
                chunk = os.read(key.fileobj.fileno(), 65536)
                if not chunk:
                    streams.unregister(key.fileobj)
                    continue
                output[key.data].extend(chunk)
                require(len(output[key.data]) <= (MAX_OUTPUT if key.data == 'stdout' else 1024 * 1024), 'owned lab command output exceeds bound')
        if not group_cleanup_started:
            while not exited_without_reaping(child):
                require(time.monotonic() < deadline, 'owned lab command deadline exceeded')
                time.sleep(min(PROCESS_POLL, max(0, deadline - time.monotonic())))
            group_cleanup_started = True
            stop_owned_group(child, terminate=False)
        require(child.returncode == 0, 'owned lab command failed; preserve journal and inspect the owned environment')
        return output['stdout'].decode('utf-8')
    except BaseException:
        if not group_cleanup_started and child.returncode is None:
            group_cleanup_started = True
            stop_owned_group(child, terminate=True)
        raise
    finally:
        streams.close()
        child.stdout.close()
        child.stderr.close()


def kubectl(role, *args):
    p = plan(role)
    return run(role, [KUBECTL, '--kubeconfig', paths(role)['config'], '--context', p['context'], '--request-timeout=15s', *args], timeout=60)


def pinned_tools():
    require(KIND.is_file() and not KIND.is_symlink() and digest(KIND) == KIND_SHA256, 'pinned kind binary digest mismatch')
    require(KUBECTL.is_file() and not KUBECTL.is_symlink() and digest(KUBECTL) == KUBECTL_SHA256, 'pinned kubectl binary digest mismatch')


def kind_configuration(p):
    nodes = [dict(role='control-plane', labels={OWNER: p['uuid'], LAB_LABEL: LAB})]
    if p['nodes'] == 2:
        nodes.append(dict(role='worker', labels={OWNER: p['uuid'], LAB_LABEL: LAB}))
    return dict(kind='Cluster', apiVersion='kind.x-k8s.io/v1alpha4', networking=dict(apiServerAddress='127.0.0.1'), nodes=nodes)


def node_names(p):
    result = {p['kind_name'] + '-control-plane': 'control-plane'}
    if p['nodes'] == 2:
        result[p['kind_name'] + '-worker'] = 'worker'
    return result


def absent(role, p):
    for selector in ['label=io.x-k8s.kind.cluster=' + p['kind_name'], *('name=' + name for name in node_names(p))]:
        result = run(role, ['docker', 'container', 'ls', '--all', '--filter', selector, '--format', '{{.ID}}'])
        require(not result.strip(), 'planned cluster name/label already exists; no adoption')
    networks = run(role, ['docker', 'network', 'ls', '--filter', 'name=' + p['kind_name'] + '-network', '--format', '{{.ID}}'])
    require(not networks.strip(), 'planned network name already exists; no adoption')


def preflight(role):
    p = plan(role)
    approval_hash = approval()
    pinned_tools()
    client = json.loads(run(role, [KUBECTL, 'version', '--client', '--output=json']))['clientVersion']
    require(client.get('gitVersion') == 'v1.36.4' and client.get('platform') == 'darwin/arm64', 'pinned kubectl version/platform mismatch')
    raw = run(role, ['docker', 'info', '--format', '{"cpus":{{.NCPU}},"memory_bytes":{{.MemTotal}},"architecture":"{{.Architecture}}"}'])
    resources = json.loads(raw)
    require(resources.get('cpus', 0) >= 6 and resources.get('memory_bytes', 0) >= 8 * 1024 ** 3
            and resources.get('architecture') in ('aarch64', 'arm64'), 'Docker allocated resources/architecture do not meet the finite lab floor')
    image = json.loads(run(role, ['docker', 'image', 'inspect', p['node_image']]))[0]
    expected = 'kindest/node@' + p['node_image'].split('@', 1)[1]
    require(expected in [value.removeprefix('docker.io/') for value in image.get('RepoDigests', [])]
            and re.fullmatch('sha256:[0-9a-f]{64}', image.get('Id', '')), 'exact approved node image is not locally cached; no implicit pull')
    absent(role, p)
    return dict(approval_sha256=approval_hash, docker_resources=resources, node_image_id=image['Id'],
                kubectl_sha256=KUBECTL_SHA256, kubectl_version=client['gitVersion'])


def read_record(role, statuses):
    p = plan(role)
    private_state()
    files = paths(role)
    private_file(files['record'])
    r = json.loads(files['record'].read_text())
    require(r.get('status') in statuses and all(r.get(key) == value for key, value in p.items())
            and r.get('project') == str(ROOT) and r.get('kubeconfig') == str(files['config'])
            and r.get('network_name') == p['kind_name'] + '-network' and r.get('kind_sha256') == KIND_SHA256
            and r.get('kubectl_sha256') == KUBECTL_SHA256 and r.get('kubectl_version') == 'v1.36.4',
            'lab record identity/status changed; never recreate or adopt')
    require(r.get('approval_sha256') == approval(), 'approval record changed since bootstrap')
    pinned_tools()
    private_file(files['kind_config'])
    require(json.loads(files['kind_config'].read_text()) == kind_configuration(p)
            and digest(files['kind_config']) == r['kind_config_sha256'], 'immutable kind input changed')
    return r


def network_identity(role, r, *, remaining=None):
    require(re.fullmatch('[0-9a-f]{64}', r.get('network_id', '')), 'owned network ID was never captured')
    obj = json.loads(run(role, ['docker', 'network', 'inspect', r['network_id']]))[0]
    require(obj.get('Id') == r['network_id'] and obj.get('Name') == r['network_name'] and obj.get('Driver') == 'bridge'
            and obj.get('Scope') == 'local' and obj.get('Labels', {}).get(OWNER) == r['uuid']
            and obj.get('Labels', {}).get(LAB_LABEL) == LAB, 'owned network identity changed')
    if remaining is not None:
        require(set(obj.get('Containers', {})) == set(remaining), 'network has unexpected/missing endpoints; no foreign cleanup')
    return obj


def container_identity(role, r, name, container_id=None):
    selected = container_id or name
    obj = json.loads(run(role, ['docker', 'inspect', selected]))[0]
    require(re.fullmatch('[0-9a-f]{64}', obj.get('Id', '')) and (container_id is None or obj['Id'] == container_id)
            and obj.get('Name') == '/' + name and obj.get('Config', {}).get('Labels', {}).get('io.x-k8s.kind.cluster') == r['kind_name']
            and obj['Config']['Labels'].get('io.x-k8s.kind.role') == node_names(r)[name]
            and obj.get('Image') == r['node_image_id'], 'owned node container identity changed')
    networks = obj.get('NetworkSettings', {}).get('Networks', {})
    require(set(networks) == {r['network_name']} and networks[r['network_name']].get('NetworkID') == r['network_id'], 'node network attachment changed')
    published = {port: values for port, values in obj['NetworkSettings'].get('Ports', {}).items() if values}
    if node_names(r)[name] == 'control-plane':
        require(set(published) == {'6443/tcp'} and len(published['6443/tcp']) == 1
                and published['6443/tcp'][0].get('HostIp') == '127.0.0.1', 'API is not exclusively published on loopback')
        if 'endpoint' in r:
            require(published['6443/tcp'][0].get('HostPort') == str(urlsplit(r['endpoint']).port), 'published API port differs from selected config')
    else:
        require(not published, 'worker exposes an unexpected host port')
    if 'container_mounts' in r:
        require(mounts(obj) == r['container_mounts'][name], 'owned node mount identities changed')
    return obj


def mounts(obj):
    return sorted([{key: item[key] for key in ('Type', 'Name', 'Source', 'Destination', 'RW') if key in item}
                   for item in obj.get('Mounts', [])], key=lambda item: item['Destination'])


def config_identity(role, r, *, initial=False):
    config = paths(role)['config']
    private_file(config)
    if not initial:
        require(digest(config) == r['kubeconfig_sha256'], 'dedicated admin kubeconfig changed')
    view = json.loads(kubectl(role, 'config', 'view', '--raw', '-o', 'json'))
    require(len(view.get('clusters', [])) == len(view.get('users', [])) == len(view.get('contexts', [])) == 1, 'merged or incomplete admin config')
    context, cluster, user = view['contexts'][0], view['clusters'][0], view['users'][0]
    require(view.get('current-context') == context['name'] == cluster['name'] == user['name'] == r['context']
            and context['context'] == dict(cluster=cluster['name'], user=user['name']), 'dedicated context/reference identity changed')
    require(set(user['user']) == {'client-certificate-data', 'client-key-data'} and all(user['user'].values()), 'admin configuration must use only embedded original client identity')
    require(set(cluster['cluster']) == {'server', 'certificate-authority-data'} and cluster['cluster']['certificate-authority-data'], 'admin TLS identity/config changed')
    endpoint = cluster['cluster']['server']
    parsed = urlsplit(endpoint)
    require(parsed.scheme == 'https' and parsed.hostname == '127.0.0.1' and parsed.port and not parsed.username and not parsed.password
            and not parsed.query and not parsed.fragment and parsed.path in ('', '/'), 'API endpoint must be explicit HTTPS loopback')
    if not initial:
        require(endpoint == r['endpoint'], 'API endpoint changed')
    return endpoint


def cluster_identity(role, r):
    system = json.loads(kubectl(role, 'get', 'namespace', 'kube-system', '-o', 'json'))
    require(system['metadata']['uid'] == r['kube_system_uid'], 'kube-system UID changed')
    nodes = json.loads(kubectl(role, 'get', 'nodes', '-o', 'json'))['items']
    actual = {item['metadata']['name']: item['metadata']['uid'] for item in nodes}
    require(actual == r['node_uids'] and set(actual) == set(node_names(r)), 'node names/UIDs changed')
    require(all(item['metadata'].get('labels', {}).get(OWNER) == r['uuid'] and item['metadata']['labels'].get(LAB_LABEL) == LAB for item in nodes), 'node UUID/lab labels changed')


def guard(role):
    r = read_record(role, ('ready',))
    config_identity(role, r)
    for name, container_id in r['container_ids'].items():
        container_identity(role, r, name, container_id)
    require(set(r['container_ids']) == set(node_names(r)), 'node container record is incomplete')
    network_identity(role, r, remaining=r['container_ids'].values())
    cluster_identity(role, r)
    return r


def bootstrap(role):
    private_state(create=True)
    files = paths(role)
    require(all(not path.exists() and not path.is_symlink() for path in files.values()), 'lab record/config exists; no automatic retry or recreation')
    p = plan(role)
    result = preflight(role)
    configuration = kind_configuration(p)
    write_private(files['kind_config'], configuration, new=True)
    r = dict(p, **result, project=str(ROOT), kubeconfig=str(files['config']), kind_sha256=KIND_SHA256,
             kind_config_sha256=digest(files['kind_config']), network_name=p['kind_name'] + '-network', status='creating', phase='intent')
    write_private(files['record'], r, new=True)
    try:
        read_record(role, ('creating',))
        absent(role, p)
        network_id = run(role, ['docker', 'network', 'create', '--driver', 'bridge', '--label', OWNER + '=' + p['uuid'], '--label', LAB_LABEL + '=' + LAB, r['network_name']]).strip()
        require(re.fullmatch('[0-9a-f]{64}', network_id), 'network creation returned no exact ID; preserve incomplete intent')
        r.update(network_id=network_id, phase='network-created')
        write_private(files['record'], r)
        network_identity(role, r, remaining=[])
        read_record(role, ('creating',))
        require(not files['config'].exists() and not files['config'].is_symlink(), 'admin config appeared before bootstrap; no adoption')
        # --retain preserves failures. No shared-network fallback or auto-recreation.
        run(role, [KIND, 'create', 'cluster', '--name', p['kind_name'], '--image', p['node_image'], '--config', files['kind_config'], '--kubeconfig', files['config'], '--wait', '180s', '--retain'])
        containers = {name: container_identity(role, r, name) for name in node_names(p)}
        require(all(obj.get('State', {}).get('Running') is True for obj in containers.values()), 'new node container is not running')
        r['container_ids'] = {name: obj['Id'] for name, obj in containers.items()}
        r['container_mounts'] = {name: mounts(obj) for name, obj in containers.items()}
        r.update(phase='containers-captured')
        write_private(files['record'], r)
        network_identity(role, r, remaining=r['container_ids'].values())
        r['endpoint'] = config_identity(role, r, initial=True)
        r['kubeconfig_sha256'] = digest(files['config'])
        r['kube_system_uid'] = json.loads(kubectl(role, 'get', 'namespace', 'kube-system', '-o', 'json'))['metadata']['uid']
        kubectl(role, 'wait', '--for=condition=Ready', 'nodes', '--all', '--timeout=90s')
        nodes = json.loads(kubectl(role, 'get', 'nodes', '-o', 'json'))['items']
        r['node_uids'] = {node['metadata']['name']: node['metadata']['uid'] for node in nodes}
        require(all(any(condition.get('type') == 'Ready' and condition.get('status') == 'True'
                        for condition in node.get('status', {}).get('conditions', [])) for node in nodes), 'new nodes are not observably Ready')
        cluster_identity(role, r)
        r.update(status='ready', phase='ready')
        write_private(files['record'], r)
        guard(role)
        print(json.dumps(public_identity(r)))
    except BaseException:
        r.update(status='bootstrap-incomplete', phase='failed-no-retry')
        write_private(files['record'], r)
        raise


def public_identity(r):
    return {key: r[key] for key in ('role', 'uuid', 'kind_name', 'context', 'nodes', 'node_image', 'endpoint', 'kube_system_uid', 'container_ids', 'node_uids', 'network_id', 'kubeconfig')}


def guarded_kubectl(role, args):
    require(args and '-' not in args, 'explicit kubectl arguments/files required; stdin is not adopted')
    require(args[0] in ('apply', 'create', 'delete', 'replace', 'patch', 'label', 'annotate', 'scale', 'rollout', 'cordon', 'uncordon', 'drain', 'taint', 'wait', 'get', 'describe', 'api-resources', 'api-versions', 'auth', 'exec', 'logs', 'port-forward', 'top', 'version'), 'kubectl plugin/config command is not allowed')
    forbidden = ('--kubeconfig', '--context', '--server', '--cluster', '--user', '--token', '--username', '--password', '--proxy-url', '--tls-server-name', '--certificate-authority', '--client-certificate', '--client-key', '--insecure-skip-tls-verify', '--as', '--as-group', '--as-uid')
    require(not any(arg.startswith('-s') or any(arg == key or arg.startswith(key + '=') for key in forbidden) for arg in args), 'connection/credential override is forbidden')
    require(not any('http://' in arg or 'https://' in arg for arg in args), 'remote manifests/raw authorities require explicit pinned local preparation')
    for index, arg in enumerate(args):
        if arg == '--raw' or arg.startswith('--raw='):
            raw = args[index + 1] if arg == '--raw' and index + 1 < len(args) else arg.removeprefix('--raw=')
            require(raw.startswith('/') and not raw.startswith('//') and not urlsplit(raw).netloc, 'raw request must be an owned relative API path')
    guard(role)  # Full cluster/container/config/namespace/Node identities before every command.
    return kubectl(role, *args)


def cleanup(role):
    r = guard(role)
    files = paths(role)
    r.update(status='cleanup-incomplete', phase='deleting', requested=[], removed=[])
    write_private(files['record'], r)
    remaining = dict(r['container_ids'])
    try:
        # Workers first; API stays available for its original UID check before the
        # final control-plane deletion. Cleanup never deletes by a reusable name.
        for name in sorted(remaining, key=lambda name: node_names(r)[name] == 'control-plane'):
            current = read_record(role, ('cleanup-incomplete',))
            config_identity(role, current)
            network_identity(role, current, remaining=remaining.values())
            for owned_name, container_id in remaining.items():
                container_identity(role, current, owned_name, container_id)
            cluster_identity(role, current)
            container_id = remaining[name]
            volumes = [item['Name'] for item in current['container_mounts'][name] if item['Type'] == 'volume']
            for volume in volumes:
                require(re.fullmatch('[0-9a-f]{64}', volume), 'node volume is not a captured anonymous volume')
                attached = run(role, ['docker', 'container', 'ls', '--all', '--no-trunc', '--filter', 'volume=' + volume, '--format', '{{.ID}}'])
                require(set(attached.split()) == {container_id}, 'node volume is shared or changed; no deletion')
            r['requested'].append(container_id)
            write_private(files['record'], r)
            run(role, ['docker', 'rm', '--force', '--volumes', container_id])
            found = run(role, ['docker', 'container', 'ls', '--all', '--filter', 'id=' + container_id, '--format', '{{.ID}}'])
            require(not found.strip(), 'owned container deletion incomplete; no automatic retry')
            for volume in volumes:
                require(not run(role, ['docker', 'volume', 'ls', '--filter', 'name=' + volume, '--format', '{{.Name}}']).strip(), 'owned anonymous volume deletion incomplete')
            r['removed'].append(container_id)
            write_private(files['record'], r)
            del remaining[name]
        current = read_record(role, ('cleanup-incomplete',))
        config_identity(role, current)
        network_identity(role, current, remaining=[])
        for container_id in r['container_ids'].values():
            require(not run(role, ['docker', 'container', 'ls', '--all', '--filter', 'id=' + container_id, '--format', '{{.ID}}']).strip(), 'recorded node still exists')
        r['phase'] = 'network-delete-requested'
        write_private(files['record'], r)
        run(role, ['docker', 'network', 'rm', r['network_id']])
        networks = run(role, ['docker', 'network', 'ls', '--filter', 'id=' + r['network_id'], '--format', '{{.ID}}'])
        require(not networks.strip(), 'owned network deletion incomplete; no automatic retry')
        private_file(files['config'])
        require(digest(files['config']) == r['kubeconfig_sha256'], 'admin config changed before private cleanup')
        files['config'].unlink()
        r.update(status='deleted', phase='complete')
        write_private(files['record'], r)
        print(json.dumps(dict(role=role, uuid=r['uuid'], deleted=True, nodes=len(r['removed']), network_deleted=True)))
    except BaseException:
        r.update(status='cleanup-incomplete', phase='failed-no-retry')
        write_private(files['record'], r)
        raise


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=('preflight', 'bootstrap', 'identity', 'guarded-kubectl', 'cleanup'))
    parser.add_argument('--role', required=True, choices=tuple(PLANS))
    args, rest = parser.parse_known_args()
    require(not rest or args.command == 'guarded-kubectl', 'unexpected arguments')
    if rest and rest[0] == '--':
        rest = rest[1:]
    with lock():
        if args.command == 'identity':
            print(json.dumps(public_identity(guard(args.role))))
        elif args.command == 'guarded-kubectl':
            guarded_kubectl(args.role, rest)
            print(json.dumps(dict(role=args.role, ok=True)))
        elif args.command == 'preflight':
            result = preflight(args.role)
            print(json.dumps(dict(role=args.role, cached_image=True, docker_resources=result['docker_resources'], owned_names_absent=True)))
        else:
            globals()[args.command](args.role)


if __name__ == '__main__':
    try:
        main()
    except (RuntimeError, OSError, KeyError, ValueError, TypeError, subprocess.TimeoutExpired) as error:
        print('lab refused: ' + (str(error) if isinstance(error, RuntimeError) else type(error).__name__), file=sys.stderr)
        raise SystemExit(1)
