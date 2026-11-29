#!/usr/bin/env python3
"""Sign-in review fixture: connections whose credentials fail like managed clusters.

Derives kubeconfigs from a running `visual-fixture.py` (its selected.kubeconfig)
and writes, under --output only:

- bin/aws: a fake AWS CLI. `eks get-token` fails with an expired SSO token
  until signed in; `sso login` prints a device URL and code, then waits for
  the `aws-signed-in` file (the route's browser approval) or ten minutes.
- bin/ack-ram-tool and bin/aliyun: an expired CloudSSO sign-in, and
  `aliyun configure` asking for its sign-in URL with a default, printing a
  device page and code, then (once signed in) asking for an account.
- certificates expiring in 3 days and expired yesterday (certificate-only users).
- settings.json listing the four connections.
- the fixture's `reject-tokens.json`: requests without a token (the
  certificate-only users) get 401, as an API server answers an expired
  client certificate.

The fakes print the fixture's own token once "signed in". Nothing here runs a
real CLI or reads the user's kubeconfig, AWS or Alibaba configuration.

  sign-in-fixture.py --fixture FIXTURE --output DIR [--appearance light|dark]
"""
import argparse
import datetime as dt
import json
from pathlib import Path
import subprocess

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--fixture', type=Path, required=True, help='a running visual-fixture.py output directory')
p.add_argument('--output', type=Path, required=True)
p.add_argument('--appearance', choices=['light', 'dark'], default='light')
a = p.parse_args()
# `req -not_before/-not_after` is OpenSSL 3.4+; LibreSSL (/usr/bin/openssl) lacks it.
probe = subprocess.run(['openssl', 'req', '-help'], capture_output=True, text=True)
if '-not_after' not in probe.stdout + probe.stderr:
    p.error('needs OpenSSL 3.4 or later first on PATH (for example Homebrew openssl@3)')
out = a.output.resolve()
out.mkdir(parents=True, exist_ok=False)
base = json.loads((a.fixture / 'selected.kubeconfig').read_text())
token = base['users'][0]['user']['token']
bin_dir = out / 'bin'
bin_dir.mkdir()
credential = ("printf '%s' '{\"apiVersion\":\"client.authentication.k8s.io/v1beta1\","
              f"\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"{token}\"}}}}'")


def wait_for(marker):
    # Ends when the route approves the sign-in, or after ten minutes.
    return f"i=0; while [ ! -f '{out}/{marker}' ] && [ $i -lt 3000 ]; do sleep 0.2; i=$((i+1)); done"


def script(name, body):
    path = bin_dir / name
    path.write_text('#!/bin/sh\n' + body + '\n')
    path.chmod(0o700)
    return path


aws = script('aws', f'''signed='{out}/aws-signed-in'
case "$1" in
  sso)
    echo 'Attempting to automatically open the SSO authorization page in your default browser.'
    echo 'If the browser does not open or you wish to use a different device to authorize this request, open the following URL:'
    echo ''
    echo 'https://device.sso.eu-west-1.amazonaws.com/'
    echo ''
    echo 'Then enter the code:'
    echo ''
    echo 'QWRT-ZXCV'
    {wait_for('aws-signed-in')}; exit 0;;
esac
if [ -f "$signed" ]; then {credential}; exit 0; fi
echo 'Error when retrieving token from sso: Token has expired and refresh failed' >&2
exit 255''')

ack = script('ack-ram-tool', f'''if [ -f '{out}/aliyun-signed-in' ]; then {credential}; exit 0; fi
echo 'error: get credentials: CloudSSO access token is expired, please re-login with command: aliyun configure --profile ops' >&2
exit 1''')
script('aliyun', f'''printf 'CloudSSO Sign In Url [https://signin-cn-hangzhou.alibabacloudsso.com/start]: '
read url
echo 'SignIn url: https://signin-cn-hangzhou.alibabacloudsso.com/device/code'
echo 'User code: ALI7-Q4XW'
{wait_for('aliyun-signed-in')}
printf 'Please choose an account: '
read account
echo 'Configure Done!!!'; exit 0''')


def certificate(name, not_before, not_after):
    key, crt = out / f'{name}.key', out / f'{name}.crt'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
                    '-nodes', '-keyout', str(key), '-out', str(crt), '-subj', f'/CN={name}',
                    '-not_before', not_before.strftime('%Y%m%d%H%M%SZ'),
                    '-not_after', not_after.strftime('%Y%m%d%H%M%SZ')],
                   check=True, capture_output=True)
    key.chmod(0o600)
    return dict(**{'client-certificate': str(crt), 'client-key': str(key)})


now = dt.datetime.now(dt.timezone.utc)
users = {
    'aws': {'exec': dict(apiVersion='client.authentication.k8s.io/v1beta1', command=str(aws),
                         args=['--region', 'eu-west-1', 'eks', 'get-token', '--cluster-name', 'payments'],
                         env=[dict(name='AWS_PROFILE', value='payments-dev')])},
    'alibaba': {'exec': dict(apiVersion='client.authentication.k8s.io/v1beta1', command=str(ack),
                             args=['credential-plugin', 'get-token', '--cluster-id', 'c5e1f0a9',
                                   '--api-version', 'v1beta1', '--profile-name', 'ops'])},
    'expiring': certificate('expiring', now - dt.timedelta(days=27), now + dt.timedelta(days=3, hours=2)),
    'expired': certificate('expired', now - dt.timedelta(days=30), now - dt.timedelta(days=1)),
}
names = {'aws': 'EKS payments', 'alibaba': 'ACK payments', 'expiring': 'kind expiring', 'expired': 'kind expired'}
connections = []
for key, user in users.items():
    config = dict(base, **{'current-context': 'never-selected'},
                  users=[dict(name=key, user=user)],
                  contexts=[dict(name=key, context=dict(cluster='owned', user=key, namespace='payments'))])
    path = out / f'{key}.kubeconfig'
    path.write_text(json.dumps(config) + '\n')
    path.chmod(0o600)
    connections.append(dict(name=names[key], path=str(path), context=key, namespace='payments',
                            namespaces=['payments']))
(a.fixture / 'reject-tokens.json').write_text('[""]\n')
settings = out / 'settings.json'
settings.write_text(json.dumps(dict(version=1, appearance=a.appearance, accent='default', connections=connections,
                                    selectedConnection=0, hideTimestamps=False, reduceMotion=False,
                                    unwrappedLogs=False), indent=2) + '\n')
settings.chmod(0o600)
print(settings)
