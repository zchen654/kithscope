#!/usr/bin/env python3
"""Navigation while four busy log streams arrive, in a diagnostic Kithscope copy.

Starts a fresh loopback fixture (visual-fixture.py's TLS API) with one Pod of
four containers whose logs arrive at about 1,000 lines a second each, opens
their combined logs, then clicks sidebar kinds with `axburst` (in-process
samples every ~8 ms of the page title) and reports the milliseconds from each
click until the title area changes. Runs once quiet and once busy.

In-process timing of the app's own drawing: not compositor presentation, not
frame timing. Never activates the app.

  busy-navigation.py --app ".../Kithscope UI Fixtures.app" --out native/artifacts/review/busy-nav
"""
import argparse, json, os, shutil, statistics, subprocess, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
FIXTURE = ROOT / 'native/tools/visual-review/visual-fixture.py'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--rounds', type=int, default=4)
a = p.parse_args()
KINDS = ['Deployments', 'Pods', 'Services', 'Secrets', 'Nodes', 'Events']

def run(busy: bool):
    out = (a.out / ('busy' if busy else 'quiet')).resolve()
    state = (ROOT / 'native/artifacts/review' / f'busy-nav-fixture-{"busy" if busy else "quiet"}')
    shutil.rmtree(state, ignore_errors=True); shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    fixture = subprocess.Popen(['python3', str(FIXTURE), '--output', str(state), '--seconds', '900'],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.time() + 30
        while not (state / 'selected.kubeconfig').exists():
            assert time.time() < deadline, 'fixture did not start'
            time.sleep(0.2)
        ready = lambda n: dict(name=n, ready=True, restartCount=0, state=dict(running={}))
        controls = {'legacy-lists.json': True, 'legacy-object.json': dict(apiVersion='v1', kind='Pod',
            metadata=dict(name='owned-legacy-resource', namespace='test', uid='owned-legacy-Pod', resourceVersion='legacy-rv'),
            spec=dict(containers=[dict(name=f'c{i}', image='f') for i in range(1, 5)]),
            status=dict(phase='Running', containerStatuses=[ready(f'c{i}') for i in range(1, 5)]))}
        if busy:
            controls['busy-logs'] = 900
        for name, value in controls.items():
            (state / name).write_text(json.dumps(value))
        settings = out / 'settings.json'
        settings.write_text(json.dumps(dict(version=1, appearance='light', accent='default', connections=[dict(
            name='Busy logs', path=str((state / 'selected.kubeconfig').resolve()), context='visual-review',
            namespace='test', namespaces=['test'])], selectedConnection=0, hideTimestamps=False,
            reduceMotion=False, unwrappedLogs=False)))
        os.chmod(settings, 0o600)
        send = lambda *steps: subprocess.run([str(CAPTURE), 'send', '--out', str(out), *steps],
                                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(out)],
                       check=True, stdout=subprocess.DEVNULL)
        time.sleep(4)
        send('reopen', 'resize 1280 820', 'wait 3', 'clickax Connect Busy logs', 'wait 6',
             'clickax Pods', 'wait 2', 'clickax owned-legacy-resource', 'wait 2',
             'clickax Current logs for container c1', 'wait 2', 'clickax Select containers to aggregate', 'wait 1',
             'clickax Aggregate container c2', 'clickax Aggregate container c3', 'clickax Aggregate container c4',
             'clickax Show combined logs', 'wait 4', 'clickax Networking', 'wait 0.5',
             'clickax Configuration', 'wait 0.5', 'clickax Cluster', 'wait 0.5', 'shot start', 'ax start')
        before = len((out / 'results').read_text().splitlines())
        for _ in range(a.rounds):
            for kind in KINDS:
                send(f'axburst {kind}|250 52 360 34 120', 'wait 0.6')
        send('shot end')
        lines = (out / 'results').read_text().splitlines()[before:]
        # Each click's baseline is the previous burst's settled last sample
        # (the page shown before the click); the first burst has none.
        changes, failed, unchanged, previous = [], 0, 0, None
        for line in lines:
            parts = line.split()
            if len(parts) < 4 or parts[1] != 'ok' or ':' not in parts[-1]:
                failed += ' error ' in line
                continue
            samples = [(int(t), v) for t, v in (s.split(':') for s in parts[3:])]
            if previous is not None:
                changed = next((t for t, v in samples if v != previous), None)
                if changed is None:
                    unchanged += 1
                else:
                    changes.append(changed)
            previous = samples[-1][1]
        return dict(busy=busy, clicks=len(changes) + unchanged, failed=failed, unchanged=unchanged,
                    median_ms=statistics.median(changes) if changes else None,
                    p90_ms=sorted(changes)[int(len(changes) * 0.9) - 1] if changes else None,
                    max_ms=max(changes) if changes else None)
    finally:
        # BUSY_HOLD keeps the busy app and fixture running for profiling;
        # stop them with `capture stop --out <out>` and by ending the fixture.
        if not (os.environ.get('BUSY_HOLD') and busy):
            subprocess.run([str(CAPTURE), 'stop', '--out', str(out)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            fixture.terminate()
            shutil.rmtree(state, ignore_errors=True)

for busy in ([True] if os.environ.get('BUSY_ONLY') else (False, True)):
    print(json.dumps(run(busy)), flush=True)
