#!/usr/bin/env python3
"""Sweep a diagnostic copy of the packaged app for visible defects.

Drives `Kithscope UI Fixtures.app` (made by prepare-fixture-app.py) on the
loopback fixture (visual-fixture.py) with the in-process capture library
(native/tools/packaged-capture): every sidebar kind twice, the overlays, the
inspector and Settings, each step pictured. Clicks that can blink are
sampled every ~8 ms (`axburst`) and a sample run that settles, changes, then
changes again within a short time is reported as a flash. The window is
never activated and never made full screen.

  sweep.py --app ".../Kithscope UI Fixtures.app" --kubeconfig .../selected.kubeconfig \\
           --out native/artifacts/review/sweep --appearance light [--width 1280 --height 820]

Writes run/NAME.png and run/NAME.ax.txt (for ax-audit.py) per step, bursts.txt (raw samples) and SUMMARY.md (the
flagged flashes and failed steps) under --out. Pictures are in process:
no glass, window materials or other windows (tooltips, menus' own windows).
"""
import argparse
import json
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--kubeconfig', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--appearance', choices=['light', 'dark'], required=True)
p.add_argument('--width', type=int, default=1280)
p.add_argument('--height', type=int, default=820)
p.add_argument('--samples', type=int, default=90)
a = p.parse_args()

GROUPS = {
    'Cluster': ['Nodes', 'Namespaces', 'Events', 'Priority classes', 'Runtime classes', 'API services',
                'Certificate signing requests'],
    'Workloads': ['Pods', 'Deployments', 'ReplicaSets', 'StatefulSets', 'DaemonSets', 'Jobs', 'CronJobs'],
    'Networking': ['Services', 'Ingresses', 'EndpointSlices', 'Endpoints', 'NetworkPolicies', 'Ingress classes'],
    'Configuration': ['ConfigMaps', 'Secrets', 'Horizontal Pod autoscalers', 'Pod disruption budgets',
                      'Resource quotas', 'Limit ranges'],
    'Storage': ['PersistentVolumeClaims', 'PersistentVolumes', 'StorageClasses', 'Volume Attachments',
                'CSI drivers', 'CSI nodes'],
    'Access control': ['ServiceAccounts', 'Roles', 'RoleBindings', 'ClusterRoles', 'ClusterRoleBindings'],
}
# Groups open at launch (clicking their header would close them).
OPEN = {'Workloads'}
# The list header (title and its count badge), in window points.
HEADER = '250 52 360 34'
# A clicked sidebar row's trailing count, from the click point.
ROW_COUNT = '@70 -9 34 18'

out = a.out.resolve()
out.mkdir(parents=True, exist_ok=False)
settings = out / 'settings.json'
settings.write_text(json.dumps(dict(
    version=1, appearance=a.appearance, accent='default',
    connections=[dict(name='Native visual review', path=str(a.kubeconfig.resolve()), context='visual-review',
                      namespace='payments', namespaces=['payments'])],
    selectedConnection=0, hideTimestamps=False, reduceMotion=False, unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
run = out / 'run'
log = []
bursts = []
failures = []


def send(*commands, timeout=None):
    # Every picture comes with the accessibility tree VoiceOver gets.
    commands = [c for cmd in commands for c in ([cmd, 'ax ' + cmd.split(' ', 1)[1]] if cmd.startswith('shot ') else [cmd])]
    args = [str(CAPTURE), 'send', '--out', str(run), *commands]
    result = subprocess.run(args, capture_output=True, text=True)
    text = result.stdout + result.stderr
    log.append(text)
    for line in text.splitlines():
        if ' -> error' in line or 'no result' in line:
            failures.append(line.strip())
    return text


def plateaus(samples, tolerance=0.0015):
    """Runs of at least two samples within `tolerance`: (start ms, end ms, value)."""
    runs = []
    for ms, v in samples:
        if runs and abs(runs[-1][2] - v) <= tolerance:
            runs[-1][1] = ms
            runs[-1][3] += 1
        else:
            runs.append([ms, ms, v, 1])
    return [(s, e, v) for s, e, v, n in runs if n >= 2]


def flash(samples):
    """A settled value that gives way to another and then a third (or back)
    within 700 ms: a placeholder or a blink. Fades are not plateaus."""
    runs = plateaus(samples)
    found = []
    for (s0, e0, v0), (s1, e1, v1), (s2, e2, v2) in zip(runs, runs[1:], runs[2:]):
        # A fade settles one way (monotonic); a flash turns back or returns.
        turns = (v1 - v0) * (v2 - v1) < 0 or abs(v2 - v0) <= 0.003
        if abs(v1 - v0) > 0.003 and abs(v2 - v1) > 0.003 and e1 - s1 < 700 and turns:
            found.append(f'{v0:.4f} until {e0} ms → {v1:.4f} {s1}–{e1} ms → {v2:.4f} from {s2} ms')
    return found


def burst(name, label, rect, count=None):
    text = send(f'axburst {label}|{rect} {count or a.samples}')
    line = next((l for l in text.splitlines() if l.startswith('axburst')), '')
    detail = line.split('-> ok', 1)[1].strip() if '-> ok' in line else ''
    samples = []
    for word in detail.split()[1:]:
        ms, _, v = word.partition(':')
        try:
            samples.append((int(ms), float(v)))
        except ValueError:
            pass
    bursts.append((name, label, rect, detail))
    return flash(samples)


subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)],
               check=True, capture_output=True)
