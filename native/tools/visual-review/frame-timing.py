#!/usr/bin/env python3
"""Hitches, hangs and main-thread work of a diagnostic Kithscope package on the
Large fixture, as Instruments measures them.

Launches the copy (packaged-capture), connects it to `large-fixture.py`'s
kubeconfig through Settings › Connections on all namespaces, opens Pods and
brings the window to the front: macOS does not draw a covered window, so this
takes the screen and focus for the run. Each scenario is recorded with the
Time Profiler template plus the Hangs and Hitches instruments, attached to the
app. (The Animation Hitches template adds Metal and display tracing whose own
overhead stalled the app by up to 0.8 s; it is not used.)

    frame-timing.py --app ".../Kithscope UI Fixtures.app" --kubeconfig .../large/selected.kubeconfig --out native/artifacts/perf/run

`--attach DIR` measures busy logs instead: the copy `busy-navigation.py` left
running with BUSY_HOLD=1 BUSY_ONLY=1 (DIR is its `busy` output; four streams
in one combined reader). Sidebar kinds twice, then scrolling the reader.

Writes per scenario a trace and its exported tables, `summary.json` and a
`SUMMARY.md`: the app's hitches (frames presented late, and by how much), its
potential hangs, and the main thread's longest stretch of continuous work
(1 ms samples). These are Instruments' numbers, not in-process estimates."""
import argparse
import json
import signal
from pathlib import Path
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

root = Path(__file__).resolve().parents[3]
CAPTURE = root/'native/tools/packaged-capture/capture'
parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument('--app', type=Path)
parser.add_argument('--kubeconfig', type=Path)
parser.add_argument('--attach', type=Path, help="busy-navigation.py's held `busy` output directory")
parser.add_argument('--out', type=Path, required=True)
parser.add_argument('--width', type=int, default=1280)
parser.add_argument('--height', type=int, default=800)
a = parser.parse_args()
out = a.out.resolve()
if not out.is_relative_to(root/'native/artifacts') or out.exists():
    parser.error('Use a fresh directory under native/artifacts.')
if not a.attach and not (a.app and a.kubeconfig):
    parser.error('Give --app and --kubeconfig, or --attach.')
out.mkdir(parents=True)
run = a.attach.resolve() if a.attach else out/'run'
settings = out/'settings.json'
settings.write_text(json.dumps(dict(version=1, appearance='light', accent='emerald', hideTimestamps=False, reduceMotion=False,
                                    unwrappedLogs=False, selectedConnection=0,
                                    connections=[dict(name='Large', path=str((a.kubeconfig or Path('.')).resolve()), context='large', namespace='', namespaces=[])]),
                               indent=2)+'\n')
settings.chmod(0o600)

# A list row's centre and the list's middle, in window points at 1280×800.
LIST = (700, 420)
SCENARIOS = [
    ('scroll-1', 14, [['scroll', *map(str, LIST), '-24', '240', '16'], ['scroll', *map(str, LIST), '24', '240', '16']]),
    ('scroll-2', 14, [['scroll', *map(str, LIST), '-60', '120', '16'], ['scroll', *map(str, LIST), '60', '120', '16']]),
    ('scroll-3', 14, [['scroll', *map(str, LIST), '-24', '240', '16'], ['scroll', *map(str, LIST), '24', '240', '16']]),
    ('idle-updates', 10, [['wait', '8']]),
    ('navigation', 24, [step for _ in range(4) for step in (
        ['clickax', 'Deployments'], ['wait', '1.2'], ['clickax', 'Overview'], ['wait', '1.2'],
        ['clickax', 'Workloads'], ['wait', '0.3'], ['clickax', 'Pods'], ['wait', '1.2'],
        ['click', *map(str, LIST)], ['wait', '1'], ['key', 'Escape'], ['wait', '0.6'])]),
    ('search', 14, [['clickax', 'Search pods'], ['wait', '0.5'], ['type', 'checkout'], ['wait', '1.5'],
                    ['key', 'cmd+a'], ['type', 'team-0042'], ['wait', '1.5'], ['key', 'cmd+a'], ['key', 'Escape'], ['wait', '2']]),
]
KINDS = ['Deployments', 'Pods', 'Services', 'Secrets', 'Nodes', 'Events']
BUSY = [('busy-logs', 24, [['clickax', kind] for _ in range(2) for kind in KINDS] + [['scroll', '700', '650', '30', '60', '16']])]


def send(*commands):
    return subprocess.run([str(CAPTURE), 'send', '--out', str(run), *commands], capture_output=True, text=True).stdout


def rows(path):
    """An exported xctrace table's rows; values repeat by reference (`ref`)
    to an element, possibly nested, that carries the `id`."""
    tree = ET.parse(path).getroot()
    ids = {el.attrib['id']: el for el in tree.iter() if 'id' in el.attrib}
    cols = [c.findtext('mnemonic') for c in tree.iter('col')]
    for row in tree.iter('row'):
        yield dict(zip(cols, [ids[el.attrib['ref']] if 'ref' in el.attrib else el for el in row]))


def export(trace, schema):
    target = trace.with_suffix('.'+schema+'.xml')
    with open(target, 'w') as f:
        subprocess.run(['xcrun', 'xctrace', 'export', '--input', str(trace), '--xpath',
                        f'/trace-toc/run[@number="1"]/data/table[@schema="{schema}"]'], stdout=f, stderr=subprocess.DEVNULL)
    return target


