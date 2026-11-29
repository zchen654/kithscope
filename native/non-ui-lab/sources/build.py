#!/usr/bin/env python3
"""Build only tiny owned source assets; never invokes Docker or Kubernetes.

Root runs this into a fresh ignored private artifact after reviewing the sources.
Both Git commits/objects exist initially; the live ref is a separate ConfigMap.
"""
import argparse
import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OWNER = '8221c5d1-9a58-48c5-98ad-1c7771b5cbae'
IMAGE = 'docker.io/library/rust@sha256:e566673f94ee3013baae79d08125b5ca1e66e9be2db8d4e07f2e4f81b5b99807'
NAMESPACE = 'kithscope-nonui-source'
SERVICE = 'kithscope-owned-source'
BASE_URL = 'http://kithscope-owned-source.kithscope-nonui-source.svc.cluster.local:8080'
GIT_CONFIG = '[core]\nrepositoryformatversion = 0\nbare = true\n[http]\nuploadpack = true\nreceivepack = false\n'
HEAD = 'ref: refs/heads/main\n'


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def labels():
    return {'kithscope.test/owner': OWNER, 'kithscope.test/lab': 'non-ui-20261107', 'kithscope.test/source': 'git-and-chart'}


def metadata(name, namespace=NAMESPACE):
    result = dict(name=name, labels=labels())
    if namespace:
        result['namespace'] = namespace
    return result