time.sleep(3)
flagged = []
try:
    send('reopen', f'resize {a.width} {a.height}', 'wait 1.2')
    send('clickax Connect Native visual review', 'wait 5', 'shot 00-overview')
    # Every kind's first visit: the header must go from the last kind to this
    # one without an intermediate state.
    index = 0
    for group, kinds in GROUPS.items():
        if group not in OPEN:
            send(f'clickax {group}', 'wait 0.6')
        for kind in kinds:
            index += 1
            name = f'{index:02d}-{kind.lower().replace(" ", "-")}'
            for f in burst(name, kind, HEADER):
                flagged.append((name, 'header on first visit', f))
            send('wait 0.8', f'shot {name}')
        if group not in OPEN:
            send(f'clickax {group}', 'wait 0.4')
    # Revisits: the clicked row's own count must not blink.
    for group, kinds in GROUPS.items():
        if group not in OPEN:
            send(f'clickax {group}', 'wait 0.6')
        for kind in kinds:
            name = f'revisit-{kind.lower().replace(" ", "-")}'
            for f in burst(name, kind, ROW_COUNT, 60):
                flagged.append((name, 'sidebar count on revisit', f))
        if group not in OPEN:
            send(f'clickax {group}', 'wait 0.4')
    # Overlays and pages.
    send('clickax Overview', 'wait 1.2', 'shot 80-overview-again')
    for f in burst('81-context-menu', 'Native visual review · Live', '14 60 300 140'):
        flagged.append(('81-context-menu', 'context menu opening', f))
    send('wait 0.5', 'shot 81-context-menu', 'key Escape', 'wait 0.4')
    send('clickax Pods', 'wait 2', 'shot 82-pods')
    send('appkey cmd+p', 'wait 0.8', 'shot 84-goto', 'appkey Escape', 'wait 0.4')
    send('clickax Settings', 'wait 1.2', 'shot 85-settings')
    send('clickax Close settings', 'wait 0.8')
    send('clickax Configuration', 'wait 0.6', 'clickax Secrets', 'wait 2')
    send('clickax Resource namespace scope', 'wait 0.6', 'shot 83-namespace-menu', 'key Escape', 'wait 0.4')
    send('clickax private-values', 'wait 1.5', 'shot 86-secret-inspector', 'key Escape', 'wait 0.5')
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
    (out / 'driver.log').write_text(''.join(log))
    (out / 'bursts.txt').write_text(''.join(f'{n}\t{l}\t{r}\t{d}\n' for n, l, r, d in bursts))
    lines = [f'# Sweep: {a.appearance}, {a.width}×{a.height}', '',
             'In-process pictures: no glass, window materials or separate windows.', '']
    lines += ['## Flashes', ''] + ([f'- {n} ({what}): {f}' for n, what, f in flagged] or ['- none'])
    lines += ['', '## Failed steps', ''] + ([f'- {f}' for f in failures] or ['- none'])
    (out / 'SUMMARY.md').write_text('\n'.join(lines) + '\n')
    print((out / 'SUMMARY.md').read_text())
