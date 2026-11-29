#!/usr/bin/env python3
"""Prepare an isolated diagnostic copy; never launch or modify its source app."""
import argparse
import hashlib
import json
from pathlib import Path
import plistlib
import re
import shlex
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--package', type=Path, required=True)
parser.add_argument('--output', type=Path, required=True)
args = parser.parse_args()
package = args.package.resolve()
output = args.output.resolve()
root = Path(__file__).resolve().parents[3]
if not package.is_relative_to(root / 'native/artifacts'):
    parser.error('Use an explicit local package under native/artifacts.')
if not output.is_relative_to(root / 'native/artifacts') or output.is_relative_to(package) or output.exists():
    parser.error('Choose a fresh diagnostic directory under native/artifacts.')
if not re.fullmatch(r'[a-z0-9][a-z0-9-]{0,79}', output.name):
    parser.error('Use a distinct lowercase ASCII diagnostic directory name.')
bundle_id = 'local.kithscope.ui-fixtures.' + output.name
source_app = package / 'Kithscope.app'
manifest = json.loads((package / 'PACKAGE-MANIFEST.json').read_text())
source_binary = source_app / 'Contents/MacOS/kithscope-app'
sha = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
if sha(source_binary) != manifest['packaged_executable_sha256']:
    parser.error('Source executable differs from the package manifest.')
subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(source_app)], check=True)

output.mkdir(mode=0o700)
app = output / 'Kithscope UI Fixtures.app'
shutil.copytree(source_app, app)
binary = app / 'Contents/MacOS/kithscope-native'
(app / 'Contents/MacOS/kithscope-app').rename(binary)
settings = output / 'settings.json'
settings.write_text(json.dumps(dict(version=1, appearance='light', accent='default',
                                   connections=[], selectedConnection=0)) + '\n')
settings.chmod(0o600)
launcher = app / 'Contents/MacOS/kithscope-fixture-launcher'
launcher.write_text('\n'.join([
    '#!/bin/sh', 'set -eu',
    'export KITHSCOPE_DEVELOPER_FIXTURES=1',
    'export KITHSCOPE_SETTINGS_PATH=' + shlex.quote(str(settings)),
    'export KITHSCOPE_FIXTURE_PROFILE=standard',
    'exec ' + shlex.quote(str(binary)) + ' "$@" >> ' +
    shlex.quote(str(output / 'native-process.log')) + ' 2>&1', '',
]))
launcher.chmod(0o755)
plist_path = app / 'Contents/Info.plist'
plist = plistlib.loads(plist_path.read_bytes())
plist.update(CFBundleExecutable=launcher.name,
             CFBundleIdentifier=bundle_id,
             CFBundleName='Kithscope UI Fixtures', CFBundleDisplayName='Kithscope UI Fixtures')
plist_path.write_bytes(plistlib.dumps(plist))
subprocess.run(['/bin/sh', '-n', str(launcher)], check=True)
# The original Mach-O signature binds its original Info.plist. Sign the copied
# payload as a standalone nested executable before signing the diagnostic bundle.
signing_input = output / 'kithscope-native-signing-input'
shutil.copy2(binary, signing_input)
subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', '--identifier',
                'local.kithscope.ui-acceptance-fixtures.native', str(signing_input)], check=True)
signing_input.replace(binary)
subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', str(app)], check=True)
subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(app)], check=True)
# Compare complete unsigned Mach-O payloads using Apple's own signature removal,
# on temporary copies only. No parser or section-only equivalence assumption.
with tempfile.TemporaryDirectory(prefix='unsigned-comparison-', dir=output) as temporary:
    normalized = []
    for name, path in [('source', source_binary), ('diagnostic', binary)]:
        copy = Path(temporary) / name
        shutil.copy2(path, copy)
        subprocess.run(['/usr/bin/codesign', '--remove-signature', str(copy)], check=True)
        normalized.append(sha(copy))
if normalized[0] != normalized[1] or sha(source_binary) != manifest['packaged_executable_sha256']:
    raise RuntimeError('Unsigned payload differs or source changed; do not use this diagnostic app.')
receipt = dict(schema=1, app=str(app), source_package=str(package),
               source_binary_sha256=manifest['packaged_executable_sha256'],
               diagnostic_binary_sha256=sha(binary), unsigned_payload_sha256=normalized[0],
               unsigned_payload_exact=True, source_app_preserved=True, launcher_sha256=sha(launcher),
               plist_sha256=sha(plist_path), settings=str(settings),
               settings_initial_sha256=sha(settings), fixture_env=True,
               macos_bundle_id=plist['CFBundleIdentifier'],
               compiled_nsh_id='local.kithscope.tsx-workspace',
               development_only=True, app_launched=False,
               launch_and_external_display_verified=False,
               limit='Diagnostic executable has a new ad-hoc signature; full unsigned payload equality verified. Isolates Kithscope settings, not compiled NSH engine data/cache identity; use CUA for launch and all native input.')
(output / 'DIAGNOSTIC-MANIFEST.json').write_text(json.dumps(receipt, indent=2) + '\n')
print(json.dumps(receipt, indent=2))
