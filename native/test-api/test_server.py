"""Real HTTPS protocol checks against isolated synthetic server; no cluster access."""
import json
from pathlib import Path
import ssl
import socket
import tempfile
import threading
import time
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import server


class Protocol(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.state = Path(cls.tmp.name)
        cls.http = server.Server(('127.0.0.1', 0), server.Handler)
        cls.endpoint = 'https://127.0.0.1:' + str(cls.http.server_port)
        cert, key = server.prepare(cls.state, cls.endpoint)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        cls.http.tls = tls
        cls.trust = ssl.create_default_context(cafile=str(cls.state / 'ca.crt'))
        cls.thread = threading.Thread(target=cls.http.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.http.shutdown()
        cls.http.server_close()
        cls.thread.join(3)
        cls.tmp.cleanup()

    def request(self, path, token='synthetic', method='GET'):
        req = Request(self.endpoint + path, headers={'Authorization': 'Bearer ' + token}, method=method)
        return urlopen(req, context=self.trust, timeout=4)

    def value(self, path, **kw):
        with self.request(path, **kw) as response:
            return json.load(response)

    def failure(self, code, path, **kw):
        with self.assertRaises(HTTPError) as caught:
            self.request(path, **kw)
        self.assertEqual(caught.exception.code, code)
        self.assertEqual(json.load(caught.exception)['code'], code)
        headers = caught.exception.headers
        caught.exception.close()
        return headers

    def test_https_requires_generated_ca(self):
        with self.assertRaises(Exception):
            urlopen(self.endpoint + '/version', timeout=2)
        self.assertTrue(self.value('/version')['gitVersion'].endswith('-synthetic'))

    def test_paginated_typed_pods_preserve_distinct_uids(self):
        first = self.value('/api/v1/namespaces/kithscope-lab/pods?limit=200')
        second = self.value('/api/v1/namespaces/kithscope-lab/pods?continue=' + first['metadata']['continue'])
        self.assertEqual(first['kind'], 'PodList')
        self.assertEqual(len(first['items']) + len(second['items']), 4)
        self.assertEqual(len(set(p['metadata']['uid'] for p in first['items'] + second['items'])), 4)
        self.assertEqual(second['metadata']['continue'], '')

    def test_owner_chain_and_deployments(self):
        pod = self.value('/api/v1/namespaces/kithscope-lab/pods/crashing-pod')
        owner = pod['metadata']['ownerReferences'][0]
        rs = self.value('/apis/apps/v1/namespaces/kithscope-lab/replicasets/' + owner['name'])
        self.assertEqual(rs['metadata']['uid'], owner['uid'])
        dep = self.value('/apis/apps/v1/namespaces/kithscope-lab/deployments/' + rs['metadata']['ownerReferences'][0]['name'])
        self.assertEqual(dep['kind'], 'Deployment')
        self.assertEqual(dep['metadata']['uid'], rs['metadata']['ownerReferences'][0]['uid'])

    def test_event_filter_is_uid_specific(self):
        events = self.value('/api/v1/namespaces/kithscope-lab/events?fieldSelector=involvedObject.uid%3Dsynthetic-crashing-pod')
        self.assertEqual(len(events['items']), 1)
        self.assertEqual(events['items'][0]['reason'], 'BackOff')
        empty = self.value('/api/v1/namespaces/kithscope-lab/events?fieldSelector=involvedObject.uid%3Dobsolete')
        self.assertEqual(empty['items'], [])

    def test_current_and_previous_log_instances(self):
        for previous in ('false', 'true'):
            with self.request('/api/v1/namespaces/kithscope-lab/pods/crashing-pod/log?container=app&previous=' + previous + '&timestamps=true') as response:
                text = response.read(4096).decode()
            self.assertIn('SYNTHETIC crashing-pod/app', text)
            self.assertIn('previous exit=42' if previous == 'true' else 'current', text)
        self.failure(400, '/api/v1/namespaces/kithscope-lab/pods/healthy-pod/log?previous=true')
        self.failure(400, '/api/v1/namespaces/kithscope-lab/pods/pending/log')

    def test_denied_namespaces_preserve_namespaced_access(self):
        self.failure(403, '/api/v1/namespaces', token='synthetic-namespace-denied')
        self.assertEqual(self.value('/api/v1/namespaces/kithscope-lab/pods', token='synthetic-namespace-denied')['kind'], 'PodList')

    def test_list_allowed_watch_forbidden(self):
        self.assertEqual(self.value('/api/v1/namespaces/kithscope-lab/pods', token='synthetic-list-only')['kind'], 'PodList')
        self.failure(403, '/api/v1/namespaces/kithscope-lab/pods?watch=true', token='synthetic-list-only')

    def test_expired_auth_rate_and_missing_metrics(self):
        self.failure(410, '/api/v1/pods?resourceVersion=expired&watch=true')
        self.failure(401, '/api/v1/pods', token='synthetic-unauthorized')
        headers = self.failure(429, '/api/v1/pods', token='synthetic-rate-limited')
        self.assertEqual(headers['Retry-After'], '2')
        self.failure(404, '/apis/metrics.k8s.io/v1beta1/pods')

    def test_stats_track_log_and_watch_lifecycle_without_payloads(self):
        before = self.value('/_kithscope/stats')
        for kind, path, total, active in (
                ('log', '/api/v1/namespaces/kithscope-lab/pods/crashing-pod/log?follow=true', 'log_requests', 'active_logs'),
                ('watch', '/api/v1/namespaces/kithscope-lab/pods?watch=true', 'watch_requests', 'active_watches')):
            response = self.request(path)
            response.readline(65536)
            during = self.value('/_kithscope/stats')
            self.assertEqual(during[total], before[total] + 1)
            self.assertEqual(during[active], 1)
            # Stats reads themselves cannot open an extra log/watch subscription.
            again = self.value('/_kithscope/stats')
            self.assertEqual(again[total], during[total])
            response.close()
            deadline = time.monotonic() + 3
            while True:
                after = self.value('/_kithscope/stats')
                if after[active] == 0 or time.monotonic() >= deadline:
                    break
                time.sleep(0.05)
            self.assertEqual(after[active], 0, kind + ' did not release after client close')
            self.assertEqual(after[total], during[total])
            self.assertNotIn('SYNTHETIC', json.dumps(after))
            self.assertNotIn('Authorization', json.dumps(after))
            before = after

    def strict_tls_response(self, port, path):
        raw = socket.create_connection(('127.0.0.1', port), timeout=4)
        with self.trust.wrap_socket(raw, server_hostname='127.0.0.1', suppress_ragged_eofs=False) as tls:
            tls.sendall(('GET ' + path + ' HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer synthetic\r\nConnection: close\r\n\r\n').encode())
            body = bytearray()
            while len(body) <= 65536:
                chunk = tls.recv(4096)
                if not chunk:
                    return bytes(body)
                body.extend(chunk)
            self.fail('strict TLS response exceeded test bound')

    def test_stream_end_has_complete_http_framing_and_tls_close_notify(self):
        for path, expected in (
                ('/api/v1/namespaces/kithscope-lab/pods/crashing-pod/log?previous=true', b'previous exit=42'),
                ('/api/v1/namespaces/kithscope-lab/pods?watch=true&timeoutSeconds=1', b'MODIFIED')):
            response = self.strict_tls_response(self.http.server_port, path)
            headers, body = response.split(b'\r\n\r\n', 1)
            self.assertIn(b'HTTP/1.1 200', headers)
            self.assertIn(b'Transfer-Encoding: chunked', headers)
            self.assertTrue(body.endswith(b'0\r\n\r\n'))
            self.assertIn(expected, body)

    def test_strict_tls_probe_detects_original_abrupt_unframed_end(self):
        class Abrupt(server.Server):
            def shutdown_request(self, request):
                request.close()  # Intentionally reproduce the old TLS truncation.
        class Unframed(server.Handler):
            def do_GET(self):
                self.connection.sendall(b'HTTP/1.0 200 OK\r\n\r\nfixture line\n')
        abrupt = Abrupt(('127.0.0.1', 0), Unframed)
        abrupt.tls = self.http.tls
        thread = threading.Thread(target=abrupt.serve_forever, daemon=True)
        thread.start()
        try:
            with self.assertRaises(ssl.SSLEOFError):
                self.strict_tls_response(abrupt.server_port, '/reproduce-original-eof')
        finally:
            abrupt.shutdown()
            abrupt.server_close()
            thread.join(3)

    def test_watches_emit_modified_and_opaque_bookmarks(self):
        with self.request('/api/v1/namespaces/kithscope-lab/pods?watch=true') as response:
            first = json.loads(response.readline(65536))
            second = json.loads(response.readline(65536))
        self.assertEqual(first['type'], 'MODIFIED')
        self.assertEqual(second['type'], 'BOOKMARK')
        self.assertTrue(second['object']['metadata']['resourceVersion'].startswith('opaque-'))

    def test_mutating_verbs_denied(self):
        for method in ('POST', 'PUT', 'PATCH', 'DELETE'):
            self.failure(403, '/api/v1/namespaces/kithscope-lab/pods', method=method)


if __name__ == '__main__':
    unittest.main()
