#!/usr/bin/env python3
"""Offline checks: no build, package, app, network, Docker or Kubernetes action."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location('notices', Path(__file__).with_name('collect-release-notices.py'))
N = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(N)
ROOT = Path(__file__).resolve().parents[2]


def metadata():
    packages = [{'id': name, 'name': name, 'version': '1.0'} for name in ['kithscope-app', 'normal', 'build', 'dev']]
    edges = [{'pkg': name, 'dep_kinds': [{'kind': kind}]} for name, kind in [('normal', None), ('build', 'build'), ('dev', 'dev')]]
    return {'packages': packages, 'resolve': {'nodes': [{'id': p['id'], 'deps': edges if p['name'] == 'kithscope-app' else []} for p in packages]}}


class NoticeSafety(unittest.TestCase):
    def test_production_tree_filters_workspace_dev_features_and_traverses_build(self):
        selected = N.select_packages(metadata(), b'kithscope-app v1.0\nnormal v1.0\n[build-dependencies]\nbuild v1.0\n')
        self.assertEqual({p['name'] for p in selected}, {'kithscope-app', 'normal', 'build'})
        with self.assertRaisesRegex(ValueError, 'normal/build'):
            N.select_packages(metadata(), b'kithscope-app v1.0\ndev v1.0\n')

    def test_ambiguous_same_version_sources_and_forbidden_dev_tool_fail(self):
        data = metadata()
        data['packages'].append(dict(data['packages'][1], id='other-source'))
        with self.assertRaisesRegex(ValueError, 'Ambiguous'):
            N.select_packages(data, b'kithscope-app v1.0\nnormal v1.0\n')
        data = metadata()
        data['packages'][1]['name'] = 'nsh-testing'
        with self.assertRaisesRegex(ValueError, 'Dev/compiler'):
            N.select_packages(data, b'kithscope-app v1.0\nnsh-testing v1.0\n')

    def test_registry_archive_binds_real_notice_and_manifest_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            registry = Path(temporary) / 'registry'
            base = registry / 'src/index/example-1.0'
            base.mkdir(parents=True)
            (base / 'Cargo.toml').write_text('[package]\nname="example"\n')
            (base / 'LICENSE').write_text('Copyright actual author\nMIT notice\n')
            archive = registry / 'cache/index/example-1.0.crate'
            archive.parent.mkdir(parents=True)
            with tarfile.open(archive, 'w:gz') as output:
                for path in sorted(base.iterdir()):
                    content = path.read_bytes()
                    entry = tarfile.TarInfo('example-1.0/' + path.name)
                    entry.size = len(content)
                    output.addfile(entry, io.BytesIO(content))
            checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
            N.verify_registry(base, checksum, [base / 'LICENSE'])
            (base / 'LICENSE').write_text('changed author notice')
            with self.assertRaisesRegex(ValueError, 'source changed'):
                N.verify_registry(base, checksum, [base / 'LICENSE'])
            with self.assertRaisesRegex(ValueError, 'Cargo.lock'):
                N.verify_registry(base, '0' * 64, [])

    def test_notice_scan_includes_font_and_nested_copyright_but_refuses_symlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            (base / 'katex.LICENSE.txt').write_text('font notice')
            (base / 'COPYRIGHT').write_text('author')
            (base / 'THIRD-PARTY-NOTICES.txt').write_text('other notices')
            (base / 'ordinary.rs').write_text('code')
            self.assertEqual({p.name for p in N.notice_paths(base)}, {'katex.LICENSE.txt', 'COPYRIGHT', 'THIRD-PARTY-NOTICES.txt'})
            (base / 'LICENSE').symlink_to(base / 'COPYRIGHT')
            with self.assertRaisesRegex(ValueError, 'Symlink'):
                N.notice_paths(base)

    def test_supplement_requires_exact_revision_url_path_and_hash(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            directory = root / 'native/third-party/release-notices'
            directory.mkdir(parents=True)
            (directory / 'text.txt').write_text('original notice')
            data = b'original notice'
            manifest = {'schema': 1, 'supplements': [{'repository': 'https://github.com/owner/repo', 'revision': 'a' * 40, 'crates': [{'name': 'example', 'version': '1'}], 'notices': [{'file': 'text.txt', 'path': 'LICENSE', 'url': 'https://raw.githubusercontent.com/owner/repo/' + 'a' * 40 + '/LICENSE', 'sha256': N.sha(data), 'bytes': len(data)}]}]}
            path = directory / 'SUPPLEMENTS.json'
            path.write_bytes(N.canonical(manifest))
            N.load_supplements(root)
            manifest['supplements'][0]['notices'][0]['url'] = 'https://raw.githubusercontent.com/owner/repo/main/LICENSE'
            path.write_bytes(N.canonical(manifest))
            with self.assertRaisesRegex(ValueError, 'repository/revision'):
                N.load_supplements(root)
            manifest['supplements'][0]['notices'][0]['file'] = '../escape'
            path.write_bytes(N.canonical(manifest))
            with self.assertRaisesRegex(ValueError, 'Unsafe'):
                N.load_supplements(root)

    def test_unknown_external_license_metadata_is_not_inferred_from_text(self):
        actual = N.cargo
        def missing_license(root, arguments):
            raw = actual(root, arguments)
            if arguments[0] == 'metadata':
                value = json.loads(raw)
                package = next(p for p in value['packages'] if p['name'] == 'base64')
                package['license'] = None
                package['license_file'] = None
                return json.dumps(value).encode()
            return raw
        with mock.patch.object(N, 'cargo', side_effect=missing_license):
            with self.assertRaisesRegex(ValueError, 'Unknown external license metadata'):
                N.collect(ROOT)

    def test_actual_locked_graph_and_every_bundled_notice_hash(self):
        inventory, files = N.collect(ROOT)
        packages = {row['name']: row for row in inventory['packages']}
        self.assertIn('quickjs-jit-sys', packages)
        self.assertIn('nsh-platform-macos', packages)
        self.assertNotIn('nsh-testing', packages)
        self.assertEqual(inventory['unresolved_notice_texts'], [])
        for row in inventory['packages']:
            if not row['first_party']:
                self.assertTrue(row['license_expression'] or row['declared_license_file'])
                self.assertTrue(row['notices'])
        for notice in inventory['notice_documents']:
            self.assertEqual(N.sha(files[notice['bundled_file']]), notice['sha256'])
            self.assertEqual(len(files[notice['bundled_file']]), notice['bytes'])
        self.assertIn('No published VCS metadata', packages['mac']['source_identity_limit'])
        # hexf-parse left the production graph with NSH 0.5; check its note while present.
        if 'hexf-parse' in packages:
            self.assertIn('no standalone license', packages['hexf-parse']['notice_limitation'])
        self.assertEqual(N.sha(files['PRODUCTION-DEPENDENCIES.txt']), inventory['production_tree_sha256'])
        self.assertEqual(json.loads(files['DEPENDENCY-INVENTORY.json']), inventory)


if __name__ == '__main__':
    unittest.main()
