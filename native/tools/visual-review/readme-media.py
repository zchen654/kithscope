#!/usr/bin/env python3
"""README stills, from a diagnostic Kithscope package on synthetic fixtures.

Drives `Kithscope UI Fixtures.app` (prepare-fixture-app.py) through a short route on
the demo cluster (`large-fixture.py --demo --context prod-us-east`: 10,000 Pods across
500 namespaces) and, for the sign-in sheet, on `sign-in-fixture.py`. Each still is the
app's own window from ScreenCaptureKit (`promo-kit still`, lossless, as the promo
frames it), so the screen can stay in use. Writes the README's stills to `docs/media/`;
`promo.py` makes the motion (the hero loop and the promo). The user's kubeconfig and
settings are never read.

  readme-media.py --app APP --kubeconfig DEMO/selected.kubeconfig --sign-in SIGN-IN-FIXTURE
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
MEDIA = ROOT / 'docs/media'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--kubeconfig', type=Path, required=True, help='large-fixture.py --demo --context prod-us-east')
p.add_argument('--sign-in', type=Path, required=True, help='a sign-in-fixture.py output directory')
a = p.parse_args()
work = Path(tempfile.mkdtemp(prefix='readme-media-', dir=ROOT / 'native/artifacts'))
shots = work / 'shots'
shots.mkdir()
kit = work / 'promo-kit'
subprocess.run(['swiftc', '-O', str(Path(__file__).with_name('promo-kit.swift')), '-o', str(kit)], check=True)
# The demo cluster names its first failing and first healthy Pod (large-fixture.py --demo).
DEMO = json.loads((a.kubeconfig.parent / 'demo.json').read_text())
CRASHING, RUNNING = DEMO['crashing'], DEMO['running']


def settings_for(name, appearance, connection):
    path = work / f'settings-{name}.json'
    path.write_text(json.dumps(dict(version=1, appearance=appearance, accent='default', connections=[connection],
                                    selectedConnection=0, hideTimestamps=False, reduceMotion=False,
                                    unwrappedLogs=False)))
    path.chmod(0o600)
    return path


def window_id(binary):
    pids = subprocess.run(['pgrep', '-f', binary], capture_output=True, text=True).stdout.split()
    script = ('ObjC.import("CoreGraphics");const l=ObjC.castRefToObject($.CGWindowListCopyWindowInfo('
              '$.kCGWindowListOptionOnScreenOnly,0));const pids=[' + ','.join(pids) + '];let id=0;'
              'for(let i=0;i<l.count;i++){const o=ObjC.deepUnwrap(l.objectAtIndex(i));'
              'if(pids.includes(o.kCGWindowOwnerPID)&&o.kCGWindowLayer===0)id=o.kCGWindowNumber;}id')
    return subprocess.run(['osascript', '-l', 'JavaScript', '-e', script], capture_output=True, text=True,
                          check=True).stdout.strip()


def session(settings, connect, route, size=(1600, 1000)):
    """Launches the app with `settings`, connects with `connect`, runs `route`
    [(name or None, commands)] and takes a still after each named step."""
    run = work / f'run-{settings.stem}'
    binary = str((a.app / 'Contents/MacOS/kithscope-native').resolve())
    subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)],
                   check=True, capture_output=True)
    time.sleep(3)
    send = lambda *c: subprocess.run([str(CAPTURE), 'send', '--out', str(run), *c], capture_output=True,
                                     text=True).stdout
    try:
        log = send('reopen', f'resize {size[0]} {size[1]}', 'wait 2')
        # The first connection can land before the fixture answers: retry until it shows.
        for _ in range(4):
            log += send(*connect)
            if ' ok ' in send('clickax Pods'):
                break
        else:
            raise SystemExit(f'{settings.stem}: never connected')
        for name, commands in route:
            log += send(*commands)
            if name:
                subprocess.run([str(kit), 'still', window_id(binary), str(shots / f'{name}.png')], check=True)
                print(name, flush=True)
        (work / f'{settings.stem}.log').write_text(log)
        if ' error ' in log:
            raise SystemExit(f'route steps failed; see {work}/{settings.stem}.log')
    finally:
        subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)


demo = dict(name='Production', path=str(a.kubeconfig.resolve()), context='prod-us-east', namespace='',
            namespaces=[])
connect = ['clickax Connect Production', 'wait 6']
churn = a.kubeconfig.parent / 'churn'
churn.unlink(missing_ok=True)  # the demo cluster holds still for stills
try:
    session(settings_for('dark', 'dark', demo), connect, [
        ('overview-dark', ['clickax Overview', 'wait 3']),
        (None, ['clickax Pods', 'wait 2', 'clickax Needs attention', 'wait 1.5']),
        ('inspector', [f'clickax {CRASHING}', 'wait 2']),
        ('resource-page', ['clickax Open resource in tab', 'wait 2.5']),
        (None, ['key cmd+w', 'wait 0.8', 'clickax All', 'wait 1.2', f'clickax {RUNNING}', 'wait 5',
                f'clickax Current logs for container {DEMO["running_container"]}', 'wait 5']),
        ('logs', ['clickax Expand or collapse logs', 'wait 2.5']),
    ])
    session(settings_for('light', 'light', demo), connect, [('overview-light', ['clickax Overview', 'wait 3'])])
finally:
    churn.touch()
sign_in = json.loads((a.sign_in / 'settings.json').read_text())
sign_in['appearance'] = 'dark'
sign_in_settings = work / 'settings-sign-in.json'
sign_in_settings.write_text(json.dumps(sign_in))
sign_in_settings.chmod(0o600)
session(sign_in_settings, ['clickax Connect EKS payments', 'wait 2', 'clickax Allow credential plugin and connect',
                           'wait 4'], [
    (None, ['clickax Sign in with AWS', 'wait 1.5']),
    ('sign-in', ['clickax Run sign-in command', 'wait 2']),
], size=(1440, 900))
# The sign-in sheet with a margin of the dimmed window around it.
subprocess.run(['magick', str(shots / 'sign-in.png'), '-gravity', 'center', '-crop', '1560x1100+0-40', '+repage',
                str(shots / 'sign-in.png')], check=True)

# README stills: 1600 pixels wide at most, transparent corners kept.
MEDIA.mkdir(parents=True, exist_ok=True)
STILLS = ['overview-dark', 'overview-light', 'inspector', 'logs', 'resource-page', 'sign-in']
for name in STILLS:
    subprocess.run(['magick', str(shots / f'{name}.png'), '-resize', '1600x>', '-strip',
                    '-define', 'png:compression-level=9', str(MEDIA / f'{name}.png')], check=True)
for name in STILLS:
    path = MEDIA / f'{name}.png'
    print(path.relative_to(ROOT), f'{path.stat().st_size / 1e6:.1f} MB')
shutil.rmtree(work)
