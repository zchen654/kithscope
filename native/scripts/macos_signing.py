"""Developer ID signing and notarization shared by the macOS release tools."""
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile

RELEASE_SIGNATURE = 'Apple-notarized Developer ID Application'
DEVELOPMENT_SIGNATURE = 'ad-hoc signature; not notarized'
NOTARY_PROFILE = 'kithscope-release'
# QuickJS uses MAP_JIT on Apple silicon under Hardened Runtime.
APP_ENTITLEMENTS = {'com.apple.security.cs.allow-jit': True}


def release_credentials():
    team = os.environ.get('APPLE_TEAM_ID', '')
    identity = os.environ.get('APPLE_SIGNING_IDENTITY', '')
    keychain = os.environ.get('APPLE_SIGNING_KEYCHAIN', '')
    if (not re.fullmatch(r'[A-Z0-9]{10}', team)
            or not re.fullmatch(r'[a-fA-F0-9]{40}', identity)
            or not keychain or not Path(keychain).is_file()):
        raise ValueError('Set APPLE_TEAM_ID, APPLE_SIGNING_IDENTITY and APPLE_SIGNING_KEYCHAIN for release signing.')
    return team, identity, keychain


def verify_developer_id(path, team, *, app):
    if not re.fullmatch(r'[A-Z0-9]{10}', team):
        raise ValueError('Expected a 10-character Apple Developer Team ID.')
    requirement = ('anchor apple generic'
                   ' and certificate 1[field.1.2.840.113635.100.6.2.6] exists'
                   ' and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
                   f' and certificate leaf[subject.OU] = "{team}"')
    verify = ['/usr/bin/codesign', '--verify', '--strict', '-R', '=' + requirement]
    if app:
        verify.append('--deep')
    subprocess.run([*verify, path], check=True)
    if app:
        details = subprocess.run(['/usr/bin/codesign', '-d', '--verbose=4', path],
                                 check=True, capture_output=True, text=True).stderr
        if not re.search(r'\bflags=0x[0-9a-f]+\([^)]*\bruntime\b', details) or 'Timestamp=' not in details:
            raise RuntimeError('Release app needs Hardened Runtime and a secure timestamp.')
        entitlements = subprocess.check_output(['/usr/bin/codesign', '-d', '--entitlements', '-', '--xml', path],
                                               stderr=subprocess.PIPE)
        if plistlib.loads(entitlements) != APP_ENTITLEMENTS:
            raise RuntimeError('Release app entitlements differ from the packaging contract.')


def verify_notarized(path, team, *, app):
    verify_developer_id(path, team, app=app)
    subprocess.run(['/usr/bin/xcrun', 'stapler', 'validate', path], check=True)


def sign_developer_id(path, credentials, *, app):
    _, identity, keychain = credentials
    sign = ['/usr/bin/codesign', '--force', '--sign', identity, '--keychain', keychain, '--timestamp']
    if app:
        with tempfile.TemporaryDirectory(prefix='kithscope-sign-') as tmp:
            entitlements = Path(tmp) / 'entitlements.plist'
            entitlements.write_bytes(plistlib.dumps(APP_ENTITLEMENTS))
            sign.extend(['--options', 'runtime', '--entitlements', entitlements])
            subprocess.run([*sign, path], check=True)
    else:
        subprocess.run([*sign, path], check=True)


def notarize_dmg(dmg, app, credentials):
    """Submit the signed DMG once, then attach the tickets to both deliverables."""
    team, _, keychain = credentials
    notary = ['/usr/bin/xcrun', 'notarytool']
    auth = ['--keychain', keychain, '--keychain-profile', NOTARY_PROFILE]
    key_path = os.environ.get('APPLE_NOTARY_KEY_PATH')
    if key_path is not None:
        key_id = os.environ.get('APPLE_NOTARY_KEY_ID')
        issuer = os.environ.get('APPLE_NOTARY_ISSUER_ID')
        if not Path(key_path).is_file() or not key_id or not issuer:
            raise ValueError('Set APPLE_NOTARY_KEY_PATH, APPLE_NOTARY_KEY_ID and APPLE_NOTARY_ISSUER_ID.')
        auth = ['--key', key_path, '--key-id', key_id, '--issuer', issuer]
    result = subprocess.run([*notary, 'submit', dmg, *auth, '--wait', '--output-format', 'json'],
                            stdout=subprocess.PIPE, text=True)
    response = json.loads(result.stdout) if result.stdout.strip() else {}
    if result.returncode or response.get('status') != 'Accepted':
        if response.get('id'):
            subprocess.run([*notary, 'log', response['id'], *auth], check=False)
        status = response.get('status', 'no result')
        raise RuntimeError(f'Notarization failed for {dmg.name}: {status} (notarytool exit {result.returncode}).')
    # Apple issues the nested app's ticket with the DMG's. Staple the
    # byte-identical app outside the read-only image for the updater archive.
    for path in (dmg, app):
        subprocess.run(['/usr/bin/xcrun', 'stapler', 'staple', path], check=True)
    verify_notarized(dmg, team, app=False)
    verify_notarized(app, team, app=True)
