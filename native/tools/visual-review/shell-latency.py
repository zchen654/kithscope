#!/usr/bin/env python3
"""Shell typing latency of a diagnostic package against the owned loopback shell.

Starts `visual-fixture.py --shell` (an echoing peer that runs no command),
launches the diagnostic copy with a synthetic settings file, opens a shell on
api-gateway-6f9c7b-x2h8n, activates the app (macOS throttles the timers of a
background app, which no typing user sees) and types KEYS characters. Each is
timed from the key event to the first in-process rendering change of the
prompt line (`packaged-capture` `keyburst`; not compositor presentation, and
loopback has no network round trip).

  shell-latency.py --app "DIR/Kithscope UI Fixtures.app" --out native/artifacts/review/latency/RUN [--keys 40]

Never reads the user's kubeconfig or settings. Takes focus for the run.
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import time

root = Path(__file__).resolve().parents[3]
capture = root / 'native/tools/packaged-capture/capture'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--keys', type=int, default=40)
p.add_argument('--verify-input', action='store_true', help='check committed and marked input against a no-echo fixture')
a = p.parse_args()
out = a.out.resolve()
if not out.is_relative_to(root / 'native/artifacts'):
    p.error('Write under native/artifacts.')
out.mkdir(parents=True, exist_ok=False)
fixture = subprocess.Popen(['python3', str(root / 'native/tools/visual-review/visual-fixture.py'), '--shell',
                            '--output', str(out / 'fixture'), '--seconds', '600'],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
time.sleep(4)
if a.verify_input:
    (out / 'fixture/pod-shell.json').write_text(json.dumps({'mode': 'no-echo'}))
settings = out / 'settings.json'
settings.write_text(json.dumps(dict(
    version=1, appearance='light', accent='default',
    connections=[dict(name='Native visual review', path=str(out / 'fixture/selected.kubeconfig'),
                      context='visual-review', namespace='payments', namespaces=['payments'])],
    selectedConnection=0, hideTimestamps=False, reduceMotion=False, unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
run = out / 'run'


def send(*commands):
    return subprocess.run([str(capture), 'send', '--out', str(run), *commands], capture_output=True, text=True).stdout


subprocess.run([str(capture), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)], check=True)
time.sleep(3)
try:
    send('reopen', 'resize 1440 900', 'wait 1', 'clickax Connect Native visual review', 'wait 3', 'clickax Pods',
         'wait 2.5', 'clickax Actions for api-gateway-6f9c7b-x2h8n', 'wait 0.8', 'clickax Shell', 'wait 4',
         'activate', 'wait 0.6')
    if a.verify_input:
        def state(length, marked):
            result = send('editor-state')
            assert f'-> ok length={length} marked={marked}' in result, result

        send('type xxfixture', 'wait 0.3')
        state(0, 'false')
        result = send('ime に', 'wait 0.2')
        assert 'marked=true' in result, result
        state(1, 'true')
        send('imecommit 日', 'wait 0.2')
        state(0, 'false')
        send('type xx', 'wait 0.2')
        state(0, 'false')
        events = [json.loads(line) for line in (out / 'fixture/shell-events.jsonl').read_text().splitlines()]
        received = b''.join(bytes(e['bytes']) for e in events if e['channel'] == 0)
        assert received == 'xxfixture日xx'.encode(), 'unexpected bytes delivered to the no-echo peer'
        print('Passed native no-echo editor reset, repeated keys and marked-text commit.')
        raise SystemExit(0)
    # The prompt line of the docked shell at 1440x900; the echo lands right of the prompt.
    steps = []
    for _ in range(a.keys):
        steps += ['keyburst x 300 677 700 20 300', 'wait 0.2']
    log = send(*steps)
    send('shot after')
    values = [line.rsplit(' ', 1)[1] for line in log.splitlines() if line.startswith('keyburst')]
    times = sorted(float(v) for v in values if v.replace('.', '', 1).isdigit())
    summary = dict(keys=a.keys, measured=len(times), unchanged=len(values) - len(times),
                   median=statistics.median(times) if times else None,
                   p90=times[int(len(times) * 0.9) - 1] if times else None,
                   min=times[0] if times else None, max=times[-1] if times else None, samples=times)
    (out / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
    print(json.dumps({k: v for k, v in summary.items() if k != 'samples'}))
finally:
    subprocess.run([str(capture), 'stop', '--out', str(run)], capture_output=True)
    fixture.terminate()
