"""Bundle layout and feed names shared by the macOS package tools."""
import base64
import json
from pathlib import Path
import re

RELEASE_ID = 'local.kithscope.tsx-workspace'
FIXTURE_ID = 'local.kithscope.ui-fixtures.updater'
REPOSITORY = 'zchen654/kithscope'
PLATFORM = 'macos-aarch64'
NSH_RESOURCES = Path('Contents/Resources/nsh')
APP_INFO = NSH_RESOURCES / 'app.json'
CONFIG = NSH_RESOURCES / 'assets/nsh-updater.json'


def public_key(value):
    value = value.strip()
    if len(base64.b64decode(value, validate=True)) != 32:
        raise ValueError('Expected a 32-byte base64 NSH manifest public key.')
    return value


def is_fixture_feed(url):
    return re.fullmatch(r'http://127\.0\.0\.1:[0-9]{1,5}(?:/[a-zA-Z0-9_.-]+)*/latest\.json', url)


def app_config(app):
    return json.loads((app / CONFIG).read_text())


def archive_name(version):
    return f'Kithscope-{version}-{PLATFORM}.tar.gz'


def archive_base(config):
    if 'github' in config:
        return f"https://github.com/{config['github']}/releases/download/v{config['version']}"
    return config['url'].rsplit('/', 1)[0]
