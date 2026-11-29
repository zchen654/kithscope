#!/usr/bin/env python3
"""Offline provider overlays. Never invokes Docker, Kubernetes or an installer.

Official source bytes must match the pre-reviewed pins before safe YAML parsing.
Ruby/Psych is already installed; it is a development tool, not an app dependency.
"""
import argparse
import copy
import hashlib
import json
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parent
PRIMARY_UUID = '8221c5d1-9a58-48c5-98ad-1c7771b5cbae'
OWNER, LAB = 'kithscope.test/owner', 'non-ui-20261107'
SOURCES = {
    'metrics-server': ('metrics-server-v0.9.1.yaml', 'https://github.com/kubernetes-sigs/metrics-server/releases/download/v0.9.1/components.yaml', '3c7f57cdbee0f57fb0259a150e8f6d6cb4f29d72d1aa5dce8803151dd6d4c2a1'),
    'argocd-core': ('argocd-core-v3.6.1.yaml', 'https://raw.githubusercontent.com/argoproj/argo-cd/v3.6.1/manifests/core-install.yaml', '0b38189d6e1fd76ef5c3db10355026c48a02020d82bf21a1a1b5ab16dffe4f3c'),
    'flux': ('flux-v2.10.0.yaml', 'https://github.com/fluxcd/flux2/releases/download/v2.10.0/install.yaml', 'a8c838ccd9be5d30eba9df87cd229b7c4eb80c0049fba1bc3b9840829f267f28'),
}
IMAGES = {
    'registry.k8s.io/metrics-server/metrics-server:v0.9.1': 'registry.k8s.io/metrics-server/metrics-server@sha256:9b0ba1926e1d3089673f45461c3c1416109dea33b3ba3434048defd380df329b',
    'quay.io/prometheus/prometheus:v3.16.0': 'quay.io/prometheus/prometheus@sha256:9332054523223e2ddc18d8101799d54a4a8d823b030c53216f063a6c117773cd',
    'quay.io/argoproj/argocd:v3.6.1': 'quay.io/argoproj/argocd@sha256:296e3d74f449b2ce45265613fcb68c18ed7366488360c8ea32f5f2a93d2e5c54',
    'public.ecr.aws/docker/library/redis:8.10.1-alpine': 'public.ecr.aws/docker/library/redis@sha256:ef216d85ec44f4fdf7c0e6df2d1757a4734ed32fbb278cabd3181b5a27353b79',
    'ghcr.io/fluxcd/source-controller:v1.10.1': 'ghcr.io/fluxcd/source-controller@sha256:611b6bca3eae95bcff471414d1fb14a4ab83d7f14e609cccef2bd389c121f37e',
    'ghcr.io/fluxcd/kustomize-controller:v1.10.1': 'ghcr.io/fluxcd/kustomize-controller@sha256:37db29b25dae35b881a5e064acedb0cc954442da453a39eaa0eab7a90dbecc4e',
    'ghcr.io/fluxcd/helm-controller:v1.7.1': 'ghcr.io/fluxcd/helm-controller@sha256:54526cc6ed1202d71d44c310676448065664f3255ad671d9a69ac26f904e617a',
}
SELECTED_FLUX = {'source-controller', 'kustomize-controller', 'helm-controller'}
FLUX_GROUPS = {'source.toolkit.fluxcd.io', 'kustomize.toolkit.fluxcd.io', 'helm.toolkit.fluxcd.io'}
CLUSTER_KINDS = {'CustomResourceDefinition', 'ClusterRole', 'ClusterRoleBinding', 'APIService', 'Namespace'}


def require(value, message):
    if not value:
        raise RuntimeError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def yaml_parse(data):
    result = subprocess.run(['ruby', '-ryaml', '-rjson', '-e', 'puts JSON.generate(Psych.safe_load_stream(STDIN.read,aliases:false).compact)'], input=data, capture_output=True, timeout=60)
    require(result.returncode == 0, 'existing Ruby/Psych safe YAML parser failed')
    return json.loads(result.stdout)


def yaml_dump(objects):
    result = subprocess.run(['ruby', '-ryaml', '-rjson', '-e', 'STDOUT.write(Psych.dump_stream(*JSON.parse(STDIN.read)))'], input=json.dumps(objects).encode(), capture_output=True, timeout=60)
    require(result.returncode == 0, 'existing Ruby/Psych YAML writer failed')
    return result.stdout


