#!/usr/bin/env python3
"""Resident memory of a diagnostic Kithscope copy over repeated navigation.

Drives `Kithscope UI Fixtures.app` (prepare-fixture-app.py) on the loopback
fixture (`visual-fixture.py --shell --forward`) with the in-process capture
library. Each cycle opens a Pod inspector and, from it, a log session, a shell
and a port forward, and ends each (closing the Logs tab, ending the shell,
stopping the forward); opens Helm's install sheet and closes it; visits
Deployments, Services, Secrets, Nodes and Events; and returns to Overview.
`--only PART` repeats one of those parts alone.
After each cycle it records the app's physical footprint (`footprint`, what
the performance plan budgets), its RSS (`ps`) and the steps that failed.
Memory only: no rendering or timing claims.

  memory-soak.py --app ".../Kithscope UI Fixtures.app" --kubeconfig FIXTURE/selected.kubeconfig \\
                 --out native/artifacts/review/soak --cycles 40
"""
import argparse, json, os, re, subprocess, time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--kubeconfig', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--cycles', type=int, default=30)
p.add_argument('--only', choices=['logs', 'shell', 'forward', 'helm', 'kinds'],
               help='repeat one part of the cycle, to find which one keeps memory')
a = p.parse_args()
a.out.mkdir(parents=True, exist_ok=True)
settings = a.out / 'settings.json'
settings.write_text(json.dumps(dict(version=1, appearance='light', accent='default', connections=[dict(
    name='Native visual review', path=str(a.kubeconfig.resolve()), context='visual-review',
    namespace='payments', namespaces=['payments'])], selectedConnection=0, hideTimestamps=False,
    reduceMotion=False, unwrappedLogs=False)))
os.chmod(settings, 0o600)

def send(*steps):
    subprocess.run([str(CAPTURE), 'send', '--out', str(a.out), *steps], check=False,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

def failures():
    """Steps the capture library could not do so far (its `results` lines)."""
    path = a.out / 'results'
    return [l for l in path.read_text().splitlines() if l.split()[1:2] != ['ok']] if path.exists() else []

def app_rows():
    out = subprocess.run(['ps', '-axo', 'pid=,rss=,command='], capture_output=True, text=True).stdout
    rows = [l.split(None, 2) for l in out.splitlines()]
    # The executable itself, not a command line that names its path.
    return [r for r in rows if len(r) == 3 and r[2].endswith('Kithscope UI Fixtures.app/Contents/MacOS/kithscope-native')]

def rss_kib():
    return max((int(r[1]) for r in app_rows()), default=0)

def footprint_mib():
    rows = app_rows()
    if len(rows) != 1:
        return None
    out = subprocess.run(['footprint', '-p', rows[0][0]], capture_output=True, text=True).stdout
    match = re.search(r'Footprint: ([0-9.]+) (KB|MB|GB)', out)
    return match and round(float(match[1]) * {'KB': 1 / 1024, 'MB': 1, 'GB': 1024}[match[2]], 1)

subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(a.out)],
               check=True, stdout=subprocess.DEVNULL)
time.sleep(4)
send('reopen', 'resize 1280 820', 'wait 3', 'clickax Connect Native visual review', 'wait 6')
# Helm asks once; the approval is remembered for the run.
# Helm releases is reachable while the sidebar's groups are collapsed;
# each cycle expands them for their kinds and collapses them again.
helm = ['clickax Helm releases', 'wait 1.5']
send(*helm, 'clickax Use Helm', 'wait 3', 'clickax Overview', 'wait 1')
def group(name, *kinds):
    return [f'clickax {name}', 'wait 0.4', *[s for k in kinds for s in (f'clickax {k}', 'wait 1')], f'clickax {name}', 'wait 0.4']
POD = 'api-gateway-6f9c7b-x2h8n'
inspect = ['clickax Pods', 'wait 1', f'clickax {POD}', 'wait 1.5']
PARTS = dict(
    logs=[*inspect, 'clickax Current logs for container api-gateway', 'wait 1.5', f'clickax Close Logs · {POD}', 'wait 0.8'],
    shell=[*inspect, 'clickax Shell for container api-gateway', 'wait 2', f'clickax Close Shell · {POD}', 'wait 0.6',
           'clickax End session', 'wait 0.8'],
    # The container's ports sit below the inspector's fold.
    forward=[*inspect, 'scroll 1040 500 -60 8 16', 'wait 0.6', 'clickax Forward port http', 'wait 2',
             'clickax Stop forwarding port http', 'wait 1', 'key Escape'],
    helm=[*helm, 'ax helm', 'clickax Install chart', 'wait 1', 'clickax Cancel install', 'wait 0.6'],
    kinds=['clickax Deployments', 'wait 1', *group('Cluster', 'Nodes', 'Events'), *group('Networking', 'Services'),
           *group('Configuration', 'Secrets'), 'clickax Overview', 'wait 1'],
)
CYCLE = PARTS[a.only] if a.only else [step for part in PARTS.values() for step in part]
before = len(failures())
samples = []
try:
    for cycle in range(a.cycles + 1):
        if cycle:
            send(*CYCLE)
        time.sleep(1)
        samples.append(dict(cycle=cycle, footprint_mib=footprint_mib(), rss_kib=rss_kib(), failed=len(failures()) - before, at=round(time.time(), 1)))
        print(json.dumps(samples[-1]), flush=True)
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(a.out)], check=False,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
(a.out / 'rss.json').write_text(json.dumps(samples, indent=1))
first, warm, last = samples[0]['rss_kib'], samples[min(5, len(samples) - 1)]['rss_kib'], samples[-1]['rss_kib']
fp = [s['footprint_mib'] for s in samples]
print(json.dumps(dict(footprint_start_mib=fp[0], footprint_after_5_mib=fp[min(5, len(fp) - 1)], footprint_end_mib=fp[-1],
                      footprint_max_mib=max((f for f in fp if f is not None), default=None), start_mib=round(first / 1024, 1), after_5_mib=round(warm / 1024, 1),
                      end_mib=round(last / 1024, 1), growth_after_warmup_mib=round((last - warm) / 1024, 1),
                      cycles=a.cycles, failed_steps=samples[-1]['failed'], first_failures=failures()[before:before + 5])))
