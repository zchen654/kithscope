#!/usr/bin/env python3
"""Records the work-tab strip of a diagnostic Kithscope package while tabs switch.

Opens Pods, Deployments and Nodes as work tabs on the explicit loopback fixture,
then records the app's window on screen (`screencapture -v`, real compositor
output) while the route selects tabs. Writes `motion.mov` and, per switch, a
contact sheet of the strip at 60 frames a second (`switch-N.png`, top to
bottom). Brings no app forward; the window must be visible on screen. The
user's kubeconfig and settings are never read.

  tab-motion.py --app APP --kubeconfig FIXTURE/selected.kubeconfig --out DIR [--appearance dark]
"""
import argparse
import json
from pathlib import Path
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--kubeconfig', type=Path, required=True)
p.add_argument('--out', type=Path, required=True)
p.add_argument('--appearance', choices=['light', 'dark'], default='dark')
p.add_argument('--reduce-motion', action='store_true')
a = p.parse_args()
out = a.out.resolve()
out.mkdir(parents=True, exist_ok=False)
settings = out / 'settings.json'
settings.write_text(json.dumps(dict(
    version=1, appearance=a.appearance, accent='default',
    connections=[dict(name='Native visual review', path=str(a.kubeconfig.resolve()), context='visual-review',
                      namespace='payments', namespaces=['payments'])],
    selectedConnection=0, hideTimestamps=False, reduceMotion=a.reduce_motion, unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
run = out / 'run'
# Each switch: the tab pressed, then how long its motion is recorded.
SWITCHES = ['Work tab Nodes', 'Work tab Pods', 'Work tab Deployments', 'Work tab Nodes']
HOLD = 0.9


def send(*commands):
    return subprocess.run([str(CAPTURE), 'send', '--out', str(run), *commands], capture_output=True, text=True).stdout


def window_bounds():
    # The launched copy's own shown window, by its process (never the app name).
    binary = str((a.app / 'Contents/MacOS/kithscope-native').resolve())
    pids = subprocess.run(['pgrep', '-f', binary], capture_output=True, text=True).stdout.split()
    if not pids:
        raise SystemExit('the launched app is not running')
    script = ('ObjC.import("CoreGraphics");const l=ObjC.castRefToObject($.CGWindowListCopyWindowInfo('
              '$.kCGWindowListOptionOnScreenOnly,0));const pids=[' + ','.join(pids) + '];let b="";'
              'for(let i=0;i<l.count;i++){const o=ObjC.deepUnwrap(l.objectAtIndex(i));'
              'if(pids.includes(o.kCGWindowOwnerPID)&&o.kCGWindowLayer===0){const r=o.kCGWindowBounds;'
              'b=[r.X,r.Y,r.Width,r.Height].map(Math.round).join(",");}}b')
    bounds = subprocess.run(['osascript', '-l', 'JavaScript', '-e', script], capture_output=True, text=True,
                            check=True).stdout.strip()
    if not bounds:
        raise SystemExit('the window is not on screen')
    return [int(v) for v in bounds.split(',')]


subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)], check=True)
time.sleep(3)
log = []
try:
    log.append(send('reopen', 'resize 1440 900', 'wait 1.2', 'clickax Connect Native visual review', 'wait 3',
                    'clickax Pods', 'wait 2', 'clickax Deployments', 'wait 2', 'clickax Cluster', 'wait 0.6',
                    'clickax Nodes', 'wait 2'))
    x, y, w, h = window_bounds()
    seconds = int(1 + len(SWITCHES) * (HOLD + 0.4)) + 1
    # The strip: the top band of the window, right of the sidebar.
    recorder = subprocess.Popen(['screencapture', '-x', '-v', '-V', str(seconds), '-R', f'{x},{y},{w},{h}',
                                 str(out / 'motion.mov')], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    started = time.monotonic()
    marks = []
    for label in SWITCHES:
        marks.append(time.monotonic() - started + 1)
        log.append(send(f'clickax {label}', f'wait {HOLD}'))
    recorder.wait(timeout=seconds + 20)
    (out / 'marks.json').write_text(json.dumps(dict(switches=SWITCHES, seconds=marks, window=[x, y, w, h])) + '\n')
    for i, at in enumerate(marks, 1):
        # 24 frames (400 ms) from just before each press, the strip only.
        subprocess.run(['ffmpeg', '-loglevel', 'error', '-y', '-ss', f'{max(at - 0.05, 0):.3f}', '-i',
                        str(out / 'motion.mov'), '-vf',
                        'fps=60,crop=iw*0.8:ih*0.07:iw*0.2:0,tile=1x24', '-frames:v', '1',
                        str(out / f'switch-{i}.png')], check=True)
        print(f'switch-{i}', SWITCHES[i - 1], flush=True)
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
    (out / 'driver.log').write_text(''.join(log))
