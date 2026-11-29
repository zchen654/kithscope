#!/usr/bin/env python3
"""Owned loopback HTTP CONNECT/SOCKS5 to a TLS Kubernetes fixture only."""
import http.server
import json
from pathlib import Path
import select
import socket
import socketserver
import ssl
import subprocess
import sys
import threading
import time

state = Path(sys.argv[1]).resolve()

def openssl(*arguments):
    subprocess.run(['openssl', *map(str, arguments)], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)

openssl('req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
        '-nodes', '-subj', '/CN=Kithscope owned proxy CA', '-days', '2',
        '-keyout', state/'ca.key', '-out', state/'ca')
openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
        '-nodes', '-subj', '/CN=localhost', '-keyout', state/'key', '-out', state/'server.csr')
(state/'server.ext').write_text('subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
openssl('x509', '-req', '-in', state/'server.csr', '-CA', state/'ca', '-CAkey', state/'ca.key',
        '-CAcreateserial', '-days', '2', '-extfile', state/'server.ext', '-out', state/'server.crt')
lock = threading.Lock()

def record(value):
    with lock, (state/'requests.jsonl').open('a') as stream:
        stream.write(json.dumps(value)+'\n')

class Api(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        record(dict(api=self.path, token=self.headers.get('Authorization')))
        payload = json.dumps(dict(apiVersion='v1', kind='NamespaceList',
                                  metadata=dict(resourceVersion='proxy-rv'), items=[])).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_args):
        pass

api = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Api)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(state/'server.crt', state/'key')
api.socket = tls.wrap_socket(api.socket, server_side=True)
threading.Thread(target=api.serve_forever, daemon=True).start()

def exact(stream, size):
    data = bytearray()
    while len(data) < size:
        part = stream.recv(size-len(data))
        if not part:
            raise EOFError()
        data.extend(part)
    return bytes(data)

def relay(client):
    with socket.create_connection(('127.0.0.1', api.server_port), timeout=3) as upstream:
        client.settimeout(None)
        upstream.settimeout(None)
        while True:
            ready, _, _ = select.select([client, upstream], [], [], 5)
            if not ready:
                return
            for source in ready:
                data = source.recv(65536)
                if not data:
                    return
                (upstream if source is client else client).sendall(data)

class Proxy(socketserver.BaseRequestHandler):
    mode = 'http'

    def handle(self):
        try:
            self.request.settimeout(5)
            if self.mode == 'stall':
                time.sleep(3)
                return
            if self.mode in ('http', 'denied'):
                head = bytearray()
                while not head.endswith(b'\r\n\r\n') and len(head) < 8192:
                    head.extend(exact(self.request, 1))
                line = head.split(b'\r\n', 1)[0].decode()
                record(dict(proxy=self.mode, request=line))
                assert line == f'CONNECT 127.0.0.1:{api.server_port} HTTP/1.1', line
                if self.mode == 'denied':
                    self.request.sendall(b'HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n')
                    return
                self.request.sendall(b'HTTP/1.1 200 Connection Established\r\n\r\n')
            else:
                version, count = exact(self.request, 2)
                assert version == 5 and 0 in exact(self.request, count)
                self.request.sendall(b'\x05\x00')
                version, command, _, family = exact(self.request, 4)
                assert version == 5 and command == 1
                if family == 1:
                    host = socket.inet_ntop(socket.AF_INET, exact(self.request, 4))
                elif family == 3:
                    host = exact(self.request, exact(self.request, 1)[0]).decode()
                else:
                    raise ValueError('Unexpected SOCKS address family')
                port = int.from_bytes(exact(self.request, 2), 'big')
                assert host == '127.0.0.1' and port == api.server_port
                record(dict(proxy='socks5', host=host, port=port))
                self.request.sendall(b'\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x00')
            relay(self.request)
        except (OSError, EOFError):
            pass

class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True

ports = {}
for mode in ('http', 'socks5', 'denied', 'stall'):
    handler = type(mode, (Proxy,), dict(mode=mode))
    server = Server(('127.0.0.1', 0), handler)
    ports[mode] = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
(state/'ready.tmp').write_text(json.dumps(dict(endpoint=f'https://127.0.0.1:{api.server_port}', **ports)))
(state/'ready.tmp').replace(state/'ready.json')
threading.Event().wait()
