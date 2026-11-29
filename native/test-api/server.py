#!/usr/bin/env python3
"""Explicit HTTPS loopback Kubernetes protocol fixture, not a Kubernetes cluster."""
import argparse
import base64
from copy import deepcopy
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import signal
import ssl
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit
import uuid

from fixtures import NS, objects

ROOT = Path(__file__).resolve().parents[2]
STATE = ROOT / 'native/artifacts/test-api'
STOP = threading.Event()
KINDS = dict(pods='Pod', deployments='Deployment', replicasets='ReplicaSet', events='Event', namespaces='Namespace')


def status(code, message):
    return dict(apiVersion='v1', kind='Status', status='Failure', message=message,
                reason={401: 'Unauthorized', 403: 'Forbidden', 404: 'NotFound', 410: 'Expired', 429: 'TooManyRequests'}.get(code, 'BadRequest'), code=code)


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 16
    allow_reuse_address = False

    def __init__(self, address, handler):
        self.slots = threading.BoundedSemaphore(16)
        self.stats_lock = threading.Lock()
        self.stats = dict(requests=0, active=0, peak_active=0, rejected=0, log_requests=0, active_logs=0, watch_requests=0, active_watches=0, by_resource={})
        super().__init__(address, handler)

    def get_request(self):
        sock, address = self.socket.accept()
        sock.settimeout(2)
        try:
            return self.tls.wrap_socket(sock, server_side=True), address
        except Exception:
            sock.close()
            raise

    def shutdown_request(self, request):
        # HTTP bodies carry complete framing; also send TLS close_notify when
        # the peer permits it. Bound the reciprocal-alert wait for cancelled clients.
        try:
            request.settimeout(0.5)
            raw = request.unwrap()
            raw.close()
        except (OSError, ValueError):
            request.close()

    def process_request(self, request, address):
        if not self.slots.acquire(blocking=False):
            with self.stats_lock:
                self.stats['rejected'] += 1
            self.shutdown_request(request)
            return
        super().process_request(request, address)

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()


