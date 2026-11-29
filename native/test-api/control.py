#!/usr/bin/env python3
"""Status/stop only the TLS-and-UUID-verified owned synthetic server process."""
import argparse
import json
import os
from pathlib import Path
import signal
import ssl
import subprocess
import time
from urllib.parse import urlsplit
from urllib.request import build_opener, HTTPSHandler, ProxyHandler

STATE = Path(__file__).resolve().parents[2] / 'native/artifacts/test-api'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=('status', 'stats', 'stop'))
    args = parser.parse_args()
    record = STATE / 'process.json'
    if STATE.is_symlink() or record.is_symlink():
        raise SystemExit('Refusing symlinked ownership state')
    r = json.loads(record.read_text())
    url = urlsplit(r['endpoint'])
    if url.scheme != 'https' or url.hostname != '127.0.0.1' or url.username or url.password or r['pid'] <= 1 or not r['synthetic']:
        raise SystemExit('Refusing invalid owned identity')
    context = ssl.create_default_context(cafile=str(STATE / 'ca.crt'))
    opener = build_opener(ProxyHandler({}), HTTPSHandler(context=context))
    with opener.open(r['endpoint'] + '/_kithscope/identity', timeout=3) as response:
        actual = json.loads(response.read(4096))
    if any(actual.get(k) != r[k] for k in ('pid', 'uuid', 'endpoint', 'source', 'synthetic')):
        raise SystemExit('TLS endpoint UUID/process/source identity mismatch')
    command = subprocess.run(['ps', '-p', str(r['pid']), '-o', 'command='], capture_output=True, text=True, check=True).stdout.strip()
    if not (command.endswith('Python native/test-api/server.py') or command.endswith('python3 native/test-api/server.py') or command.endswith('python3 ' + r['source']) or command.endswith('Python ' + r['source'])):
        raise SystemExit('Owned process command changed; no signal sent')
    if args.command == 'status':
        print(json.dumps(actual, indent=2))
        return
    if args.command == 'stats':
        with opener.open(r['endpoint'] + '/_kithscope/stats', timeout=3) as response:
            print(json.dumps(json.loads(response.read(8192)), indent=2))
        return
    os.kill(r['pid'], signal.SIGTERM)
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        check = subprocess.run(['ps', '-p', str(r['pid']), '-o', 'stat='], capture_output=True, text=True)
        if check.returncode or check.stdout.strip().startswith('Z'):
            print('Stopped exact TLS/UUID-verified synthetic server PID', r['pid'])
            return
        time.sleep(0.1)
    raise SystemExit('Stop signal sent; process exit not confirmed within6s. Do not signal a different PID.')


if __name__ == '__main__':
    main()