def load_source(provider):
    name, _, expected = SOURCES[provider]
    path = HERE / 'upstream' / name
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 16 * 1024 * 1024, 'invalid pinned source file')
    data = path.read_bytes()
    require(sha(data) == expected, 'upstream digest mismatch before parsing: ' + name)
    objects = yaml_parse(data)
    require(all(isinstance(obj, dict) and obj.get('kind') and obj.get('metadata', {}).get('name') for obj in objects), 'invalid upstream object')
    return objects


def identity(obj):
    return dict(apiVersion=obj['apiVersion'], kind=obj['kind'], namespace=obj['metadata'].get('namespace'), name=obj['metadata']['name'])


def key(obj):
    item = identity(obj)
    return '/'.join((item['apiVersion'], item['kind'], item['namespace'] or '-', item['name']))


def labels(owner):
    return {OWNER: owner, 'kithscope.test/lab': LAB}


def namespace(name, owner):
    return dict(apiVersion='v1', kind='Namespace', metadata=dict(name=name, labels=labels(owner)))


def resources(cpu, memory, cpu_limit, memory_limit, storage='512Mi'):
    return dict(requests={'cpu': cpu, 'memory': memory, 'ephemeral-storage': '32Mi'},
                limits={'cpu': cpu_limit, 'memory': memory_limit, 'ephemeral-storage': storage})


def workload_bounds(obj, owner, provider):
    spec = obj['spec']
    spec['replicas'] = 1
    pod = spec['template']['spec']
    spec['template'].setdefault('metadata', {}).setdefault('labels', {}).update(labels(owner))
    pod.pop('priorityClassName', None)
    for container in pod.get('containers', []) + pod.get('initContainers', []):
        image = container['image']
        require(image in IMAGES, 'unreviewed container image: ' + image)
        container['image'] = IMAGES[image]
        container['imagePullPolicy'] = 'IfNotPresent'
        name = obj['metadata']['name']
        if provider == 'metrics-server':
            budget = resources('100m', '200Mi', '300m', '400Mi', '128Mi')
        elif provider == 'flux':
            budget = resources('100m', '64Mi', '500m', '256Mi', '768Mi' if name == 'source-controller' else '256Mi')
            container['args'] = [arg for arg in container.get('args', []) if not arg.startswith(('--events-addr=', '--concurrent='))] + ['--concurrent=2']
            if name == 'kustomize-controller':
                container['args'] = [arg for arg in container['args'] if not arg.startswith('--concurrent-ssa=')] + ['--concurrent-ssa=2']
        elif container in pod.get('initContainers', []):
            budget = resources('50m', '64Mi', '250m', '256Mi')
        elif name == 'argocd-application-controller':
            budget = resources('100m', '256Mi', '1000m', '768Mi')
        elif name == 'argocd-repo-server':
            budget = resources('100m', '128Mi', '500m', '512Mi', '1024Mi')
        else:
            budget = resources('50m', '64Mi', '250m', '128Mi', '128Mi')
            if name == 'argocd-redis':
                container['args'] += ['--maxmemory', '64mb', '--maxmemory-policy', 'allkeys-lru']
        container['resources'] = budget
    for volume in pod.get('volumes', []):
        if 'emptyDir' in volume:
            limit = '512Mi' if provider == 'flux' and volume['name'] == 'data' else ('256Mi' if volume['name'] == 'var-files' else '128Mi')
            if provider == 'metrics-server':
                limit = '64Mi'
            volume['emptyDir']['sizeLimit'] = limit


def metrics(owner, insecure=False):
    objects = copy.deepcopy(load_source('metrics-server'))
    for obj in objects:
        obj['metadata'].setdefault('labels', {}).update(labels(owner))
        if obj['kind'] == 'Deployment':
            workload_bounds(obj, owner, 'metrics-server')
            if insecure:
                obj['spec']['template']['spec']['containers'][0]['args'].append('--kubelet-insecure-tls')
    return objects