def git(repository, *args, data=None):
    environment = dict(PATH='/usr/bin:/bin', HOME=str(repository.parent), LANG='C', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_SYSTEM='/dev/null', GIT_CONFIG_GLOBAL='/dev/null',
                       GIT_AUTHOR_NAME='Kithscope Lab', GIT_AUTHOR_EMAIL='kithscope-lab@localhost', GIT_COMMITTER_NAME='Kithscope Lab', GIT_COMMITTER_EMAIL='kithscope-lab@localhost',
                       GIT_AUTHOR_DATE='2026-11-07T00:00:00+00:00', GIT_COMMITTER_DATE='2026-11-07T00:00:00+00:00')
    result = subprocess.run(['/usr/bin/git', '--git-dir=' + str(repository), *args], input=data, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
    require(result.returncode == 0 and len(result.stdout) <= 1024 * 1024 and len(result.stderr) <= 65536, 'owned source Git construction failed')
    return result.stdout.decode().strip()


def configmap(name, value):
    return dict(apiVersion='v1', kind='ConfigMap', metadata=metadata(name, 'kithscope-gitops'), data=dict(value=value))


def create_repository(root):
    repository = root / 'repo.git'
    git(repository, 'init', '--bare', '--object-format=sha1', str(repository))
    (repository / 'config').write_text(GIT_CONFIG)
    (repository / 'HEAD').write_text(HEAD)
    commits = []
    for value in ('one', 'two'):
        subtrees = []
        for folder, name in (('argo', 'kithscope-argo-proof'), ('flux', 'kithscope-flux-proof')):
            data = (json.dumps(configmap(name, value), sort_keys=True, indent=2) + '\n').encode()
            blob = git(repository, 'hash-object', '-w', '--stdin', data=data)
            tree = git(repository, 'mktree', data=f'100644 blob {blob}\tconfigmap.yaml\n'.encode())
            subtrees.append(f'040000 tree {tree}\t{folder}\n')
        tree = git(repository, 'mktree', data=''.join(subtrees).encode())
        args = ['commit-tree', tree, '-m', 'fixture ' + value]
        if commits:
            args += ['-p', commits[-1]]
        commits.append(git(repository, *args))
    git(repository, 'update-ref', 'refs/heads/main', commits[0])
    return repository, commits


def chart_bytes():
    files = {
        'kithscope-provider-fixture/Chart.yaml': b'apiVersion: v2\nname: kithscope-provider-fixture\nversion: 0.1.0\ntype: application\ndescription: One owned non-UI lab ConfigMap\n',
        'kithscope-provider-fixture/values.yaml': b'value: one\n',
        'kithscope-provider-fixture/templates/configmap.yaml': ('apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: kithscope-flux-helm-proof\n  namespace: {{ .Release.Namespace }}\n  labels:\n    kithscope.test/owner: "' + OWNER + '"\n    kithscope.test/lab: non-ui-20261107\ndata:\n  value: {{ .Values.value | quote }}\n').encode(),
    }
    buffer = io.BytesIO()
    with gzip.GzipFile(fileobj=buffer, mode='wb', filename='', mtime=0, compresslevel=9) as compressed:
        with tarfile.open(fileobj=compressed, mode='w', format=tarfile.USTAR_FORMAT) as archive:
            for path, data in sorted(files.items()):
                info = tarfile.TarInfo(path)
                info.size, info.mode, info.mtime = len(data), 0o644, 0
                info.uid = info.gid = 0
                info.uname = info.gname = ''
                archive.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def chart_index(digest):
    return ('apiVersion: v1\ngenerated: "2026-11-07T00:00:00Z"\nentries:\n  kithscope-provider-fixture:\n    - apiVersion: v2\n      name: kithscope-provider-fixture\n      version: 0.1.0\n      type: application\n      created: "2026-11-07T00:00:00Z"\n      digest: ' + digest + '\n      urls:\n        - kithscope-provider-fixture-0.1.0.tgz\n').encode()


def manifests(repository, commits, chart, index):
    objects = {}
    for path in sorted((repository / 'objects').glob('*/*')):
        if path.is_file() and len(path.parent.name) == 2 and len(path.name) == 38:
            objects['object-' + path.parent.name + '-' + path.name] = path.read_bytes()
    require(objects and sum(map(len, objects.values())) < 512 * 1024, 'owned Git object database exceeds fixture bound')
    git_data = {'repo-config': GIT_CONFIG, 'repo-head': HEAD, 'repo-description': 'Owned Kithscope non-UI fixture only\n'}
    repo_items = [dict(key=key, path='repo.git/' + name) for key, name in (('repo-config', 'config'), ('repo-head', 'HEAD'), ('repo-description', 'description'))]
    for key in objects:
        _, prefix, suffix = key.split('-', 2)
        repo_items.append(dict(key=key, path='repo.git/objects/' + prefix + '/' + suffix))
    source_cm = dict(apiVersion='v1', kind='ConfigMap', metadata=metadata('kithscope-owned-source-git'), immutable=True, data=git_data,
                     binaryData={key: base64.b64encode(data).decode() for key, data in objects.items()})
    ref_cm = dict(apiVersion='v1', kind='ConfigMap', metadata=metadata('kithscope-owned-source-ref'), data=dict(main=commits[0] + '\n'))
    static_cm = dict(apiVersion='v1', kind='ConfigMap', metadata=metadata('kithscope-owned-source-assets-v2'), immutable=True,
                     data={'server.py': (HERE / 'server.py').read_text(), 'index.yaml': index.decode()},
                     binaryData={'chart.tgz': base64.b64encode(chart).decode()})
    for cm in (source_cm, ref_cm, static_cm):
        require(len(json.dumps(cm).encode()) < 1024 * 1024, 'source ConfigMap exceeds Kubernetes1MiB bound')
    pod_labels = dict(labels(), app=SERVICE)
    pod = dict(automountServiceAccountToken=False,
               securityContext=dict(runAsNonRoot=True, runAsUser=65534, runAsGroup=65534, fsGroup=65534, seccompProfile=dict(type='RuntimeDefault')),
               containers=[dict(name='source', image=IMAGE, imagePullPolicy='IfNotPresent', command=['/usr/bin/python3', '/assets/server.py'], args=['--project-root=/fixtures', '--assets=/assets', '--temporary=/tmp', '--port=8080'],
                                ports=[dict(name='http', containerPort=8080)], resources=dict(requests={'cpu': '100m', 'memory': '128Mi', 'ephemeral-storage': '16Mi'}, limits={'cpu': '500m', 'memory': '256Mi', 'ephemeral-storage': '128Mi'}),
                                securityContext=dict(allowPrivilegeEscalation=False, readOnlyRootFilesystem=True, capabilities=dict(drop=['ALL'])),
                                volumeMounts=[dict(name='repository', mountPath='/fixtures', readOnly=True), dict(name='assets', mountPath='/assets', readOnly=True), dict(name='tmp', mountPath='/tmp')],
                                readinessProbe=dict(httpGet=dict(path='/healthz', port='http')), livenessProbe=dict(httpGet=dict(path='/healthz', port='http')))],
               volumes=[dict(name='repository', projected=dict(defaultMode=0o444, sources=[dict(configMap=dict(name='kithscope-owned-source-git', items=repo_items)), dict(configMap=dict(name='kithscope-owned-source-ref', items=[dict(key='main', path='repo.git/refs/heads/main')]))])),
                        dict(name='assets', configMap=dict(name='kithscope-owned-source-assets-v2', defaultMode=0o444, items=[dict(key='server.py', path='server.py'), dict(key='index.yaml', path='charts/index.yaml'), dict(key='chart.tgz', path='charts/kithscope-provider-fixture-0.1.0.tgz')])),
                        dict(name='tmp', emptyDir=dict(sizeLimit='64Mi'))])
    return [dict(apiVersion='v1', kind='Namespace', metadata=metadata(NAMESPACE, None)), dict(apiVersion='v1', kind='Namespace', metadata=metadata('kithscope-gitops', None)), source_cm, ref_cm, static_cm,
            dict(apiVersion='apps/v1', kind='Deployment', metadata=metadata(SERVICE), spec=dict(replicas=1, selector=dict(matchLabels=dict(app=SERVICE)), template=dict(metadata=dict(labels=pod_labels), spec=pod))),
            dict(apiVersion='v1', kind='Service', metadata=metadata(SERVICE), spec=dict(type='ClusterIP', selector=dict(app=SERVICE), ports=[dict(name='http', port=8080, targetPort='http')]))]


def write_assets(directory):
    require(directory.is_dir() and not any(directory.iterdir()) and not directory.is_symlink(), 'source artifact directory must be new and empty')
    directory.chmod(0o700)
    repository, commits = create_repository(directory)
    chart = chart_bytes()
    index = chart_index(sha(chart))
    assets = directory / 'assets/charts'
    assets.mkdir(parents=True)
    (assets / 'kithscope-provider-fixture-0.1.0.tgz').write_bytes(chart)
    (assets / 'index.yaml').write_bytes(index)
    rendered = manifests(repository, commits, chart, index)
    # Kubernetes accepts JSON as YAML; no additional parser/runtime is needed.
    manifest = ('\n---\n'.join(json.dumps(obj, indent=2) for obj in rendered) + '\n').encode()
    (directory / 'source.yaml').write_bytes(manifest)
    change = dict(namespace=NAMESPACE, name='kithscope-owned-source-ref', field='/data/main', before=commits[0] + '\n', after=commits[1] + '\n', guard='Root must test current ConfigMap UID/resourceVersion before replacing this one key; this is not an apply manifest.')
    (directory / 'ref-change.json').write_text(json.dumps(change, indent=2) + '\n')
    info = dict(owner_uuid=OWNER, image=IMAGE, applied=False, git_url=BASE_URL + '/repo.git', chart_url=BASE_URL + '/charts', commits=dict(one=commits[0], two=commits[1]),
                chart=dict(name='kithscope-provider-fixture', version='0.1.0', file='assets/charts/kithscope-provider-fixture-0.1.0.tgz', sha256=sha(chart), index_sha256=sha(index)),
                manifest=dict(file='source.yaml', bytes=len(manifest), sha256=sha(manifest), objects=[dict(kind=obj['kind'], name=obj['metadata']['name'], namespace=obj['metadata'].get('namespace')) for obj in rendered]),
                source_server_sha256=sha((HERE / 'server.py').read_bytes()), object_files={str(path.relative_to(repository)): sha(path.read_bytes()) for path in sorted((repository / 'objects').glob('*/*')) if path.is_file()},
                git_version=subprocess.run(['/usr/bin/git', '--version'], stdout=subprocess.PIPE, check=True, timeout=5).stdout.decode().strip())
    (directory / 'SOURCE_INDEX.json').write_text(json.dumps(info, indent=2) + '\n')
    for path in directory.rglob('*'):
        if path.is_file():
            path.chmod(0o600)
    return info


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    allowed = ROOT / 'native/artifacts/non-ui-source-20261107-v2'
    require(args.output.is_absolute() and args.output == allowed and args.output.resolve() == args.output and not args.output.exists() and not args.output.is_symlink(), 'select only the fresh dedicated ignored source artifact path')
    args.output.mkdir(mode=0o700)
    value = write_assets(args.output)
    print(json.dumps(dict(prepared=True, applied=False, commits=value['commits'], chart_sha256=value['chart']['sha256'], manifest_sha256=value['manifest']['sha256'])))


if __name__ == '__main__':
    main()
