#!/usr/bin/env python3
"""Pictures the sign-in recovery of a diagnostic package on `sign-in-fixture.py`.

Route: an EKS context with an expired SSO session (plugin review, Overview and
Pods notices, the offered `aws sso login`, its device code, the list after the
fake signs in), then an ACK context (the `aliyun configure` question and its
field, the device code, the account question after it), the certificate warnings on Connections, and an expired certificate.
Pictures are in process (`packaged-capture` `shot`), each with its
accessibility tree. The app is never activated.

  sign-in-route.py --app APP --fixture SIGN_IN_FIXTURE --out DIR
"""
import argparse
from pathlib import Path
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path, required=True)
p.add_argument('--fixture', type=Path, required=True, help='a sign-in-fixture.py output directory')
p.add_argument('--out', type=Path, required=True)
a = p.parse_args()
fixture = a.fixture.resolve()
run = a.out.resolve()
run.mkdir(parents=True, exist_ok=False)


def send(*commands):
    out = subprocess.run([str(CAPTURE), 'send', '--out', str(run), *commands], capture_output=True, text=True, check=True).stdout
    for line in out.splitlines():
        if '-> ok' not in line:
            raise RuntimeError(line)


def signed_in(name):
    # The fake CLI's browser approval: it signs in and its wait ends.
    (fixture / f'{name}-signed-in').touch()


def step(name, *commands):
    send(*commands, f'shot {name}', f'ax {name}')
    tree = (run / (name + '.ax.txt')).read_text()
    if name in ('02-eks-review', '08-ack-review'):
        assert 'AXCheckBox <NshView> label="Remember this credential plugin" value="0"' in tree, name
    if name in ('05-eks-offer', '10-ack-offer'):
        assert 'label="Run sign-in command"' in tree, name
        assert 'AXCheckBox <NshView> label="Remember this approval" value="0"' in tree, name
    expected = {
        '06-eks-device-code': 'Copy code and open',
        '07-eks-signed-in': 'label="EKS payments · Live"',
        '12-ack-device-code': 'Copy code and open',
        '13-ack-account': 'Please choose an account:',
        '14-ack-signed-in': 'label="ACK payments · Live"',
        '16-expired': 'Client certificate expired',
    }.get(name)
    if expected:
        assert expected in tree, (name, expected)
    print(name, flush=True)


try:
    subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(fixture / 'settings.json'),
                    '--out', str(run)], check=True, capture_output=True)
    time.sleep(3)
    send('reopen', 'resize 1440 900', 'wait 1.5')
    step('01-choose', 'wait 0.5')
    step('02-eks-review', 'clickax Connect EKS payments', 'wait 2')
    step('03-eks-overview', 'clickax Allow credential plugin and connect', 'wait 4')
    step('04-eks-pods', 'clickax Pods', 'wait 2.5')
    step('05-eks-offer', 'clickax Sign in with AWS', 'wait 1.5')
    step('06-eks-device-code', 'clickax Run sign-in command', 'wait 2')
    signed_in('aws')
    step('07-eks-signed-in', 'wait 6')
    step('08-ack-review', 'clickax Settings', 'wait 1', 'clickax Settings Connections', 'wait 1',
         'clickax Connect ACK payments', 'wait 2')
    step('09-ack-overview', 'clickax Allow credential plugin and connect', 'wait 4')
    step('10-ack-offer', 'clickax Sign in with Alibaba Cloud', 'wait 1.5')
    step('11-ack-question', 'clickax Run sign-in command', 'wait 3')
    step('12-ack-device-code', 'clickax Send sign-in input', 'wait 2')
    signed_in('aliyun')
    step('13-ack-account', 'wait 1.5')
    step('14-ack-signed-in', 'clickax Send sign-in input', 'wait 6')
    step('15-connections', 'clickax Settings', 'wait 1', 'clickax Settings Connections', 'wait 1')
    step('16-expired', 'clickax Connect kind expired', 'wait 3')
    step('17-expired-pods', 'clickax Pods', 'wait 2')
finally:
    for name in ('aws', 'aliyun'):
        signed_in(name)
    subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)