def argo(owner):
    objects = []
    for obj in copy.deepcopy(load_source('argocd-core')):
        if 'applicationset' in obj['metadata']['name']:
            continue
        if obj['kind'] not in CLUSTER_KINDS:
            obj['metadata']['namespace'] = 'argocd'
        obj['metadata'].setdefault('labels', {}).update(labels(owner))
        for subject in obj.get('subjects', []):
            if subject.get('kind') == 'ServiceAccount':
                subject['namespace'] = 'argocd'
        for rule in obj.get('rules', []):
            if 'argoproj.io' in rule.get('apiGroups', []):
                rule['resources'] = [item for item in rule.get('resources', []) if not item.startswith('applicationsets')]
        if obj['kind'] in ('Deployment', 'StatefulSet'):
            workload_bounds(obj, owner, 'argocd-core')
        if obj['metadata']['name'] == 'argocd-cmd-params-cm':
            obj.setdefault('data', {}).update({'reposerver.parallelism.limit': '2', 'reposerver.git.lsremote.parallelism.limit': '2', 'controller.status.processors': '2', 'controller.operation.processors': '1', 'controller.kubectl.parallelism.limit': '2'})
        objects.append(obj)
    objects.insert(0, namespace('argocd', owner))
    objects.append(dict(apiVersion='argoproj.io/v1alpha1', kind='AppProject', metadata=dict(name='kithscope-non-ui-lab', namespace='argocd', labels=labels(owner)),
                        spec=dict(description='Only an explicitly selected local lab source and ConfigMap destination; sources are initially denied.', sourceRepos=[],
                                  sourceNamespaces=['argocd'], destinations=[dict(server='https://kubernetes.default.svc', namespace='kithscope-gitops')],
                                  clusterResourceWhitelist=[], namespaceResourceWhitelist=[dict(group='', kind='ConfigMap')], orphanedResources=dict(warn=True))))
    return objects


def flux(owner):
    objects = []
    for obj in copy.deepcopy(load_source('flux')):
        kind, name = obj['kind'], obj['metadata']['name']
        if kind == 'ResourceQuota':
            continue
        if kind == 'CustomResourceDefinition' and obj['spec']['group'] not in FLUX_GROUPS:
            continue
        if kind in ('ServiceAccount', 'Deployment') and name not in SELECTED_FLUX:
            continue
        if kind == 'Service' and name != 'source-controller':
            continue
        if kind == 'NetworkPolicy' and name not in ('allow-egress', 'allow-scraping'):
            continue
        if kind == 'ClusterRoleBinding':
            obj['subjects'] = [subject for subject in obj.get('subjects', []) if subject.get('name') in SELECTED_FLUX and subject.get('namespace') == 'flux-system']
            require(obj['subjects'], 'shared Flux binding lost all selected subjects')
        if kind == 'ClusterRole':
            rules = []
            for rule in obj.get('rules', []):
                groups = rule.get('apiGroups', [])
                if groups and any(group.endswith('toolkit.fluxcd.io') or group == 'source.extensions.fluxcd.io' for group in groups):
                    rule['apiGroups'] = [group for group in groups if group in FLUX_GROUPS]
                    if not rule['apiGroups']:
                        continue
                rules.append(rule)
            obj['rules'] = rules
        obj['metadata'].setdefault('labels', {}).update(labels(owner))
        if kind == 'Deployment':
            workload_bounds(obj, owner, 'flux')
        objects.append(obj)
    return objects


