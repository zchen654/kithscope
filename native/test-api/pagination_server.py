#!/usr/bin/env python3
"""Explicit synthetic TLS pagination with fixed private file release gates.

Only the owning Rust test launches this child. No cluster or default kubeconfig.
All response progress is driven by completed pages and fixed gate files, never a
sleep chosen to make the client's observation succeed.
"""
import argparse
from collections import deque
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import signal
import ssl
import threading
import time
from urllib.parse import parse_qs, urlsplit
import uuid

from fixtures import pod
from rate_limit_server import atomic_json, private_state
from server import Handler, Server, prepare, status

NAMESPACES = ('slow', 'obsolete', 'fresh', 'refresh')
GATES = ('release-slow-page2', 'release-obsolete-page2',
         'start-refresh', 'release-refresh-page2', 'release-obsolete-metrics')


class PaginationServer(Server):
    def __init__(self, state):
        self.state = state
        self.stop = threading.Event()
        self.failed = False
        self.started = time.monotonic()
        self.evidence_lock = threading.Lock()
        self.events = deque(maxlen=128)
        self.event_count = 0
        self.obsolete_done = threading.Event()
        self.cycles = {namespace: 0 for namespace in NAMESPACES}
        super().__init__(('127.0.0.1', 0), PaginationHandler)

    def record(self, namespace, page, phase, cycle=0):
        with self.evidence_lock:
            self.events.append(dict(namespace=namespace, page=page, phase=phase,
                                    cycle=cycle, elapsed_seconds=round(time.monotonic() - self.started, 6)))
            self.event_count += 1
            if namespace == 'obsolete' and page == 2 and phase in ('completed', 'cancelled'):
                self.obsolete_done.set()
            atomic_json(self.state / 'stats.json', dict(version=1, events=list(self.events),
                        dropped_events=max(0, self.event_count - 128)))

    def next_cycle(self, namespace):
        with self.evidence_lock:
            self.cycles[namespace] += 1
            return self.cycles[namespace]

    def released(self, gate):
        if gate not in GATES:
            raise RuntimeError('Unsupported synthetic gate')
        path = self.state / gate
        return not path.is_symlink() and path.is_file()

    def wait_gate(self, namespace, page, gate, cycle):
        self.record(namespace, page, 'waiting', cycle)
        deadline = time.monotonic() + 30
        while not self.stop.is_set() and time.monotonic() < deadline:
            if self.released(gate):
                self.record(namespace, page, 'released', cycle)
                return True
            self.stop.wait(0.02)
        self.record(namespace, page, 'gate-deadline', cycle)
        return False

    def handle_error(self, request, address):
        self.failed = True
        self.stop.set()


def fixture_pod(namespace, name):
    value = pod(name)
    value['metadata'].update(namespace=namespace, uid=name + '-uid')
    value['metadata'].pop('ownerReferences', None)
    if namespace == 'fresh':
        value['spec']['initContainers'] = [dict(name='setup', image='synthetic.invalid/init:v1')]
        value['spec']['ephemeralContainers'] = [dict(name='debugger', image='synthetic.invalid/debug:v1')]
        value['status']['initContainerStatuses'] = [dict(name='setup', image='init', imageID='fixture', ready=False, restartCount=0, state=dict(terminated=dict(exitCode=0)))]
        value['status']['ephemeralContainerStatuses'] = [dict(name='debugger', image='debug', imageID='fixture', ready=False, restartCount=0, state=dict(running=dict(startedAt='2026-01-01T00:00:00Z')))]
    return value


