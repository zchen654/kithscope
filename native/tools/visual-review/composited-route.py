#!/usr/bin/env python3
"""Composited captures of a diagnostic Kithscope package against the explicit loopback fixture.

Steps cover Overview, Pods (including the All / Needs attention switch), the
Pod inspector, logs, row menu, resource page, Deployments, Secrets and Settings.

The in-process capture (`packaged-capture` `shot`) cannot draw system glass or
window materials, so each step is also captured with `screencapture -l` on the
app's own window (real compositor output, window shadow omitted). Input is still
posted in process. A synthetic settings file is written per run; the user's
kubeconfig and settings are never read, and nothing is applied.

  composited-route.py --app APP --kubeconfig FIXTURE/selected.kubeconfig --out DIR --appearance light|dark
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
p.add_argument('--appearance', choices=['light', 'dark'], required=True)
p.add_argument('--theme', default='default')
p.add_argument('--width', type=int, default=1440)
p.add_argument('--height', type=int, default=900)
p.add_argument('--route', choices=['workspace', 'features'], default='workspace',
               help='workspace: the daily route; features: Go to, New resource, Helm and Open Terminal')
p.add_argument('--in-process', action='store_true',
               help='picture each step in process (no glass or window material) when the window is not on screen')
a = p.parse_args()
out = a.out.resolve()
out.mkdir(parents=True, exist_ok=False)
settings = out / 'settings.json'
# Workspace Pods and Deployments are in payments, the fixture Secret is in test.
namespace = 'payments' if a.route == 'features' else ''
settings.write_text(json.dumps(dict(
    version=1, appearance=a.appearance, accent=a.theme,
    connections=[dict(name='Native visual review', path=str(a.kubeconfig.resolve()), context='visual-review',
                      namespace=namespace, namespaces=[namespace] if namespace else [])],
    selectedConnection=0, hideTimestamps=False, reduceMotion=False, unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
run = out / 'run'

ROUTE = [
    ('01-overview', ['clickax Connect Native visual review', 'wait 3']),
    ('01b-connection-picker', ['clickax Native visual review', 'wait 0.8']),
    # Popups live in separate AppKit panels. Route Escape via the app's key monitor.
    ('02-pods', ['appkey Escape', 'wait 0.3', 'clickax Pods', 'wait 2.5']),
    ('02b-needs-attention', ['clickax Needs attention', 'wait 1.5']),
    ('02c-all', ['clickax All', 'wait 1.5']),
    ('03-pod-inspector', ['clickax checkout-api-7d8f5c-9fpx3', 'wait 1.6']),
    # At 720 pt the inspector's container actions sit below the visible area.
    ('04-log-dock', ['clickax Close', 'wait 0.5', 'clickax Logs for checkout-api-7d8f5c-9fpx3', 'wait 2.5']),
    ('04b-row-menu', ['clickax Close logs', 'wait 0.6', 'clickax Actions for checkout-api-7d8f5c-9fpx3', 'wait 0.8']),
    ('04c-inspector-events', ['appkey Escape', 'wait 0.4', 'clickax checkout-api-7d8f5c-9fpx3', 'wait 1.4', 'clickax Events', 'wait 1']),
    ('05-resource-page', ['clickax Open resource in tab', 'wait 1.8']),
    ('06-deployments', ['clickax Deployments', 'wait 2.5']),
    ('07-deployment-inspector', ['clickax api-gateway', 'wait 1.6']),
    ('08-secrets', ['clickax Configuration', 'wait 0.8', 'clickax Secrets', 'wait 2.5']),
    ('09-secret-inspector', ['clickax private-values', 'wait 1.6']),
    ('10-settings', ['clickax Settings', 'wait 1', 'clickax Settings Appearance', 'wait 0.8']),
    # The first match is static text. The second is the Edit button.
    ('11-settings-colors', ['clickax Customize colors#2', 'wait 0.6']),
    ('12-reduce-transparency', ['clickax Reduce transparency', 'wait 0.8']),
    ('12b-motion-toggle', ['clickax Reduce motion', 'wait 0.08']),
    ('13-solid-pods', ['clickax Close settings', 'wait 0.5', 'clickax Pods', 'wait 2']),
    ('14-settings-shell', ['clickax Settings', 'wait 1', 'clickax Settings Shell and logs', 'wait 0.8']),
    ('15-settings-connections', ['clickax Settings Connections', 'wait 0.8']),
    ('16-settings-closed', ['clickax Close settings', 'wait 1']),
]

# Go to, New resource, Helm releases (approval and the install sheet) and the connection menu.
# Helm stops at its approval card unless the route presses Use Helm.
FEATURES = [
    ('20-recorded', ['wait 2', 'clickax Connect Native visual review', 'wait 4',
                     # A first click can be lost while the window settles; once
                     # connected, the button is gone and this does nothing.
                     'clickax Connect Native visual review', 'wait 4', 'clickax Pods', 'wait 2.5',
                     'clickax checkout-api-7d8f5c-9fpx3', 'wait 1.6']),
    ('21-goto', ['key Escape', 'wait 0.3', 'clickax Overview', 'wait 1', 'appkey cmd+p', 'wait 0.8']),
    ('22-goto-typing', ['type deploy', 'wait 0.6']),
    ('23-goto-recent', ['appkey Escape', 'wait 0.3', 'appkey cmd+p', 'wait 0.8', 'type checkout', 'wait 0.6']),
    ('24-goto-opened', ['appkey Return', 'wait 2']),
    ('25-new-deployment', ['clickax Deployments', 'wait 2.5', 'appkey cmd+n', 'wait 1.5']),
    ('26-new-reviewed', ['clickax Validate & review', 'wait 2.5']),
    ('27-helm', ['clickax Keep draft & close', 'wait 0.6', 'clickax Helm releases', 'wait 2.5']),
    ('28-helm-approved', ['clickax Use Helm', 'wait 4']),
    ('28b-helm-install', ['clickax Install chart', 'wait 1.5']),
    ('28c-helm-install-oci', ['clickax OCI reference', 'wait 0.6']),
    ('28d-helm-install-closed', ['appkey Escape', 'wait 0.8']),
    ('29-connection-menu', ['clickax Native visual review', 'wait 0.8']),
]
if a.route == 'features':
    ROUTE = FEATURES


def send(*commands):
    return subprocess.run([str(CAPTURE), 'send', '--out', str(run), *commands], capture_output=True, text=True).stdout


def window_id():
    # The launched copy's own window: match its process, never just the app
    # name, so another running copy of the fixture app is never pictured.
    binary = str((a.app / 'Contents/MacOS/kithscope-native').resolve())
    pids = subprocess.run(['pgrep', '-f', binary], capture_output=True, text=True).stdout.split()
    if not pids:
        raise SystemExit('the launched app is not running')
    script = ('ObjC.import("CoreGraphics");const l=ObjC.castRefToObject($.CGWindowListCopyWindowInfo('
              '$.kCGWindowListOptionOnScreenOnly,0));const pids=[' + ','.join(pids) + '];let id=0;'
              'for(let i=0;i<l.count;i++){const o=ObjC.deepUnwrap(l.objectAtIndex(i));'
              'if(pids.includes(o.kCGWindowOwnerPID)&&o.kCGWindowLayer===0)id=o.kCGWindowNumber;}id')
    return subprocess.run(['osascript', '-l', 'JavaScript', '-e', script], capture_output=True, text=True, check=True).stdout.strip()


subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)], check=True)
time.sleep(3)
log = []
try:
    log.append(send('reopen', f'resize {a.width} {a.height}', 'wait 1.2'))
    for name, steps in ROUTE:
        if a.in_process:
            log.append(send(*steps, f'shot {name}'))
            print(name, 'in process', flush=True)
            continue
        log.append(send(*steps))
        wid = window_id()
        subprocess.run(['screencapture', '-x', '-o', '-l', wid, str(out / f'{name}.png')], check=True)
        subprocess.run(['sips', '-s', 'format', 'jpeg', '-s', 'formatOptions', '82', str(out / f'{name}.png'),
                        '--out', str(out / f'{name}.jpg')], capture_output=True, check=True)
        (out / f'{name}.png').unlink()
        print(name, 'window', wid, flush=True)
finally:
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
    (out / 'driver.log').write_text(''.join(log))
