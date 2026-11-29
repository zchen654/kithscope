"""Isolated actual-HTTPS fixture protocol checks; never reads a cluster/config.

Run explicitly with python3 native/test-api/test_rate_limit_server.py.
"""
import json
from pathlib import Path
import ssl
import tempfile
import threading
import unittest
from urllib.error import HTTPError
from urllib.request import build_opener, HTTPSHandler, ProxyHandler, Request

import rate_limit_server as fixture


class Protocol(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.state = Path(self.temporary.name)
        self.server = fixture.setup(self.state)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.trust = ssl.create_default_context(cafile=str(self.state / 'ca.crt'))
        self.opener = build_opener(ProxyHandler({}), HTTPSHandler(context=self.trust))
        self.addCleanup(self.close)

    def close(self):
        self.server.stop.set()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(3)

    def request(self, path, account='old'):
        token = 'synthetic' if account == 'old' else 'synthetic-namespace-denied'
        req = Request(self.server.identity['endpoint'] + path,
                      headers={'Authorization': 'Bearer ' + token})
        try:
            response = self.opener.open(req, timeout=3)
        except HTTPError as error:
            response = error
        with response:
            return response.getcode(), response.headers, json.loads(response.read(65536))

    def test_throttle_has_body_and_header_hint_but_recovery_is_header_only(self):
        for namespace in ('throttle', 'recovery'):
            code, headers, body = self.request('/api/v1/namespaces/' + namespace + '/pods')
            self.assertEqual(code, 429)
            self.assertEqual(headers['Retry-After'], '5')
            self.assertEqual(body['code'], 429)
            if namespace == 'throttle':
                self.assertEqual(body['details']['retryAfterSeconds'], 5)
            else:
                self.assertNotIn('details', body)

    def test_recovery_retries_are_separate_per_context_and_third_list_is_ready(self):
        for account in ('old', 'new'):
            for _ in range(2):
                code, headers, body = self.request('/api/v1/namespaces/recovery/pods', account)
                self.assertEqual(code, 429)
                self.assertEqual(headers['Retry-After'], '5')
                self.assertNotIn('details', body)
            code, _, body = self.request('/api/v1/namespaces/recovery/pods', account)
            self.assertEqual(code, 200)
            self.assertEqual(body['items'][0]['metadata']['uid'], 'recovered-' + account)
        stats = json.loads((self.state / 'stats.json').read_text())
        self.assertEqual(stats['counters']['old/recovery/pods/list']['statuses'], {'429': 2, '200': 1})
        self.assertEqual(stats['counters']['new/recovery/pods/list']['statuses'], {'429': 2, '200': 1})

    def test_both_contexts_catalog_succeeds_and_fresh_uid_is_context_specific(self):
        for account in ('old', 'new'):
            code, _, body = self.request('/api/v1/namespaces', account)
            self.assertEqual(code, 200)
            self.assertEqual([n['metadata']['name'] for n in body['items']], list(fixture.SCENARIOS))
            code, _, body = self.request('/api/v1/namespaces/fresh/pods', account)
            self.assertEqual(code, 200)
            self.assertEqual(body['items'][0]['metadata']['uid'], 'fresh-' + account)

    def test_ready_and_stats_files_are_private_bounded_and_contain_no_tokens(self):
        ready = json.loads((self.state / 'ready.json').read_text())
        self.assertEqual(ready, self.server.identity)
        self.assertTrue(ready['synthetic'])
        self.assertEqual(ready['contexts'], ['old', 'new'])
        self.request('/api/v1/namespaces/throttle/pods')
        before = (self.state / 'stats.json').read_bytes()
        code, _, value = self.request('/_kithscope/stats')
        self.assertEqual(code, 200)
        self.assertEqual(value['events'][0]['account'], 'old')
        self.assertEqual(value['events'][0]['namespace'], 'throttle')
        self.assertFalse(value['events'][0]['watch'])
        self.assertEqual(value['events'][0]['status'], 429)
        self.assertEqual((self.state / 'stats.json').read_bytes(), before)
        for name in ('ready.json', 'stats.json', 'synthetic.kubeconfig', 'ca.key', 'localhost.key'):
            self.assertEqual((self.state / name).stat().st_mode & 0o777, 0o600)
        self.assertLessEqual(len(before), fixture.MAX_METADATA_BYTES)
        self.assertNotIn(b'Authorization', before)
        self.assertNotIn(b'synthetic-namespace-denied', before)
        self.assertFalse(list(self.state.glob('.*.tmp')))

    def test_stats_history_remains_bounded(self):
        # Direct metadata events test retention without a request/load burst.
        for _ in range(fixture.MAX_EVENTS + 2):
            self.server.record('old', 'throttle', 'pods', 'list', '/api/v1/namespaces/throttle/pods', 429)
        stats = json.loads((self.state / 'stats.json').read_text())
        self.assertEqual(len(stats['events']), fixture.MAX_EVENTS)
        self.assertEqual(stats['dropped_events'], 2)
        self.assertEqual(stats['counters']['old/throttle/pods/list']['requests'], fixture.MAX_EVENTS + 2)
        self.assertLessEqual((self.state / 'stats.json').stat().st_size, fixture.MAX_METADATA_BYTES)


class StateSafety(unittest.TestCase):
    def test_existing_nonempty_state_is_not_reused(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            original = directory / 'original'
            original.write_text('untouched')
            with self.assertRaises(RuntimeError):
                fixture.private_state(directory)
            self.assertEqual(original.read_text(), 'untouched')

    def test_group_accessible_state_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            directory.chmod(0o750)
            with self.assertRaises(RuntimeError):
                fixture.private_state(directory)


if __name__ == '__main__':
    unittest.main()