class PaginationHandler(Handler):
    def route(self):
        if len(self.path) > 4096:
            return self.json(400, status(400, 'Synthetic URI exceeds limit'))
        url = urlsplit(self.path)
        if url.path == '/_kithscope/identity':
            return self.json(200, self.server.identity)
        if self.headers.get('Authorization') != 'Bearer synthetic':
            return self.json(401, status(401, 'Select explicit synthetic context'))
        if url.path == '/api/v1/namespaces':
            items = [dict(apiVersion='v1', kind='Namespace', metadata=dict(name=name,
                     uid=name + '-namespace', resourceVersion='catalog-rv')) for name in NAMESPACES]
            return self.json(200, dict(apiVersion='v1', kind='NamespaceList',
                                      metadata=dict(resourceVersion='catalog-rv'), items=items))
        if url.path.startswith('/apis/metrics.k8s.io/v1beta1/'):
            return self.metrics(url.path)
        parts = url.path.strip('/').split('/')
        if len(parts) >= 5 and parts[:3] == ['api', 'v1', 'namespaces'] and parts[3] == 'fresh':
            if parts[4] == 'events':
                return self.json(200, dict(apiVersion='v1', kind='EventList', metadata={}, items=[]))
            if parts[4] == 'pods' and len(parts) >= 6 and parts[5] == 'fresh-only':
                if len(parts) == 6:
                    return self.json(200, fixture_pod('fresh', 'fresh-only'))
                if parts[6:] == ['log']:
                    container = parse_qs(url.query).get('container', [''])[0]
                    if container not in ('app', 'setup', 'debugger') or parse_qs(url.query).get('previous') == ['true']:
                        return self.json(400, status(400, 'Synthetic container instance unavailable'))
                    self.stream('text/plain; charset=utf-8')
                    self.chunk(f'2026-01-01T00:00:00Z SYNTHETIC {container} frontend log\n'.encode())
                    self.end_chunks()
                    return
        if len(parts) != 5 or parts[:3] != ['api', 'v1', 'namespaces'] or parts[3] not in NAMESPACES or parts[4] != 'pods':
            return self.json(404, status(404, 'Synthetic endpoint unavailable'))
        namespace = parts[3]
        query = parse_qs(url.query)
        if query.get('watch', ['false'])[0] == 'true':
            return self.watch_namespace(namespace)
        token = query.get('continue', [''])[0]
        if token:
            try:
                marker, number = token.rsplit('-', 1)
                if marker != 'page-2' or not number.isdigit():
                    raise ValueError()
                cycle, page = int(number), 2
            except ValueError:
                return self.json(400, status(400, 'Synthetic continuation token invalid'))
        else:
            cycle, page = self.server.next_cycle(namespace), 1
        if namespace == 'fresh':
            return self.list_response(namespace, page, cycle, ['fresh-only'], '')
        if namespace == 'refresh' and cycle == 1:
            return self.list_response(namespace, page, cycle, ['previous-complete'], '')
        if page == 1:
            return self.list_response(namespace, page, cycle, [namespace + '-first'], 'page-2-' + str(cycle))
        gate = 'release-' + namespace + '-page2'
        if not self.server.wait_gate(namespace, page, gate, cycle):
            return self.json(504, status(504, 'Synthetic release gate deadline'))
        return self.list_response(namespace, page, cycle, [namespace + '-second'], '')

    def metrics(self, path):
        parts = path.strip('/').split('/')
        namespace = parts[4] if len(parts) == 6 and parts[3] == 'namespaces' and parts[5] == 'pods' else 'all'
        self.server.record(namespace, 3, 'metrics-requested')
        if namespace == 'obsolete':
            if not self.server.wait_gate(namespace, 3, 'release-obsolete-metrics', 0):
                return self.json(504, status(504, 'Synthetic metrics gate deadline'))
        if namespace in ('slow', 'all'):
            return self.json(404, status(404, 'Synthetic metrics API missing'))
        if namespace == 'refresh':
            return self.json(403, status(403, 'Synthetic metrics denied'))
        if namespace == 'failed':
            return self.json(500, status(500, 'Synthetic metrics failure'))
        timestamp = '2000-01-01T00:00:00Z' if namespace in ('stale', 'obsolete') else datetime.now(timezone.utc).isoformat().replace('+00:00', 'Z')
        items = [] if namespace == 'empty' else [dict(metadata=dict(name='fresh-only', namespace=namespace), timestamp=timestamp, window='1s', containers=[dict(name='app', usage=dict(cpu='2m', memory='8Mi'))])]
        try:
            self.json(200, dict(apiVersion='metrics.k8s.io/v1beta1', kind='PodMetricsList', metadata={}, items=items))
            self.wfile.flush()
            self.server.record(namespace, 3, 'metrics-completed')
        except (BrokenPipeError, ConnectionResetError, TimeoutError, ssl.SSLError):
            self.server.record(namespace, 3, 'metrics-cancelled')

    def list_response(self, namespace, page, cycle, names, continuation):
        self.server.record(namespace, page, 'responding', cycle)
        items = [fixture_pod(namespace, name) for name in names]
        for item in items:
            item['metadata']['resourceVersion'] = f'{namespace}-rv-{cycle}'
        try:
            self.json(200, dict(apiVersion='v1', kind='PodList',
                      metadata=dict(resourceVersion=f'{namespace}-rv-{cycle}', **{'continue': continuation}), items=items))
            self.wfile.flush()
            self.server.record(namespace, page, 'completed', cycle)
        except (BrokenPipeError, ConnectionResetError, TimeoutError, ssl.SSLError):
            self.server.record(namespace, page, 'cancelled', cycle)

    def watch_namespace(self, namespace):
        with self.server.evidence_lock:
            cycle = self.server.cycles[namespace]
        self.server.record(namespace, 0, 'watch', cycle)
        self.stream('application/json')
        if namespace == 'refresh' and cycle == 1:
            if self.server.wait_gate(namespace, 0, 'start-refresh', cycle):
                return self.end_chunks()
            return self.end_chunks()
        acknowledged = False
        for i in range(24):
            if self.server.stop.wait(1):
                break
            if namespace == 'fresh' and self.server.obsolete_done.is_set() and not acknowledged:
                value = fixture_pod('fresh', 'fresh-confirmed')
                value['metadata']['resourceVersion'] = 'fresh-after-late-rv'
                self.chunk(json.dumps(dict(type='ADDED', object=value)).encode() + b'\n')
                self.server.record('fresh', 0, 'acknowledged-late-release', cycle)
                acknowledged = True
            self.chunk(json.dumps(dict(type='BOOKMARK', object=dict(apiVersion='v1', kind='Pod',
                       metadata=dict(resourceVersion=f'{namespace}-quiet-{i}')))).encode() + b'\n')
        self.end_chunks()