class Handler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    server_version = 'KithscopeSyntheticAPI/1'
    sys_version = ''

    def setup(self):
        super().setup()
        self.connection.settimeout(3)

    def log_message(self, *args):
        pass  # Never print request headers, tokens, kubeconfigs or log text.

    def json(self, code, value):
        body = json.dumps(value, separators=(',', ':')).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Connection', 'close')
        self.close_connection = True
        if code == 429:
            self.send_header('Retry-After', '2')
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        with self.server.stats_lock:
            self.server.stats['requests'] += 1
            self.server.stats['active'] += 1
            self.server.stats['peak_active'] = max(self.server.stats['peak_active'], self.server.stats['active'])
        try:
            self.route()
        except (BrokenPipeError, ConnectionResetError, TimeoutError, ssl.SSLError):
            pass
        finally:
            with self.server.stats_lock:
                self.server.stats['active'] -= 1

    def route(self):
        if len(self.path) > 4096:
            return self.json(400, status(400, 'Synthetic request URI too long'))
        url = urlsplit(self.path)
        if url.path == '/_kithscope/stats':
            with self.server.stats_lock:
                snapshot = deepcopy(self.server.stats)
            return self.json(200, snapshot)
        if url.path == '/_kithscope/identity':
            return self.json(200, self.server.identity)
        query = parse_qs(url.query)
        path = url.path.strip('/').split('/')
        account = self.headers.get('Authorization', '').removeprefix('Bearer ')
        if account == 'synthetic-unauthorized':
            return self.json(401, status(401, 'Synthetic expired token'))
        if account == 'synthetic-rate-limited':
            return self.json(429, status(429, 'Synthetic rate limit'))
        if account not in ('synthetic', 'synthetic-namespace-denied', 'synthetic-list-only'):
            return self.json(401, status(401, 'Select an explicit synthetic account'))
        if url.path == '/version':
            return self.json(200, dict(major='1', minor='35', gitVersion='v1.35.0-synthetic'))
        if path[:2] == ['api', 'v1']:
            api_version, rest = 'v1', path[2:]
        elif path[:3] == ['apis', 'apps', 'v1']:
            api_version, rest = 'apps/v1', path[3:]
        else:
            return self.json(404, status(404, 'Synthetic endpoint unavailable'))
        namespace = None
        if len(rest) >= 3 and rest[0] == 'namespaces':
            namespace, rest = rest[1], rest[2:]
        if not rest or rest[0] not in KINDS:
            return self.json(404, status(404, 'Synthetic resource unavailable'))
        resource = rest[0]
        with self.server.stats_lock:
            counts = self.server.stats['by_resource']
            counts[resource] = counts.get(resource, 0) + 1
        if resource == 'namespaces' and account != 'synthetic':
            return self.json(403, status(403, 'Synthetic namespace enumeration denied; enter kithscope-lab manually'))
        if namespace not in (None, NS, 'empty'):
            return self.json(403, status(403, 'Synthetic namespace denied'))
        watch = query.get('watch', ['false'])[0] == 'true'
        if watch and account == 'synthetic-list-only':
            return self.json(403, status(403, 'Synthetic watch denied; retained list is a snapshot'))
        if query.get('resourceVersion') == ['expired']:
            return self.json(410, status(410, 'Synthetic resource version expired'))
        values = objects(resource) if namespace != 'empty' else []
        if len(rest) > 1:
            value = next((v for v in values if v['metadata']['name'] == rest[1]), None)
            if value is None:
                return self.json(404, status(404, 'Synthetic object not found'))
            if len(rest) == 3 and rest[2] == 'log' and resource == 'pods':
                return self.tracked_stream('log_requests', 'active_logs', self.logs, value, query)
            if len(rest) > 2:
                return self.json(404, status(404, 'Synthetic subresource unavailable'))
            return self.json(200, value)
        selector = query.get('fieldSelector', [''])[0]
        if selector.startswith('involvedObject.uid='):
            uid = selector.split('=', 1)[1]
            values = [v for v in values if v.get('involvedObject', {}).get('uid') == uid]
        label = query.get('labelSelector', [''])[0]
        if '=' in label:
            key, val = label.split('=', 1)
            values = [v for v in values if v['metadata'].get('labels', {}).get(key) == val]
        if watch:
            return self.tracked_stream('watch_requests', 'active_watches', self.watch, values, query)
        try:
            limit = min(2, max(1, int(query.get('limit', ['2'])[0])))
            offset = int(query.get('continue', ['0'])[0])
            if offset < 0 or offset > 100:
                raise ValueError()
        except ValueError:
            return self.json(400, status(400, 'Synthetic pagination token invalid'))
        page = values[offset:offset + limit]
        token = str(offset + limit) if offset + limit < len(values) else ''
        return self.json(200, dict(apiVersion=api_version, kind=KINDS[resource] + 'List',
                                  metadata=dict(resourceVersion='opaque-fixture-v1', **{'continue': token}), items=page))

    def tracked_stream(self, total, active, method, *args):
        with self.server.stats_lock:
            self.server.stats[total] += 1
            self.server.stats[active] += 1
        try:
            return method(*args)
        finally:
            with self.server.stats_lock:
                self.server.stats[active] -= 1

    def stream(self, content_type):
        self.send_response(200)
        self.send_header('Content-Type', content_type)
        self.send_header('Transfer-Encoding', 'chunked')
        self.send_header('Connection', 'close')
        self.close_connection = True
        self.end_headers()

    def chunk(self, body):
        self.wfile.write(f'{len(body):X}\r\n'.encode() + body + b'\r\n')
        self.wfile.flush()

    def end_chunks(self):
        # Only normal completion writes the terminator. Real errors remain
        # observably truncated; clients must not mistake them for clean EOF.
        self.wfile.write(b'0\r\n\r\n')
        self.wfile.flush()

    def watch(self, values, query):
        try:
            seconds = min(24, max(1, int(query.get('timeoutSeconds', ['24'])[0])))
        except ValueError:
            return self.json(400, status(400, 'Synthetic watch timeout invalid'))
        self.stream('application/json')
        for i in range(seconds):
            if STOP.wait(1):
                break
            if values and i % 3 == 0:
                value = deepcopy(values[0])
                value['metadata']['resourceVersion'] = 'opaque-update-' + str(i)
                event = dict(type='MODIFIED', object=value)
            else:
                event = dict(type='BOOKMARK', object=dict(apiVersion=values[0]['apiVersion'] if values else 'v1', kind=values[0]['kind'] if values else 'Pod', metadata=dict(resourceVersion='opaque-bookmark-' + str(i))))
            self.chunk(json.dumps(event).encode() + b'\n')
        self.end_chunks()

    def logs(self, pod, query):
        container = query.get('container', ['app'])[0]
        if container not in [c['name'] for c in pod['spec']['containers']]:
            return self.json(400, status(400, 'Synthetic unknown container'))
        previous = query.get('previous', ['false'])[0] == 'true'
        if pod['metadata']['name'] == 'pending' or previous and pod['metadata']['name'] != 'crashing-pod':
            return self.json(400, status(400, 'Synthetic requested container history is unavailable'))
        self.stream('text/plain; charset=utf-8')
        follow = query.get('follow', ['false'])[0] == 'true' and not previous
        for i in range(1200 if follow else 3):
            now = datetime.now(timezone.utc).isoformat().replace('+00:00', 'Z')
            stamp = now + ' ' if query.get('timestamps', ['false'])[0] == 'true' else ''
            instance = 'previous exit=42' if previous else 'current'
            line = f'{stamp}SYNTHETIC {pod["metadata"]["name"]}/{container} {instance} sequence={i}\n'
            self.chunk(line.encode())
            if follow and STOP.wait(0.25):
                break
        self.end_chunks()

    def do_POST(self):
        self.json(403, status(403, 'Synthetic server is read-only'))

    do_PUT = do_PATCH = do_DELETE = do_POST


