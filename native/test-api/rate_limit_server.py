#!/usr/bin/env python3
"""Isolated synthetic TLS API for real-client Retry-After/cancellation tests.

Run only when explicitly requested by the owning test:
  python3 native/test-api/rate_limit_server.py --state-dir PRIVATE_EMPTY_DIR
No cluster, default kubeconfig or shared server state is accessed. The first
stdout line and ready.json contain public endpoint/config/process identity only.
"""
import argparse
from collections import deque
from copy import deepcopy
import itertools
import json
import os
from pathlib import Path
import signal
import subprocess
import ssl
import threading
import time
from urllib.parse import parse_qs, urlsplit
import uuid

from fixtures import pod
from server import Handler, Server, prepare, status

MAX_METADATA_BYTES = 64 * 1024
MAX_EVENTS = 128
_METADATA_SEQUENCE = itertools.count()
SCENARIOS = ('throttle', 'recovery', 'fresh')
ACCOUNTS = {'synthetic': 'old', 'synthetic-namespace-denied': 'new'}


def atomic_json(path, value):
    """Only caller-owned fixture metadata; never log request headers/bodies."""
    body = (json.dumps(value, separators=(',', ':')) + '\n').encode()
    if len(body) > MAX_METADATA_BYTES:
        raise RuntimeError('Synthetic fixture metadata exceeded its bound')
    temporary = None
    try:
        for _ in range(32):
            candidate = path.with_name(f'.{path.name}-{os.getpid()}-{next(_METADATA_SEQUENCE)}.tmp')
            try:
                fd = os.open(candidate, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                temporary = candidate
                break
            except FileExistsError:
                continue
        else:
            raise RuntimeError('Cannot reserve synthetic metadata temporary file')
        with os.fdopen(fd, 'wb') as output:
            output.write(body)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
        temporary = None
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def private_state(path):
    if path.is_symlink():
        raise RuntimeError('Synthetic state must not be a symlink')
    path.mkdir(parents=False, exist_ok=True, mode=0o700)
    metadata = path.stat()
    if not path.is_dir() or metadata.st_mode & 0o077 or metadata.st_uid != os.getuid():
        raise RuntimeError('Synthetic state must be an owner-only directory')
    if any(path.iterdir()):
        raise RuntimeError('Synthetic state must be empty; no prior process/config is adopted')
    return path.resolve()


class RateServer(Server):
    def __init__(self, state):
        self.state = state
        self.started = time.monotonic()
        self.stop = threading.Event()
        self.failed = False
        self.scenario_lock = threading.Lock()
        self.counters = {}
        self.events = deque(maxlen=MAX_EVENTS)
        self.recorded = 0
        self.recovery_attempts = {}
        super().__init__(('127.0.0.1', 0), RateHandler)

    def record(self, account, namespace, resource, operation, path, code):
        # All axes are fixed allowlists; attacker-controlled URLs cannot grow the map.
        with self.scenario_lock:
            elapsed = round(time.monotonic() - self.started, 6)
            key = f'{account}/{namespace}/{resource}/{operation}'
            item = self.counters.setdefault(key, dict(requests=0, statuses={}, first_seconds=elapsed, last_seconds=elapsed))
            item['requests'] += 1
            item['statuses'][str(code)] = item['statuses'].get(str(code), 0) + 1
            item['last_seconds'] = elapsed
            self.events.append(dict(namespace=namespace, account=account, watch=operation == 'watch', status=code, elapsed_seconds=elapsed, path=path))
            self.recorded += 1
            atomic_json(self.state / 'stats.json', self.snapshot_locked())

    def snapshot_locked(self):
        return dict(version=1, elapsed_seconds=round(time.monotonic() - self.started, 6),
                    counters=deepcopy(self.counters), events=list(self.events),
                    dropped_events=max(0, self.recorded - MAX_EVENTS))

    def snapshot(self):
        with self.scenario_lock:
            return self.snapshot_locked()

    def status_for(self, account, namespace, resource, operation):
        if namespace == 'throttle':
            return 429
        if namespace == 'recovery' and operation == 'list':
            with self.scenario_lock:
                key = account, resource
                self.recovery_attempts[key] = self.recovery_attempts.get(key, 0) + 1
                if self.recovery_attempts[key] <= 2:
                    return 429
        return 200

    def handle_error(self, request, address):
        # Never emit arbitrary request/header data or traceback payloads. A
        # metadata/handler failure stops this bounded fixture instead of hanging.
        self.failed = True
        self.stop.set()


class RateHandler(Handler):
    def response(self, account, namespace, resource, operation, path, code, value):
        self.server.record(account, namespace, resource, operation, path, code)
        body = json.dumps(value, separators=(',', ':')).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Connection', 'close')
        self.close_connection = True
        if code == 429:
            self.send_header('Retry-After', '5')
        self.end_headers()
        self.wfile.write(body)

    def route(self):
        if len(self.path) > 4096:
            return self.json(400, status(400, 'Synthetic request URI too long'))
        url = urlsplit(self.path)
        if url.path == '/_kithscope/stats':
            return self.json(200, self.server.snapshot())
        if url.path == '/_kithscope/identity':
            return self.json(200, self.server.identity)
        account = ACCOUNTS.get(self.headers.get('Authorization', '').removeprefix('Bearer '))
        if account is None:
            return self.response('unknown', 'other', 'other', 'get', '/unsupported', 401,
                                 status(401, 'Select an explicit synthetic account'))
        if url.path == '/api/v1/namespaces':
            values = [dict(apiVersion='v1', kind='Namespace', metadata=dict(name=n, uid='namespace-' + n, resourceVersion='catalog-rv')) for n in SCENARIOS]
            return self.response(account, 'catalog', 'namespaces', 'list', url.path, 200,
                                 dict(apiVersion='v1', kind='NamespaceList', metadata=dict(resourceVersion='catalog-rv'), items=values))
        query = parse_qs(url.query)
        path = url.path.strip('/').split('/')
        if path[:2] == ['api', 'v1']:
            api_version, rest = 'v1', path[2:]
        elif path[:3] == ['apis', 'apps', 'v1']:
            api_version, rest = 'apps/v1', path[3:]
        else:
            return self.response(account, 'other', 'other', 'get', '/unsupported', 404,
                                 status(404, 'Synthetic endpoint unavailable'))
        if len(rest) < 3 or rest[0] != 'namespaces' or rest[1] not in SCENARIOS or rest[2] not in ('pods', 'deployments') or len(rest) > 4:
            return self.response(account, 'other', 'other', 'get', '/unsupported', 404,
                                 status(404, 'Select a synthetic namespace/resource'))
        namespace, resource = rest[1:3]
        watch = query.get('watch', ['false'])[0] == 'true'
        operation = 'get' if len(rest) == 4 else 'watch' if watch else 'list'
        code = self.server.status_for(account, namespace, resource, operation)
        if code == 429:
            failure = status(429, 'Synthetic retryable rate limit')
            # Deliberately cover both Kubernetes Status and header-only guidance.
            # Recovery omits details so a real-client test catches header loss.
            if namespace == 'throttle':
                failure['details'] = dict(retryAfterSeconds=5)
            return self.response(account, namespace, resource, operation, url.path, 429, failure)
        value = pod('recovered' if namespace == 'recovery' else 'healthy')
        value['metadata'].update(namespace=namespace, uid=f'{"recovered" if namespace == "recovery" else "fresh"}-{account}', resourceVersion='scenario-rv')
        value['metadata'].pop('ownerReferences', None)
        if resource == 'deployments':
            value = dict(apiVersion='apps/v1', kind='Deployment', metadata=value['metadata'],
                         spec=dict(replicas=1, selector=dict(matchLabels=dict(app='healthy')), template=dict(metadata=dict(labels=dict(app='healthy')), spec=dict(containers=[dict(name='app', image='synthetic.invalid/fixture')]))),
                         status=dict(replicas=1, readyReplicas=1, availableReplicas=1))
        if operation == 'get':
            if rest[3] != value['metadata']['name']:
                return self.response(account, namespace, resource, operation, url.path, 404, status(404, 'Synthetic object absent'))
            return self.response(account, namespace, resource, operation, url.path, 200, value)
        if operation == 'watch':
            self.server.record(account, namespace, resource, operation, url.path, 200)
            self.stream('application/json')
            for i in range(24):
                if self.server.stop.wait(1):
                    break
                self.chunk(json.dumps(dict(type='BOOKMARK', object=dict(apiVersion=api_version, kind=value['kind'], metadata=dict(resourceVersion=f'quiet-{account}-{i}')))).encode() + b'\n')
            return self.end_chunks()
        return self.response(account, namespace, resource, operation, url.path, 200,
                             dict(apiVersion=api_version, kind=value['kind'] + 'List', metadata=dict(resourceVersion='scenario-rv'), items=[value]))


def expire_server_certificate(state):
    """Issue an actually expired synthetic leaf without changing any clock."""
    (state / 'index.txt').write_text('')
    (state / 'serial.txt').write_text('1000\n')
    (state / 'sign.cnf').write_text(
        '[ca]\ndefault_ca=local\n[local]\n'
        f'database={state}/index.txt\nserial={state}/serial.txt\n'
        f'new_certs_dir={state}\ncertificate={state}/ca.crt\nprivate_key={state}/ca.key\n'
        'default_md=sha256\npolicy=policy\n[policy]\ncommonName=supplied\n')
    subprocess.run(['openssl', 'ca', '-batch', '-notext', '-config', str(state / 'sign.cnf'),
                    '-in', str(state / 'localhost.csr'), '-out', str(state / 'localhost.crt'),
                    '-startdate', '20200101000000Z', '-enddate', '20200102000000Z',
                    '-extfile', str(state / 'localhost.ext')],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    expired = subprocess.run(['openssl', 'x509', '-in', str(state / 'localhost.crt'),
                              '-checkend', '0', '-noout'],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
    if expired.returncode != 1:
        raise RuntimeError('Synthetic expired certificate was not verified expired')


def setup(state, expired_server_certificate=False):
    server = RateServer(state)
    try:
        endpoint = f'https://127.0.0.1:{server.server_port}'
        cert, key = prepare(state, endpoint)
        if expired_server_certificate:
            expire_server_certificate(state)
        config_path = state / 'synthetic.kubeconfig'
        config = json.loads(config_path.read_text())
        config['contexts'] = [dict(name=name, context=dict(cluster='kithscope-synthetic-loopback', user=user, namespace='fresh'))
                              for name, user in [('old', 'synthetic'), ('new', 'namespace-denied')]]
        config['current-context'] = 'old'
        atomic_json(config_path, config)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.minimum_version = ssl.TLSVersion.TLSv1_2
        tls.load_cert_chain(cert, key)
        server.tls = tls
        server.timeout = 0.25
        server.identity = dict(pid=os.getpid(), uuid=str(uuid.uuid4()), endpoint=endpoint,
                               config=str(config_path), stats=str(state / 'stats.json'),
                               context='old', contexts=['old', 'new'], synthetic=True)
        atomic_json(state / 'stats.json', server.snapshot())
        atomic_json(state / 'ready.json', server.identity)
        return server
    except Exception:
        server.server_close()
        raise


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--state-dir', required=True, type=Path)
    parser.add_argument('--max-seconds', type=int, default=120)
    parser.add_argument('--expired-server-certificate', action='store_true')
    args = parser.parse_args()
    if not 1 <= args.max_seconds <= 300:
        raise SystemExit('Synthetic watchdog must be1–300seconds')
    try:
        state = private_state(args.state_dir)
        server = setup(state, args.expired_server_certificate)
    except (OSError, RuntimeError, ValueError):
        raise SystemExit('Cannot initialize the private synthetic TLS fixture')
    print(json.dumps(server.identity), flush=True)
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: server.stop.set())
    deadline = time.monotonic() + args.max_seconds
    try:
        while not server.stop.is_set() and time.monotonic() < deadline:
            server.handle_request()
    finally:
        server.stop.set()
        server.server_close()
    if server.failed:
        raise SystemExit('Synthetic rate-limit fixture handler failed')


if __name__ == '__main__':
    main()
