#!/usr/bin/env python3
"""Walk the keyboard focus order of a diagnostic copy's main screens.

Drives `Kithscope UI Fixtures.app` on the loopback fixture (visual-fixture.py)
with the in-process capture library: on each screen it presses Tab up to
--presses times and records the focused accessibility element after each.
The window is made key in process; the app is never activated.

  tab-order.py --app ".../Kithscope UI Fixtures.app" --kubeconfig .../selected.kubeconfig \\
               --out native/artifacts/review/tab-order

Writes ORDER.md: per screen, the focus stops in order, then the problems:
a stop with no name, a stop with no size (invisible), focus that does not
move, and the stop where the order returns to its start (the cycle length).
"""
import argparse
import json
import re
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--kubeconfig', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--presses', type=int, default=60)
a = p.parse_args()

SCREENS = [
    ('Overview', ['clickax Overview', 'wait 1.2']),
    ('Pods list', ['clickax Pods', 'wait 2']),
    ('Pod inspector', ['clickax checkout-api-7d8f5c-9fpx3', 'wait 1.5']),
    ('Secrets list', ['key Escape', 'wait 0.4', 'clickax Configuration', 'wait 0.6', 'clickax Secrets', 'wait 2']),
    ('Secret inspector', ['clickax private-values', 'wait 1.5']),
    ('Deployment logs', ['key Escape', 'wait 0.4', 'clickax Deployments', 'wait 2', 'clickax Logs for api-gateway', 'wait 2.5']),
    ('Settings', ['clickax Settings', 'wait 1.2']),
]

out = a.out.resolve()
out.mkdir(parents=True, exist_ok=False)
settings = out / 'settings.json'
settings.write_text(json.dumps(dict(
    version=1, appearance='light', accent='default',
    connections=[dict(name='Native visual review', path=str(a.kubeconfig.resolve()), context='visual-review',
                      namespace='payments', namespaces=['payments'])],
    selectedConnection=0, hideTimestamps=False, reduceMotion=False, unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
run = out / 'run'
NAMED = re.compile(r'(label|title|value)="([^"]+)"')
SIZE = re.compile(r'@-?\d+,-?\d+ (\d+)x(\d+)')


def send(*commands):
    return subprocess.run([str(CAPTURE), 'send', '--out', str(run), *commands],
                          capture_output=True, text=True).stdout


def focus_after_tab():
    text = send('key Tab', 'wait 0.15', 'focus')
    line = next((l for l in text.splitlines() if l.startswith('focus ->')), '')
    return line.split('-> ok', 1)[1].strip() if '-> ok' in line else line


subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)],
               check=True, capture_output=True)
time.sleep(3)
report = ['# Keyboard focus order', '', 'In-process: Tab posted to the key window; the app was not activated.', '']
try:
    send('reopen', 'resize 1280 820', 'wait 1.2', 'clickax Connect Native visual review', 'wait 5', 'makekey')
    for name, steps in SCREENS:
        send(*steps, 'makekey')
        stops, problems = [], []
        for i in range(a.presses):
            stop = focus_after_tab()
            if stops and stop == stops[-1]:
                problems.append(f'focus did not move after stop {i}: `{stop[:100]}`')
                break
            if stop in stops:
                problems.append(f'cycle of {i - stops.index(stop)} stops returns to stop {stops.index(stop) + 1}')
                break
            stops.append(stop)
            if 'AXWindow' not in stop and not NAMED.search(stop):
                problems.append(f'stop {i + 1} has no name: `{stop[:100]}`')
            size = SIZE.search(stop)
            if size and (size.group(1) == '0' or size.group(2) == '0'):
                problems.append(f'stop {i + 1} has no size: `{stop[:100]}`')
        else:
            problems.append(f'no cycle within {a.presses} presses')
        report += [f'## {name}', '', *[f'{n}. {s[:120]}' for n, s in enumerate(stops, 1)], '',
                   '**Problems:** ' + ('none' if not problems else ''), *[f'- {p}' for p in problems], '']
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
    (out / 'ORDER.md').write_text('\n'.join(report) + '\n')
    print('\n'.join(l for l in report if l.startswith('##') or l.startswith('- ') or l.startswith('**')))