def prometheus(owner):
    meta = lambda name: dict(name=name, namespace='kithscope-prometheus', labels=dict(labels(owner), app='kithscope-prometheus'))
    config = 'global:\n  scrape_interval: 15s\n  evaluation_interval: 15s\nscrape_configs:\n  - job_name: prometheus\n    static_configs:\n      - targets: ["127.0.0.1:9090"]\n'
    pod = dict(automountServiceAccountToken=False, securityContext=dict(runAsNonRoot=True, runAsUser=65534, fsGroup=65534, seccompProfile=dict(type='RuntimeDefault')),
               containers=[dict(name='prometheus', image=IMAGES['quay.io/prometheus/prometheus:v3.16.0'], imagePullPolicy='IfNotPresent',
                                args=['--config.file=/etc/prometheus/prometheus.yml', '--storage.tsdb.path=/prometheus', '--storage.tsdb.retention.time=1h', '--storage.tsdb.retention.size=128MB', '--storage.tsdb.wal-segment-size=16MB', '--query.max-concurrency=2', '--query.timeout=15s', '--query.max-samples=100000', '--web.listen-address=:9090'],
                                ports=[dict(name='http', containerPort=9090)], resources=resources('100m', '192Mi', '500m', '512Mi', '640Mi'),
                                securityContext=dict(allowPrivilegeEscalation=False, readOnlyRootFilesystem=True, capabilities=dict(drop=['ALL'])),
                                readinessProbe=dict(httpGet=dict(path='/-/ready', port='http')), livenessProbe=dict(httpGet=dict(path='/-/healthy', port='http')),
                                volumeMounts=[dict(name='config', mountPath='/etc/prometheus', readOnly=True), dict(name='data', mountPath='/prometheus')])],
               volumes=[dict(name='config', configMap=dict(name='prometheus')), dict(name='data', emptyDir=dict(sizeLimit='512Mi'))])
    return [namespace('kithscope-prometheus', owner), dict(apiVersion='v1', kind='ConfigMap', metadata=meta('prometheus'), data={'prometheus.yml': config}),
            dict(apiVersion='apps/v1', kind='Deployment', metadata=meta('prometheus'), spec=dict(replicas=1, selector=dict(matchLabels=dict(app='kithscope-prometheus')), template=dict(metadata=dict(labels=dict(labels(owner), app='kithscope-prometheus')), spec=pod))),
            dict(apiVersion='v1', kind='Service', metadata=meta('prometheus'), spec=dict(type='ClusterIP', selector=dict(app='kithscope-prometheus'), ports=[dict(name='http', port=9090, targetPort='http')]))]


def validate(objects, owner):
    require(owner == PRIMARY_UUID, 'only the approved primary UUID can receive providers')
    require(len(objects) == len({key(obj) for obj in objects}), 'duplicate rendered resource identity')
    for obj in objects:
        require(obj['metadata'].get('labels', {}).get(OWNER) == owner, 'provider owner label missing')
        require(not any(field in obj['metadata'] for field in ('uid', 'resourceVersion', 'managedFields')), 'rendered server identity must never be fabricated')
        if obj['kind'] == 'Service':
            require(obj['spec'].get('type', 'ClusterIP') == 'ClusterIP' and not obj['spec'].get('externalIPs'), 'provider service exposes a public endpoint')
            require(all(not port.get('nodePort') for port in obj['spec'].get('ports', [])), 'provider NodePort forbidden')
        if obj['kind'] in ('Deployment', 'StatefulSet'):
            require(obj['spec'].get('replicas') == 1, 'provider replica bound changed')
            pod = obj['spec']['template']['spec']
            require(not any(pod.get(field) for field in ('hostNetwork', 'hostPID', 'hostIPC')), 'provider host namespaces forbidden')
            require('priorityClassName' not in pod, 'provider must not preempt system pods')
            for volume in pod.get('volumes', []):
                require('hostPath' not in volume and 'persistentVolumeClaim' not in volume, 'provider host/persistent volume forbidden')
                require('emptyDir' not in volume or bool(volume['emptyDir'].get('sizeLimit')), 'provider emptyDir needs explicit bound')
            for container in pod.get('containers', []) + pod.get('initContainers', []):
                require(container.get('image') in IMAGES.values() and re.search(r'@sha256:[0-9a-f]{64}$', container['image']), 'provider image is not exactly reviewed')
                require(all(not port.get('hostPort') for port in container.get('ports', [])), 'provider host port forbidden')
                require(set(container.get('resources', {}).get('requests', {})) == {'cpu', 'memory', 'ephemeral-storage'}
                        and set(container['resources'].get('limits', {})) == {'cpu', 'memory', 'ephemeral-storage'}, 'provider requests/limits must be finite and explicit')
                def quantity(value, field):
                    require(isinstance(value, str), 'provider resource quantity is not finite')
                    found = re.fullmatch(r'([1-9][0-9]*)(m|Mi|Gi)?', value)
                    require(found is not None, 'provider resource quantity is not finite')
                    number, unit = int(found[1]), found[2]
                    require((field == 'cpu' and unit in (None, 'm')) or (field != 'cpu' and unit in ('Mi', 'Gi')), 'provider resource unit not allowed')
                    return number * (1000 if field == 'cpu' and unit is None else (1024 if unit == 'Gi' else 1))
                for field, ceiling in (('cpu', 1000), ('memory', 768), ('ephemeral-storage', 1024)):
                    request = quantity(container['resources']['requests'][field], field)
                    limit = quantity(container['resources']['limits'][field], field)
                    require(request <= limit <= ceiling, 'provider resource exceeds reviewed fixture ceiling')


