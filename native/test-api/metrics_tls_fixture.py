#!/usr/bin/env python3
"""Task-owned Prometheus TLS protocol fixture; no Kubernetes or user config access."""
import http.server
import json
from pathlib import Path
import ssl
import subprocess
import sys
from urllib.parse import urlsplit, parse_qs
state = Path(sys.argv[1]).resolve()
def openssl(*args):
    subprocess.run(['openssl', *map(str, args)], check=True, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, timeout=10)
openssl('req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
        '-subj', '/CN=Kithscope task-owned metrics CA', '-days', '2', '-keyout', state/'ca.key', '-out', state/'ca.crt')
openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes',
        '-subj', '/CN=localhost', '-keyout', state/'server.key', '-out', state/'server.csr')
(state/'server.ext').write_text('subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
openssl('x509', '-req', '-in', state/'server.csr', '-CA', state/'ca.crt', '-CAkey', state/'ca.key',
        '-CAcreateserial', '-days', '2', '-extfile', state/'server.ext', '-out', state/'server.crt')
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        request = urlsplit(self.path)
        query = parse_qs(request.query).get('query', [''])[0]
        code = 403 if query == 'denied' else 404 if query == 'missing' else 429 if query == 'limited' else 200
        if request.path != '/prometheus/api/v1/query_range':
            code = 404
        payload = json.dumps({'status':'success','data':{'resultType':'matrix','result':[
            {'metric':{'pod':'fixture'},'values':[[1,'NaN'],[2,'0'],[3,'1.5']]}]}}).encode()
        self.send_response(code)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)
    def log_message(self, *_args):
        pass
server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(state/'server.crt', state/'server.key')
server.socket = context.wrap_socket(server.socket, server_side=True)
(state/'ready.next').write_text(json.dumps({'endpoint':f'https://127.0.0.1:{server.server_port}/prometheus'}))
(state/'ready.next').replace(state/'ready.json')
server.serve_forever()