def quantile(values, q):
    return values[min(len(values)-1, int(len(values)*q))] if values else None


def main_thread(trace):
    times = sorted(int(r['time'].text)/1e6 for r in rows(export(trace, 'time-profile'))
                   if r.get('thread') is not None and 'Main Thread' in (r['thread'].attrib.get('fmt') or ''))
    longest, start = 0.0, 0
    for i in range(1, len(times)+1):
        if i == len(times) or times[i]-times[i-1] > 1.5:
            longest = max(longest, times[i-1]-times[start]+1)
            start = i
    return len(times), longest


def measure(trace, pid):
    mine = lambda r: f'({pid})' in (r['process'].attrib.get('fmt', '') if r.get('process') is not None else '')
    hitches = sorted(int(r['duration'].text)/1e6 for r in rows(export(trace, 'hitches')) if mine(r))
    hangs = sorted(int(r['duration'].text)/1e6 for r in rows(export(trace, 'potential-hangs')) if mine(r))
    # The app's own frame updates: none means the display tracing did not
    # see the app (covered window, or a stuck recorder), not a clean run.
    updates = sum(1 for r in rows(export(trace, 'hitches-updates')) if mine(r))
    samples, longest = main_thread(trace)
    if not updates:
        return dict(error='no frame updates of the app recorded')
    return dict(updates=updates, hitches=len(hitches), hitch_ms=round(sum(hitches), 1), worst_hitch_ms=round(hitches[-1], 1) if hitches else 0,
                hangs=len(hangs), worst_hang_ms=round(hangs[-1]) if hangs else 0,
                main_samples=samples, longest_main_ms=round(longest))


if a.attach:
    pid = json.loads((run/'process.json').read_text())['pid']
else:
    launch = json.loads(subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)],
                                       capture_output=True, text=True, check=True).stdout.strip().splitlines()[-1])
    pid = launch['pid']
results = {}
try:
    if a.attach:
        send('activate', 'wait 2')
    else:
        time.sleep(3)
        send('reopen', f'resize {a.width} {a.height}', 'wait 1.5', 'clickax Settings', 'wait 1.5', 'clickax Settings Connections', 'wait 1.5',
             'clickax Connect Large', 'wait 15', 'clickax Browse Pods', 'wait 8', 'activate', 'wait 3', 'shot ready')
    for name, seconds, steps in (BUSY if a.attach else SCENARIOS):
        # xctrace occasionally never finishes a recording: stop it and
        # record the scenario once more.
        for attempt in range(2):
            trace = out/f'{name}{"-retry" if attempt else ""}.trace'
            recorder = subprocess.Popen(['xcrun', 'xctrace', 'record', '--template', 'Time Profiler', '--instrument', 'Hangs',
                                         '--instrument', 'Hitches', '--attach', str(pid),
                                         '--time-limit', f'{seconds}s', '--output', str(trace), '--no-prompt'],
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            time.sleep(2.5)
            for step in steps:
                send(' '.join(step))
            try:
                recorder.wait(timeout=seconds+60)
                break
            except subprocess.TimeoutExpired:
                recorder.send_signal(signal.SIGINT)
                try:
                    recorder.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    recorder.kill()
                print(name, 'recording did not finish; retrying' if not attempt else 'recording did not finish', flush=True)
        else:
            results[name] = dict(error='xctrace did not finish')
            continue
        results[name] = measure(trace, pid)
        print(name, json.dumps(results[name]), flush=True)
        if not a.attach:
            send('clickax Workloads', 'wait 0.3', 'clickax Pods', 'wait 1')
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
    hardware = subprocess.run(['sysctl', '-n', 'hw.model', 'machdep.cpu.brand_string'], capture_output=True, text=True).stdout.split('\n')
    power = subprocess.run(['pmset', '-g', 'batt'], capture_output=True, text=True).stdout.splitlines()[:1]
    meta = dict(model=hardware[0], cpu=hardware[1] if len(hardware) > 1 else '', macos=subprocess.run(['sw_vers', '-productVersion'], capture_output=True, text=True).stdout.strip(),
                power=power, window=f'{a.width}x{a.height}', pid=pid)
    (out/'summary.json').write_text(json.dumps(dict(meta=meta, scenarios=results), indent=2)+'\n')
    lines = ['# Frame timing', '', f"{meta['model']} · {meta['cpu']} · macOS {meta['macos']} · {meta['window']} · {' '.join(power)}", '',
             '| Scenario | Frame updates | Hitches | Late in all | Worst hitch | Hangs | Worst hang | Main-thread samples | Longest main-thread work |',
             '|---|---|---|---|---|---|---|---|---|']
    for name, r in results.items():
        if 'error' in r:
            lines.append(f"| {name} | {r['error']} ||||||||")
            continue
        lines.append(f"| {name} | {r['updates']} | {r['hitches']} | {r['hitch_ms']} ms | {r['worst_hitch_ms']} ms | {r['hangs']} | {r['worst_hang_ms']} ms | {r['main_samples']} | {r['longest_main_ms']} ms |")
    (out/'SUMMARY.md').write_text('\n'.join(lines)+'\n')
    print('\n'.join(lines))