def differences(before, after, pointer=''):
    if before == after:
        return []
    if isinstance(before, dict) and isinstance(after, dict):
        changes = []
        for field in sorted(before.keys() | after.keys()):
            path = pointer + '/' + field.replace('~', '~0').replace('/', '~1')
            if field not in before:
                changes.append(dict(path=path, operation='add', value=after[field]))
            elif field not in after:
                changes.append(dict(path=path, operation='remove', previous=before[field]))
            else:
                changes += differences(before[field], after[field], path)
        return changes
    if isinstance(before, list) and isinstance(after, list) and len(before) == len(after):
        return [item for index, pair in enumerate(zip(before, after)) for item in differences(*pair, pointer + '/' + str(index))]
    return [dict(path=pointer, operation='replace', previous=before, value=after)]


def render(owner, destination):
    require(owner == PRIMARY_UUID, 'only the approved primary UUID can receive providers')
    argo_objects = argo(owner)
    stages = {'01-metrics-server': ('metrics-server', metrics(owner)), '01-metrics-server-kind-insecure-kubelet': ('metrics-server', metrics(owner, True)),
              '02-prometheus': (None, prometheus(owner)), '03-argocd-core': ('argocd-core', [obj for obj in argo_objects if obj['kind'] != 'AppProject']),
              '03-argocd-project': (None, [obj for obj in argo_objects if obj['kind'] == 'AppProject']), '04-flux': ('flux', flux(owner))}
    destination.mkdir(parents=True, exist_ok=True)
    index = dict(owner_uuid=owner, lab=LAB, applied=False, renderer='Python stdlib + existing Ruby/Psych safe_load_stream; no Kubernetes installer', images=IMAGES,
                 upstream={provider: dict(file='upstream/' + value[0], url=value[1], sha256=value[2], bytes=(HERE / 'upstream' / value[0]).stat().st_size) for provider, value in SOURCES.items()}, stages={})
    runtime = subprocess.run(['ruby', '-ryaml', '-rjson', '-e', 'puts JSON.generate({ruby:RUBY_VERSION,psych:Psych::VERSION})'], capture_output=True, check=True, timeout=10)
    index['yaml_runtime'] = json.loads(runtime.stdout)
    for stage, (provider, objects) in stages.items():
        validate(objects, owner)
        before = load_source(provider) if provider else []
        # Argo's upstream namespace-less objects are matched by kind/name, then
        # every exact namespace/subject/selector/config difference is recorded.
        originals = {(obj['apiVersion'], obj['kind'], obj['metadata']['name']): obj for obj in before}
        selected = {(obj['apiVersion'], obj['kind'], obj['metadata']['name']) for obj in objects}
        patches = []
        added = []
        for obj in objects:
            original = originals.get((obj['apiVersion'], obj['kind'], obj['metadata']['name']))
            if original:
                patches.append(dict(object=identity(obj), changes=differences(original, obj)))
            else:
                added.append(identity(obj))
        data = yaml_dump(objects)
        require(yaml_parse(data) == objects, 'rendered YAML failed semantic round trip')
        filename = stage + '.yaml'
        path = destination / filename
        if stage.endswith('insecure-kubelet'):
            path = destination / 'alternatives' / filename
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        index['stages'][stage] = dict(file=str(path.relative_to(HERE)) if path.is_relative_to(HERE) else str(path), sha256=sha(data), bytes=len(data),
                                     object_count=len(objects), objects=[identity(obj) for obj in objects], added=added,
                                     removed=[identity(obj) for obj in before if (obj['apiVersion'], obj['kind'], obj['metadata']['name']) not in selected], patches=patches,
                                     tls_limit='Lab-only metrics-server to kubelet verification bypass explicitly enabled; Kithscope TLS unchanged' if stage.endswith('insecure-kubelet') else None)
    (HERE / 'SOURCE_INDEX.json').write_text(json.dumps(index, indent=2) + '\n')
    return index


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--owner-uuid', required=True)
    parser.add_argument('--output-directory', type=Path, default=HERE / 'rendered')
    args = parser.parse_args()
    result = render(args.owner_uuid, args.output_directory.resolve())
    print(json.dumps({stage: dict(objects=value['object_count'], sha256=value['sha256']) for stage, value in result['stages'].items()}))


if __name__ == '__main__':
    main()
