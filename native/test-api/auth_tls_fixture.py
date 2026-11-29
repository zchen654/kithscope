#!/usr/bin/env python3
"""Task-owned exec-auth mTLS protocol fixture; never opens a kubeconfig or cluster."""
import http.server
import json
import os
from pathlib import Path
import ssl
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit, parse_qs

os.umask(0o077)
state = Path(sys.argv[1]).resolve()

def openssl(*args):
    subprocess.run(['openssl', *map(str, args)], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=10)

openssl('req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
        '-subj', '/CN=Kithscope task-owned auth CA', '-days', '2', '-keyout', state/'ca.key', '-out', state/'ca.crt')
for name in ('server', 'helper-one', 'helper-two'):
    openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
            '-subj', f'/CN={"localhost" if name == "server" else name}', '-keyout', state/f'{name}.key', '-out', state/f'{name}.csr')
    extensions = state/f'{name}.ext'
    extensions.write_text('subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n' if name == 'server' else 'extendedKeyUsage=clientAuth\n')
    openssl('x509', '-req', '-in', state/f'{name}.csr', '-CA', state/'ca.crt', '-CAkey', state/'ca.key',
            '-CAcreateserial', '-days', '2', '-extfile', extensions, '-out', state/f'{name}.crt')
    if name != 'server':
        (state/f'{name}.json').write_text(json.dumps(dict(apiVersion='client.authentication.k8s.io/v1', kind='ExecCredential',
            status=dict(clientCertificateData=(state/f'{name}.crt').read_text(), clientKeyData=(state/f'{name}.key').read_text()))))

log_pod = dict(apiVersion='v1', kind='Pod', metadata=dict(name='log-pod', namespace='test', uid='bridge-log-pod-uid', resourceVersion='pod-rv'), spec=dict(containers=[dict(name='main', image='task-owned-fixture')]), status=dict(phase='Running', conditions=[dict(type='Ready', status='True')], containerStatuses=[dict(name='main', ready=True, restartCount=0, image='task-owned-fixture', imageID='synthetic', state=dict(running=dict()))]))
widget_lock = threading.Lock()
widget = dict(apiVersion='sample.io/v1', kind='Widget', metadata=dict(name='one', namespace='test', uid='bridge-owned-uid', resourceVersion='rv-1', ownerReferences=[dict(apiVersion='sample.io/v1', kind='Widget', name='owner', uid='bridge-owner-uid', controller=True)]), spec=dict(replicas=2, future=dict(preserved=True)), status=dict(factual=True))

