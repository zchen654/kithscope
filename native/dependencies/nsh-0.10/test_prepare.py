"""Bounded filesystem integrity checks; no Cargo, network, UI or credentials."""
import hashlib
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / 'scripts/prepare-nsh-0.10'
loader = importlib.machinery.SourceFileLoader('kithscope_prepare_nsh_05', str(SCRIPT))
spec = importlib.util.spec_from_loader(loader.name, loader)
prepare = importlib.util.module_from_spec(spec)
loader.exec_module(prepare)


class InventoryIntegrity(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.tree = Path(self.temporary.name) / 'nsh'
        self.tree.mkdir()
        self.file = self.tree / 'crates/example/src/lib.rs'
        self.file.parent.mkdir(parents=True)
        self.file.write_bytes(b'pub fn example() {}\n')
        self.file.chmod(0o644)
        self.expected = {'crates/example/src/lib.rs': {
            'mode': '100644', 'size': self.file.stat().st_size,
            'sha256': hashlib.sha256(self.file.read_bytes()).hexdigest()}}

    def rejects(self, message):
        with self.assertRaisesRegex(prepare.PreparationError, message):
            prepare.verify_tree(self.tree, self.expected)

    def test_exact_inventory_passes_without_source_cache(self):
        prepare.verify_tree(self.tree, self.expected)

    def test_same_size_content_change_is_rejected(self):
        self.file.write_bytes(b'pub fn changed() {}\n')
        self.rejects('Prepared file')

    def test_missing_file_is_rejected(self):
        self.file.unlink()
        self.rejects('Missing prepared file')

    def test_unexpected_build_script_is_rejected(self):
        (self.file.parent.parent / 'build.rs').write_text('fn main() {}')
        self.rejects('Unexpected file')

    def test_unexpected_empty_directory_is_rejected(self):
        (self.tree / 'target').mkdir()
        self.rejects('Unexpected directory')

    @unittest.skipIf(os.name == "nt", "Windows validates Git archive modes during preparation")
    def test_changed_executable_mode_is_rejected(self):
        self.file.chmod(0o755)
        self.rejects('executable mode')

    def test_link_in_place_of_expected_file_is_rejected(self):
        self.file.unlink()
        self.file.symlink_to('unavailable')
        self.rejects('Symlink')

    def test_unexpected_directory_symlink_is_rejected_without_traversal(self):
        outside = Path(self.temporary.name) / 'outside'
        outside.mkdir()
        (self.tree / 'linked').symlink_to(outside, target_is_directory=True)
        self.rejects('Symlink')

    def test_linked_tree_root_is_rejected(self):
        linked = Path(self.temporary.name) / 'linked'
        linked.symlink_to(self.tree, target_is_directory=True)
        with self.assertRaisesRegex(prepare.PreparationError, 'linked'):
            prepare.verify_tree(linked, self.expected)

    def test_digest_preserves_binary_bytes_and_lock_can_be_reacquired(self):
        content = bytes([0, 10, 13, 10, 26, 255])
        self.file.write_bytes(content)
        lock_dir = Path(self.temporary.name) / 'locks'
        for _ in range(2):
            with prepare.preparation_lock(lock_dir):
                self.assertEqual(prepare.file_digest(self.file), hashlib.sha256(content).hexdigest())

    def test_inventory_paths_cannot_escape(self):
        for name in ('../outside', '/absolute', 'a/../b', 'a//b', './a', r'a\..\b', 'D:outside', 'file:stream'):
            with self.subTest(name=name), self.assertRaises(prepare.PreparationError):
                prepare.validate_name(name)

    def test_record_binds_head_and_patch_and_loads_back(self):
        source = Path(self.temporary.name) / 'source'
        (source / 'src').mkdir(parents=True)
        (source / 'src/lib.rs').write_text('pub fn old() {}\n')
        (source / 'run.sh').write_text('#!/bin/sh\n')
        (source / 'run.sh').chmod(0o755)
        git = ['git', '-C', str(source), '-c', 'user.name=t', '-c', 'user.email=t@t']
        for command in (['init', '-q'], ['add', '-A'], ['update-index', '--chmod=+x', 'run.sh'], ['commit', '-qm', 'base']):
            subprocess.run([*git, *command], check=True, capture_output=True)
        dependency = Path(self.temporary.name) / 'dependency'
        dependency.mkdir()
        (dependency / 'nsh-compat.patch').write_text(
            '--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn old() {}\n+pub fn new() {}\n')
        (dependency / 'manifest.json').write_text(json.dumps({
            'repository': 'https://example.invalid/nsh', 'production_directory': 'nsh',
            'revision': 'a' * 40}))
        manifest = prepare.record(source, dependency, 'candidate', '// notice\n')
        self.assertEqual(sorted(manifest['files']), ['src/lib.rs'])
        self.assertEqual(manifest['source_files'], 2)
        _, inventory, prepared, _ = prepare.load_inputs(dependency)
        self.assertEqual(inventory['run.sh']['mode'], '100755')
        self.assertEqual(prepared['src/lib.rs']['size'], len('// notice\npub fn new() {}\n'))

    def test_missing_explicit_source_has_offline_actionable_error(self):
        with self.assertRaisesRegex(prepare.PreparationError, 'offline and never downloads'):
            prepare.find_source(self.tree, {'revision': 'a' * 40, 'git_tree': 'b' * 40}, self.tree)


if __name__ == '__main__':
    unittest.main()