def prepare(state, endpoint):
    cert, key = state / 'localhost.crt', state / 'localhost.key'
    ca_cert, ca_key = state / 'ca.crt', state / 'ca.key'
    conf = state / 'openssl.cnf'
    conf.write_text('[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=Kithscope Synthetic API\n[ext]\nsubjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,digitalSignature,keyEncipherment,keyCertSign\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n')
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-config', str(conf), '-keyout', str(ca_key), '-out', str(ca_cert)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    csr = state / 'localhost.csr'
    extensions = state / 'localhost.ext'
    extensions.write_text('subjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n')
    subprocess.run(['openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost', '-keyout', str(key), '-out', str(csr)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    subprocess.run(['openssl', 'x509', '-req', '-in', str(csr), '-CA', str(ca_cert), '-CAkey', str(ca_key), '-CAcreateserial', '-days', '2', '-extfile', str(extensions), '-out', str(cert)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    ca = base64.b64encode(ca_cert.read_bytes()).decode()
    contexts, users = [], []
    for mode in ('synthetic', 'namespace-denied', 'list-only', 'unauthorized', 'rate-limited'):
        contexts.append(dict(name=mode, context=dict(cluster='kithscope-synthetic-loopback', user=mode, namespace=NS)))
        users.append(dict(name=mode, user=dict(token=mode if mode == 'synthetic' else 'synthetic-' + mode)))
    config = dict(apiVersion='v1', kind='Config', clusters=[dict(name='kithscope-synthetic-loopback', cluster=dict(server=endpoint, **{'certificate-authority-data': ca}))], contexts=contexts, users=users, **{'current-context': 'synthetic'})
    (state / 'synthetic.kubeconfig').write_text(json.dumps(config, indent=2))
    return cert, key


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', type=int, default=0)
    args = parser.parse_args()
    STATE.mkdir(parents=True, exist_ok=True, mode=0o700)
    if STATE.is_symlink():
        raise SystemExit('Refusing symlinked project-local state')
    record_path = STATE / 'process.json'
    if record_path.exists():
        previous = json.loads(record_path.read_text())
        try:
            os.kill(previous['pid'], 0)
        except ProcessLookupError:
            pass
        else:
            raise SystemExit('Recorded PID still exists; inspect exact identity before another launch')
    server = Server(('127.0.0.1', args.port), Handler)
    endpoint = f'https://127.0.0.1:{server.server_port}'
    cert, key = prepare(STATE, endpoint)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_2
    tls.load_cert_chain(cert, key)
    server.tls = tls
    server.timeout = 0.5
    identity = str(uuid.uuid4())
    record = dict(pid=os.getpid(), uuid=identity, endpoint=endpoint, context='synthetic', config=str(STATE / 'synthetic.kubeconfig'), source=str(Path(__file__).resolve()), synthetic=True)
    server.identity = record
    record_path.write_text(json.dumps(record, indent=2))
    print(json.dumps(record), flush=True)
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: STOP.set())
    try:
        while not STOP.is_set():
            server.handle_request()
    finally:
        STOP.set()
        server.server_close()
        with server.stats_lock:
            (STATE / 'last-stats.json').write_text(json.dumps(server.stats, indent=2))
        record['stopped'] = True
        record_path.write_text(json.dumps(record, indent=2))


if __name__ == '__main__':
    main()