class Handler(http.server.BaseHTTPRequestHandler):
    def respond(self, code, value):
        payload = json.dumps(value).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        global widget
        path = urlsplit(self.path).path
        peer = dict(item for part in self.connection.getpeercert()['subject'] for item in part)
        with (state/'peers.jsonl').open('a') as stream:
            stream.write(json.dumps({'cn': peer['commonName'], 'path': path, 'watch': parse_qs(urlsplit(self.path).query).get('watch') == ['true']})+'\n')
        override = state/'widget-override.json'
        with widget_lock:
            if override.exists():
                widget = json.loads(override.read_text())
                override.unlink()
        if path == '/api':
            hold = state/'hold-first-discovery'
            selected_hold = False
            with widget_lock:
                if hold.exists():
                    hold.unlink()
                    selected_hold = True
            if selected_hold:
                (state/'discovery-started').write_text('owned')
                deadline = time.monotonic() + 15
                while not (state/'release-discovery').exists() and time.monotonic() < deadline:
                    time.sleep(0.005)
            return self.respond(200, {'versions': ['v1']})
        if path == '/apis':
            return self.respond(200, {'groups': [{'name': 'sample.io', 'preferredVersion': {'version': 'v1'}, 'versions': [{'groupVersion': 'sample.io/v1'}]}]})
        if path == '/api/v1':
            if (state/'acceptance-node.json').exists():
                return self.respond(200, {'groupVersion': 'v1', 'resources': [{'name': 'nodes', 'kind': 'Node', 'namespaced': False, 'verbs': ['get', 'list', 'patch']}, {'name': 'pods', 'kind': 'Pod', 'namespaced': True, 'verbs': ['get', 'list']}]})
            return self.respond(200, {'groupVersion': 'v1', 'resources': [{'name': 'namespaces', 'kind': 'Namespace', 'namespaced': False, 'verbs': ['get', 'list']}, {'name': 'pods', 'kind': 'Pod', 'namespaced': True, 'verbs': ['get', 'list']}, {'name': 'pods/log', 'kind': 'Pod', 'namespaced': True, 'verbs': ['get']}]})
        if path in ('/api/v1/nodes', '/api/v1/nodes/owned-node') and (state/'acceptance-node.json').exists():
            with widget_lock:
                node = json.loads((state/'acceptance-node.json').read_text())
            return self.respond(200, node if path.endswith('/owned-node') else dict(apiVersion='v1', kind='NodeList', metadata=dict(resourceVersion=node['metadata']['resourceVersion']), items=[node]))
        if path in ('/api/v1/pods', '/api/v1/namespaces/test/pods'):
            if parse_qs(urlsplit(self.path).query).get('watch') == ['true']:
                return self.respond(403, dict(apiVersion='v1', kind='Status', status='Failure', reason='Forbidden', code=403))
            if (state/'acceptance-node.json').exists() and 'fieldSelector' in parse_qs(urlsplit(self.path).query):
                return self.respond(200, dict(apiVersion='v1', kind='PodList', metadata=dict(resourceVersion='empty-node-pods'), items=[]))
            return self.respond(200, dict(apiVersion='v1', kind='PodList', metadata=dict(resourceVersion='pod-rv'), items=[log_pod]))
        if path == '/api/v1/namespaces/test/pods/log-pod':
            if (state/'hold-pod-get').exists():
                (state/'pod-get-started').write_text('owned')
                deadline = time.monotonic() + 15
                while not (state/'release-pod-get').exists() and time.monotonic() < deadline:
                    time.sleep(0.005)
            if (state/'deny-pod-get').exists():
                return self.respond(403, dict(apiVersion='v1', kind='Status', status='Failure', reason='Forbidden', code=403))
            return self.respond(200, log_pod)
        if path == '/api/v1/namespaces/test/pods/log-pod/log':
            payload = b'2026-11-07T00:00:00Z GOOD_INDEPENDENT_LOG\n'
            if (state/'acceptance-busy-logs').exists():
                payload *= 1024
            self.send_response(200)
            self.send_header('Content-Type', 'text/plain')
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
            return
        if path == '/apis/sample.io/v1':
            return self.respond(200, {'groupVersion': 'sample.io/v1', 'resources': [{'name': 'widgets', 'kind': 'Widget', 'namespaced': True, 'verbs': ['get', 'list', 'update', 'patch']}]})
        if path == '/apis/sample.io/v1/namespaces/test/widgets':
            if parse_qs(urlsplit(self.path).query).get('watch') == ['true']:
                return self.respond(403, dict(apiVersion='v1', kind='Status', status='Failure', reason='Forbidden', code=403))
            with widget_lock:
                if (state/'acceptance-widget-count').exists():
                    count = int((state/'acceptance-widget-count').read_text())
                    if not 1 <= count <= 8192:
                        return self.respond(400, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 400})
                    query = parse_qs(urlsplit(self.path).query)
                    start = int(query.get('continue', ['0'])[0])
                    end = min(count, start + min(250, int(query.get('limit', ['250'])[0])))
                    items = []
                    for index in range(start, end):
                        item = json.loads(json.dumps(widget))
                        if index:
                            item['metadata'].update(name=f'row-{index:04}', uid=f'bridge-row-uid-{index}')
                        items.append(item)
                    return self.respond(200, dict(apiVersion='sample.io/v1', kind='WidgetList', metadata=dict(resourceVersion=widget['metadata']['resourceVersion'], **{'continue': str(end) if end < count else ''}), items=items))
                return self.respond(200, dict(apiVersion='sample.io/v1', kind='WidgetList', metadata=dict(resourceVersion=widget['metadata']['resourceVersion']), items=[widget]))
        if path.startswith('/apis/metrics.k8s.io/'):
            if path == '/apis/metrics.k8s.io/v1beta1/nodes' and (state/'acceptance-node-metrics.json').exists():
                metrics = json.loads((state/'acceptance-node-metrics.json').read_text())
                for item in metrics.get('items', []):
                    if item.get('timestamp') == 'fixture-now':
                        item['timestamp'] = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())
                return self.respond(200, metrics)
            return self.respond(404, {'apiVersion': 'v1', 'kind': 'Status', 'status': 'Failure', 'reason': 'NotFound', 'code': 404})
        if path == '/apis/sample.io/v1/namespaces/test/widgets/owner':
            return self.respond(200, dict(apiVersion='sample.io/v1', kind='Widget', metadata=dict(name='owner', namespace='test', uid='bridge-owner-uid', resourceVersion='owner-rv'), spec=dict(role='factual-owner')))
        if path == '/apis/sample.io/v1/namespaces/test/widgets/one':
            with widget_lock:
                return self.respond(200, widget)
        return self.respond(200, dict(apiVersion='v1', kind='NamespaceList', metadata=dict(resourceVersion='opaque'), items=[]))

    def do_PATCH(self):
        if urlsplit(self.path).path != '/api/v1/nodes/owned-node' or not (state/'acceptance-node.json').exists():
            return self.respond(404, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 404})
        length = int(self.headers.get('Content-Length', '0'))
        if length > 1024 * 1024:
            return self.respond(413, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 413})
        patch = json.loads(self.rfile.read(length))
        with widget_lock:
            node = json.loads((state/'acceptance-node.json').read_text())
            if patch[0] != dict(op='test', path='/metadata/uid', value=node['metadata']['uid']) or patch[1] != dict(op='test', path='/metadata/resourceVersion', value=node['metadata']['resourceVersion']):
                return self.respond(409, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 409})
            candidate = patch[2]['value']
            if parse_qs(urlsplit(self.path).query).get('dryRun') != ['All']:
                candidate['metadata']['resourceVersion'] = str(int(node['metadata']['resourceVersion']) + 1)
                (state/'acceptance-node.json').write_text(json.dumps(candidate))
            return self.respond(200, candidate)

    def do_PUT(self):
        global widget
        length = int(self.headers.get('Content-Length', '0'))
        if length > 1024 * 1024:
            return self.respond(413, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 413})
        candidate = json.loads(self.rfile.read(length))
        with widget_lock:
            if candidate['metadata']['uid'] != widget['metadata']['uid'] or candidate['metadata']['resourceVersion'] != widget['metadata']['resourceVersion']:
                return self.respond(409, {'kind': 'Status', 'apiVersion': 'v1', 'status': 'Failure', 'code': 409})
            if parse_qs(urlsplit(self.path).query).get('dryRun') != ['All']:
                candidate['metadata']['resourceVersion'] = 'rv-2'
                widget = candidate
            return self.respond(200, candidate)
    def log_message(self, *_args):
        pass

server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(state/'server.crt', state/'server.key')
context.load_verify_locations(state/'ca.crt')
context.verify_mode = ssl.CERT_REQUIRED
server.socket = context.wrap_socket(server.socket, server_side=True)
ready = state/'ready.next'
ready.write_text(json.dumps({'endpoint': f'https://127.0.0.1:{server.server_port}'}))
ready.replace(state/'ready.json')
server.serve_forever()
