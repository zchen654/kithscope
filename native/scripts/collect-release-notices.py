#!/usr/bin/env python3
"""Offline factual normal/build dependency notices; this is not legal certification."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import tarfile

TARGET = 'aarch64-apple-darwin'
NOTICE = re.compile(r'(?:^|[._-])(?:licen[cs]es?|copying|copyrights?|notices?)(?:$|[._-])', re.I)
FORBIDDEN = {'nsh-testing', 'kithscope-ui-build', 'kithscope-ui-compiler', 'boa_engine', 'gpui'}
FIRST_PARTY = {'kithscope-app', 'kithscope-core', 'kithscope-kube'}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def canonical(value):
    return (json.dumps(value, sort_keys=True, indent=2, ensure_ascii=False) + '\n').encode()


def read(path, limit=2 * 1024 * 1024):
    require(not path.is_symlink() and path.is_file(), f'Expected regular notice input: {path.name}')
    data = path.read_bytes()
    require(len(data) <= limit, f'Notice input exceeds bound: {path.name}')
    return data


def cargo(root, arguments):
    command = [str(root / 'native/scripts/cargo-local'), *arguments]
    if os.name == 'nt':
        # Windows also exposes a WSL bash launcher. Use the shell shipped with Git.
        git_exec = subprocess.check_output(['git', '--exec-path'], text=True).strip()
        git_bash = Path(git_exec).parents[2] / 'bin/bash.exe'
        command = [str(git_bash), 'native/scripts/cargo-local', *arguments]
    result = subprocess.run(command, cwd=root, stdout=subprocess.PIPE, timeout=90, check=True)
    require(len(result.stdout) <= 16 * 1024 * 1024, 'Cargo inventory exceeds bound')
    return result.stdout


def select_packages(metadata, tree):
    """Tree is authoritative: workspace metadata can unify dev/other-root features."""
    packages = metadata['packages']
    by_key = {}
    for package in packages:
        by_key.setdefault((package['name'], package['version']), []).append(package)
    selected = {}
    for raw_line in tree.decode().splitlines():
        line = raw_line.strip()
        if not line or line.startswith('['):
            continue
        parts = line.split()
        require(len(parts) >= 2 and parts[1].startswith('v'), f'Unexpected production cargo tree row: {line[:240]!r}')
        matches = by_key.get((parts[0], parts[1][1:]), [])
        require(len(matches) == 1, 'Ambiguous/missing tree package metadata')
        package = matches[0]
        require(package['name'] not in FORBIDDEN, 'Dev/compiler/unsupported runtime entered production graph')
        selected[package['id']] = package
    require(any(p['name'] == 'kithscope-app' for p in selected.values()), 'Missing production root')
    # Traverse normal/build edges only, constrained to actual root-selected tree.
    # Do not take the unfiltered metadata closure: that includes workspace/dev
    # feature activations which are absent from the production cargo tree.
    nodes = {node['id']: node for node in metadata['resolve']['nodes']}
    roots = [p['id'] for p in selected.values() if p['name'] == 'kithscope-app']
    require(len(roots) == 1, 'Ambiguous app root')
    pending, reached = list(roots), set()
    while pending:
        current = pending.pop()
        if current in reached:
            continue
        reached.add(current)
        for edge in nodes[current]['deps']:
            if edge['pkg'] in selected and any(kind['kind'] in (None, 'build') for kind in edge['dep_kinds']):
                pending.append(edge['pkg'])
    require(reached == set(selected), 'Tree contains package not reachable through normal/build edges')
    return sorted(selected.values(), key=lambda p: (p['name'], p['version'], p['id']))


def notice_paths(base):
    result = []
    count = 0
    for directory, dirs, files in os.walk(base, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in {'target', '.git', 'node_modules', '__pycache__'})
        for name in sorted(files):
            count += 1
            require(count <= 100000, 'Package source traversal exceeds bound')
            path = Path(directory) / name
            if NOTICE.search(name) or any(part.lower() == 'licenses' for part in path.relative_to(base).parts[:-1]):
                require(not path.is_symlink(), 'Symlink notice input refused')
                result.append(path)
    return sorted(result)


def load_supplements(root):
    directory = root / 'native/third-party/release-notices'
    raw = read(directory / 'SUPPLEMENTS.json')
    manifest = json.loads(raw)
    require(manifest['schema'] == 1, 'Unknown supplement schema')
    matches = {}
    for supplement in manifest['supplements']:
        require(re.fullmatch(r'https://github.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', supplement['repository']) is not None, 'Unexpected supplement repository')
        require(re.fullmatch('[0-9a-f]{40}', supplement['revision']) is not None, 'Supplement revision must be exact')
        for crate in supplement['crates']:
            key = (crate['name'], crate['version'])
            require(key not in matches, 'Duplicate supplement crate')
            matches[key] = (supplement, crate)
        for notice in supplement['notices']:
            relative = Path(notice['file'])
            require(not relative.is_absolute() and '..' not in relative.parts, 'Unsafe supplement path')
            require((directory / relative).resolve().is_relative_to(directory.resolve()), 'Supplement path escapes source directory')
            data = read(directory / relative)
            require(sha(data) == notice['sha256'] and len(data) == notice['bytes'], 'Supplement notice changed')
            upstream_path = Path(notice['path'])
            require(not upstream_path.is_absolute() and '..' not in upstream_path.parts, 'Unsafe upstream notice path')
            if notice.get('git_blob_sha'):
                blob = b'blob ' + str(len(data)).encode() + b'\0' + data
                require(hashlib.sha1(blob).hexdigest() == notice['git_blob_sha'], 'Upstream Git blob identity mismatch')
            expected = supplement['repository'].replace('https://github.com/', 'https://raw.githubusercontent.com/') + '/' + supplement['revision'] + '/' + notice['path']
            require(notice['url'] == expected, 'Supplement URL does not bind exact repository/revision')
    for notice in manifest.get('standard_license_texts', []):
        official = {'Apache-2.0': 'https://www.apache.org/licenses/LICENSE-2.0.txt', 'CC0-1.0': 'https://creativecommons.org/publicdomain/zero/1.0/legalcode.txt'}
        require(official.get(notice['path']) == notice['url'], 'Unreviewed standard license source')
        relative = Path(notice['file'])
        require(not relative.is_absolute() and '..' not in relative.parts and (directory / relative).resolve().is_relative_to(directory.resolve()), 'Unsafe standard license path')
        data = read(directory / relative)
        require(sha(data) == notice['sha256'] and len(data) == notice['bytes'], 'Standard license text changed')
    return manifest, matches


def verify_registry(base, checksum, paths):
    archive = base.parents[2] / 'cache' / base.parent.name / (base.name + '.crate')
    require(sha(read(archive, 128 * 1024 * 1024)) == checksum, 'Registry archive differs from Cargo.lock checksum')
    with tarfile.open(archive, 'r:gz') as source:
        members = source.getmembers()
        require(len(members) <= 100000, 'Registry archive entry bound exceeded')
        names = {member.name: member for member in members}
        for path in [base / 'Cargo.toml', *paths]:
            relative = path.relative_to(base).as_posix()
            member = names.get(base.name + '/' + relative)
            require(member is not None and member.isfile(), 'Notice/manifest missing from checksum-bound registry archive')
            with source.extractfile(member) as handle:
                original = handle.read(2 * 1024 * 1024 + 1)
            require(original == read(path), 'Published registry notice/manifest source changed')
    return archive


def collect(root, target=TARGET):
    root = Path(root).resolve()
    metadata_args = ['metadata', '--format-version', '1', '--locked', '--offline', '--filter-platform', target]
    tree_args = ['tree', '--color', 'never', '--locked', '--offline', '-p', 'kithscope-app', '--target', target, '-e', 'normal,build', '--prefix', 'none']
    metadata_raw, tree_raw = cargo(root, metadata_args), cargo(root, tree_args)
    metadata = json.loads(metadata_raw)
    packages = select_packages(metadata, tree_raw)
    supplement_manifest, supplements = load_supplements(root)
    lock_bytes = read(root / 'native/Cargo.lock')
    lock = tomllib.loads(lock_bytes.decode())
    locked = {(p['name'], p['version'], p.get('source')): p for p in lock['package']}
    # The packaging workflow can collect notices for an older tagged workspace.
    core = next(p for p in packages if p['name'] == 'nsh-core')
    series = core['version'].rsplit('.', 1)[0]
    require(re.fullmatch(r'\d+\.\d+', series), 'Invalid NSH release series')
    nsh = root / f'.tools/nsh-{series}/nsh'
    provenance = json.loads(read(nsh / 'KITHSCOPE-PROVENANCE.json'))
    files, bindings, notices, rows, gaps = {}, {}, {}, [], []

    def document(path, origin):
        data = read(path)
        data.decode('utf-8')  # Refuse opaque/binary data in a text notice bundle.
        digest = sha(data)
        destination = 'texts/' + digest + '.txt'
        files[destination] = data
        record = {'origin': origin, 'sha256': digest, 'bytes': len(data), 'bundled_file': destination}
        bindings[origin] = digest
        notices[origin] = record
        require(sum(map(len, files.values())) <= 32 * 1024 * 1024, 'Total notice bytes exceed bound')
        return record

    for package in packages:
        name, version = package['name'], package['version']
        base = Path(package['manifest_path']).parent
        source = package.get('source')
        key = f'{name}@{version}'
        entry = locked.get((name, version, source))
        require(entry is not None, 'Selected dependency absent from Cargo.lock')
        manifest_hash = sha(read(base / 'Cargo.toml'))
        bindings[key + '/Cargo.toml'] = manifest_hash
        require(name not in FIRST_PARTY or (source is None and base.resolve() == (root / 'native/crates' / name).resolve()), 'Unrecognized first-party package source')
        row = {'name': name, 'version': version, 'cargo_source': source, 'repository': package.get('repository'),
               'authors': package.get('authors', []), 'publish': package.get('publish'), 'license_expression': package.get('license'),
               'declared_license_file': package.get('license_file'), 'lock_checksum': entry.get('checksum'),
               'manifest_sha256': manifest_hash, 'first_party': name in FIRST_PARTY, 'notices': []}
        require(not row['first_party'] or package.get('publish') == [], 'First-party private-package assumption changed')
        require(row['first_party'] or row['license_expression'] or row['declared_license_file'], f'Unknown external license metadata: {key}')
        if source and source.startswith('registry+'):
            require(re.fullmatch('[0-9a-f]{64}', entry.get('checksum', '')) is not None, 'Registry checksum missing from lock')
            row['registry_archive_sha256'] = entry['checksum']
            bindings[key + '/registry-archive.crate'] = entry['checksum']
        vcs_path = base / '.cargo_vcs_info.json'
        if vcs_path.exists():
            vcs_raw = read(vcs_path)
            vcs = json.loads(vcs_raw)
            require(re.fullmatch('[0-9a-f]{40}', vcs['git']['sha1']) is not None, 'Malformed published VCS commit')
            row['published_vcs'] = vcs
            bindings[key + '/.cargo_vcs_info.json'] = sha(vcs_raw)
        paths = notice_paths(base)
        if package.get('license_file'):
            declared = base / package['license_file']
            require(declared.resolve().is_relative_to(base.resolve()), 'Declared license path escapes package')
            paths = sorted(set([*paths, declared]))
        if source and source.startswith('registry+'):
            verify_registry(base, entry['checksum'], paths + ([vcs_path] if vcs_path.exists() else []))
        if name.startswith('nsh-'):
            require(base.resolve().is_relative_to(nsh.resolve()), 'Unexpected unreviewed NSH path')
            paths.append(nsh / 'LICENSE-APACHE')
            row['nsh_prepared_tree_sha256'] = provenance['prepared_tree_sha256']
        for path in sorted(set(paths)):
            origin = ('nsh/' + path.relative_to(nsh).as_posix()) if path.is_relative_to(nsh) else key + '/' + path.relative_to(base).as_posix()
            row['notices'].append(document(path, origin))
        if not row['notices'] and not row['first_party']:
            supplement = supplements.get((name, version))
            if supplement:
                upstream, crate = supplement
                if 'source_matches' in crate:
                    require(name == 'mac' and version == '0.1.1' and upstream['tag'] == '0.1.1', 'Unreviewed tag-source exception')
                    for relative, digest in crate['source_matches'].items():
                        require(not Path(relative).is_absolute() and '..' not in Path(relative).parts, 'Unsafe source match path')
                        require(sha(read(base / relative)) == digest, 'Exact tag/published source comparison changed')
                        bindings[key + '/' + relative] = digest
                    row['source_identity_limit'] = 'No published VCS metadata; exact official tag commit matches all collected published source files, not proof of publisher build history'
                else:
                    vcs_path = base / '.cargo_vcs_info.json'
                    vcs_raw = read(vcs_path)
                    vcs = json.loads(vcs_raw)
                    require(sha(vcs_raw) == crate['vcs_info_sha256'] and vcs['git']['sha1'] == upstream['revision'], 'Supplement differs from published crate VCS identity')
                    require(vcs.get('path_in_vcs', '') == crate['path_in_vcs'], 'Supplement crate workspace path mismatch')
                    bindings[key + '/.cargo_vcs_info.json'] = sha(vcs_raw)
                require(package['repository'].removesuffix('.git') == upstream['repository'], 'Supplement repository mismatch')
                row['upstream_revision'] = upstream['revision']
                if upstream.get('notice_limitation'):
                    row['notice_limitation'] = upstream['notice_limitation']
                for notice in upstream['notices']:
                    item = document(root / 'native/third-party/release-notices' / notice['file'], notice['url'])
                    row['notices'].append(item)
                for standard in supplement_manifest.get('standard_license_texts', []):
                    if key in standard['declared_for']:
                        path = root / 'native/third-party/release-notices' / standard['file']
                        require(sha(read(path)) == standard['sha256'], 'Standard license text changed')
                        row['notices'].append(document(path, standard['url']))
            if not row['notices']:
                gaps.append({'package': key, 'license_expression': row['license_expression'], 'reason': 'No standalone notice text in published source or exact-revision supplement'})
        if row['first_party'] and not row['license_expression']:
            row['license_status'] = 'First-party private unpublished package; no license declaration, no license inferred'
        rows.append(row)
    document(root / 'native/crates/kithscope-app/assets/icons/LICENSE', 'kithscope-bundled/Lucide-LICENSE')
    document(nsh / 'KITHSCOPE-PROVENANCE.json', 'kithscope-bundled/NSH-KITHSCOPE-PROVENANCE.json')
    bindings['native/scripts/collect-release-notices.py'] = sha(read(Path(__file__)))
    bindings['native/Cargo.lock'] = sha(lock_bytes)
    bindings['native/rust-toolchain.toml'] = sha(read(root / 'native/rust-toolchain.toml'))
    bindings['native/third-party/release-notices/SUPPLEMENTS.json'] = sha(read(root / 'native/third-party/release-notices/SUPPLEMENTS.json'))
    icon_files = sorted((root / 'native/crates/kithscope-app/assets/icons').glob('*.svg'))
    icon_bindings = {path.name: sha(read(path)) for path in icon_files}
    inventory = {'schema': 1, 'target': target, 'root_package': 'kithscope-app', 'scope': 'Actual selected normal/build graph; includes build-time crates, not a claim every source component is linked',
                 'legal_status': 'Factual license metadata and source notices, not legal certification or a newly granted license',
                 'external_helm': 'Optional explicitly selected checksum-reviewed tool; not bundled',
                 'selection': 'Production cargo tree authoritative; dev/other-workspace feature-unified metadata is projected onto that tree',
                 'commands': [metadata_args, tree_args], 'production_tree_sha256': sha(tree_raw.replace(str(root).encode(), b'<workspace>')),
                 'packages': rows, 'notice_documents': [notices[k] for k in sorted(notices)], 'input_bindings': dict(sorted(bindings.items())),
                 'first_party_without_license_declaration': [r['name'] + '@' + r['version'] for r in rows if r['first_party'] and not r['license_expression']], 'reviewed_upstream_notice_omissions': [{'package': r['name'] + '@' + r['version'], 'limitation': r['notice_limitation']} for r in rows if r.get('notice_limitation')],
                 'nsh': provenance, 'bundled_assets': {'lucide': {'license_origin': 'kithscope-bundled/Lucide-LICENSE', 'version': None, 'version_limit': 'No upstream version asserted; exact checked-in SVG/license bytes are bound', 'svg_sha256': icon_bindings}, 'quickjs': {'crate': 'quickjs-jit-sys', 'engine_path_in_checksum_bound_crate': 'quickjs/', 'license_path': 'quickjs/LICENSE', 'identity_limit': 'Published crate archive/VCS and original engine copyright text; no unverified submodule commit inferred'}}, 'unresolved_notice_texts': gaps,
                 'limits': 'Conservative source notice collection may include inactive vendored components; no universal legal/linkage assertion'}
    files['PRODUCTION-DEPENDENCIES.txt'] = tree_raw.replace(str(root).encode(), b'<workspace>')
    files['DEPENDENCY-INVENTORY.json'] = canonical(inventory)
    lines = ['Kithscope third-party notices', '', inventory['legal_status'], inventory['scope'], '',
             'NSH/QuickJS are intentional production dependencies. Lucide attribution is included.',
             'Optional Helm is external and is not bundled.', 'See DEPENDENCY-INVENTORY.json for exact package/source/checksum/text bindings.', '']
    for row in rows:
        lines += [row['name'] + ' ' + row['version'] + ' | ' + (row['license_expression'] or row.get('license_status', 'declared license file')),
                  'Repository: ' + (row['repository'] or '(not declared)')]
        lines += ['Notice: ' + n['bundled_file'] + ' | ' + n['origin'] + ' | SHA256 ' + n['sha256'] for n in row['notices']]
    lines += ['', 'Reviewed upstream omissions (original declarations and official standard texts included):'] + [g['package'] + ': ' + g['limitation'] for g in inventory['reviewed_upstream_notice_omissions']]
    if gaps:
        lines += ['', 'UNRESOLVED STANDALONE NOTICE TEXTS (license metadata remains factual):'] + [g['package'] + ': ' + g['reason'] for g in gaps]
    lines += ['', 'Bundled asset/provenance documents:'] + [n['origin'] + ' | ' + n['bundled_file'] + ' | SHA256 ' + n['sha256'] for n in inventory['notice_documents'] if n['origin'].startswith('kithscope-bundled/')]
    lines += ['', 'Bundled Lucide/NSH provenance and all collected original notice texts follow as separate hash-named files.']
    files['THIRD-PARTY-NOTICES.txt'] = ('\n'.join(lines) + '\n').encode()
    return inventory, files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output-dir', required=True, type=Path)
    parser.add_argument('--target', default=TARGET)
    parser.add_argument('--source-root', type=Path, default=Path(__file__).resolve().parents[2])
    args = parser.parse_args()
    root = args.source_root.resolve()
    require(not args.output_dir.exists(), 'Choose a fresh notices directory; preserve prior evidence')
    inventory, files = collect(root, args.target)
    require(not inventory['unresolved_notice_texts'], f"Missing notices: {inventory['unresolved_notice_texts']}")
    args.output_dir.mkdir(parents=True, mode=0o700)
    for name, data in sorted(files.items()):
        path = args.output_dir / name
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open('xb') as handle:
            handle.write(data)
    print(json.dumps({'packages': len(inventory['packages']), 'documents': len(inventory['notice_documents']),
                      'inventory_sha256': sha(files['DEPENDENCY-INVENTORY.json']), 'first_party_without_license_declaration': inventory['first_party_without_license_declaration'], 'reviewed_upstream_notice_omissions': inventory['reviewed_upstream_notice_omissions'], 'unresolved_notice_texts': inventory['unresolved_notice_texts']}, sort_keys=True))


if __name__ == '__main__':
    main()