def setup(state):
    server = PaginationServer(state)
    try:
        endpoint = f'https://127.0.0.1:{server.server_port}'
        cert, key = prepare(state, endpoint)
        config = state / 'synthetic.kubeconfig'
        value = json.loads(config.read_text())
        value['contexts'] = [dict(name='pagination', context=dict(cluster='kithscope-synthetic-loopback', user='synthetic', namespace='slow'))]
        value['current-context'] = 'pagination'
        atomic_json(config, value)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.minimum_version = ssl.TLSVersion.TLSv1_2
        tls.load_cert_chain(cert, key)
        server.tls = tls
        server.timeout = 0.25
        server.identity = dict(pid=os.getpid(), uuid=str(uuid.uuid4()), endpoint=endpoint,
                               config=str(config), context='pagination', synthetic=True)
        atomic_json(state / 'stats.json', dict(version=1, events=[], dropped_events=0))
        atomic_json(state / 'ready.json', server.identity)
        return server
    except Exception:
        server.server_close()
        raise


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--state-dir', type=Path, required=True)
    args = parser.parse_args()
    state = private_state(args.state_dir)
    server = setup(state)
    print(json.dumps(server.identity), flush=True)
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: server.stop.set())
    deadline = time.monotonic() + 180
    try:
        while not server.stop.is_set() and time.monotonic() < deadline:
            server.handle_request()
    finally:
        server.stop.set()
        server.server_close()
    if server.failed:
        raise SystemExit('Synthetic pagination handler failed')


if __name__ == '__main__':
    main()
