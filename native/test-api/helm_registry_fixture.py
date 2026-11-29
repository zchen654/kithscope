#!/usr/bin/env python3
"""Owned HTTPS Helm repository and OCI registry; fixture credentials never leave this task."""
import base64
import hashlib
import http.server
import json
from pathlib import Path
import ssl
import subprocess
import sys
import threading
from urllib.parse import urlsplit
state = Path(sys.argv[1]).resolve()
chart = Path(sys.argv[2]).resolve().read_bytes()
def openssl(*args):
    subprocess.run(['openssl', *map(str, args)], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=10)
openssl('req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
        '-subj', '/CN=Kithscope task-owned Helm registry CA', '-days', '2', '-keyout', state/'ca.key', '-out', state/'ca.crt')
openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
        '-subj', '/CN=localhost', '-keyout', state/'server.key', '-out', state/'server.csr')
(state/'server.ext').write_text('subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
openssl('x509', '-req', '-in', state/'server.csr', '-CA', state/'ca.crt', '-CAkey', state/'ca.key',
        '-CAcreateserial', '-days', '2', '-extfile', state/'server.ext', '-out', state/'server.crt')
config = json.dumps({'name':'fixture','version':'1.0.0','apiVersion':'v2'}, separators=(',', ':')).encode()
digest = lambda data: 'sha256:' + hashlib.sha256(data).hexdigest()
manifest = json.dumps({'schemaVersion':2,'mediaType':'application/vnd.oci.image.manifest.v1+json',
    'config':{'mediaType':'application/vnd.cncf.helm.config.v1+json','digest':digest(config),'size':len(config)},
    'layers':[{'mediaType':'application/vnd.cncf.helm.chart.content.v1.tar+gzip','digest':digest(chart),'size':len(chart)}]}, separators=(',', ':')).encode()
expected = 'Basic ' + base64.b64encode(b'fixture-user:fixture-password').decode()
counts = {'repo':0,'oci':0,'denied':0}
lock = threading.Lock()
class Handler(http.server.BaseHTTPRequestHandler):
    def do_HEAD(self): self.respond(False)
    def do_GET(self): self.respond(True)
    def respond(self, write):
        path = urlsplit(self.path).path
        authorized = self.headers.get('Authorization') == expected
        with lock:
            counts['denied' if not authorized else 'repo' if path.startswith('/repo/') else 'oci'] += 1
            (state/'stats.json').write_text(json.dumps(counts))
        if not authorized:
            self.send_response(401); self.send_header('WWW-Authenticate','Basic realm="Kithscope task-owned fixture"'); self.send_header('Content-Length','0');self.end_headers();return
        if path == '/repo/index.yaml':
            payload = json.dumps({'apiVersion':'v1','entries':{'fixture':[{'apiVersion':'v2','name':'fixture','version':'1.0.0',
                'urls':[f'https://127.0.0.1:{self.server.server_port}/repo/fixture-1.0.0.tgz'],'digest':hashlib.sha256(chart).hexdigest()}]}}).encode()
            content_type = 'application/yaml'
        elif path == '/repo/fixture-1.0.0.tgz': payload,content_type = chart,'application/gzip'
        elif path in ('/v2','/v2/'): payload,content_type = b'{}','application/json'
        elif path in ('/v2/fixture/manifests/1.0.0','/v2/fixture/manifests/'+digest(manifest)):
            payload,content_type = manifest,'application/vnd.oci.image.manifest.v1+json'
        elif path == '/v2/fixture/blobs/'+digest(config): payload,content_type = config,'application/vnd.cncf.helm.config.v1+json'
        elif path == '/v2/fixture/blobs/'+digest(chart): payload,content_type = chart,'application/vnd.cncf.helm.chart.content.v1.tar+gzip'
        else:
            self.send_response(404);self.send_header('Content-Length','0');self.end_headers();return
        self.send_response(200);self.send_header('Content-Type',content_type);self.send_header('Content-Length',str(len(payload)));self.send_header('Docker-Content-Digest',digest(payload));self.send_header('Docker-Distribution-Api-Version','registry/2.0');self.end_headers()
        if write:self.wfile.write(payload)
    def log_message(self,*_args):pass
server = http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);context.load_cert_chain(state/'server.crt',state/'server.key')
server.socket = context.wrap_socket(server.socket,server_side=True)
(state/'ready.next').write_text(json.dumps({'endpoint':f'https://127.0.0.1:{server.server_port}','registry':f'127.0.0.1:{server.server_port}'}))
(state/'ready.next').replace(state/'ready.json')
server.serve_forever()
