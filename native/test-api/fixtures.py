"""Small Kubernetes-shaped synthetic inspection data. Never cluster-derived."""
from copy import deepcopy

NS = 'kithscope-lab'
TIME = '2026-11-03T10:00:00Z'


def metadata(name, uid=None, **extra):
    return dict(name=name, namespace=NS, uid=uid or 'synthetic-' + name,
                resourceVersion='opaque-fixture-v1', creationTimestamp=TIME, **extra)


def owner(kind, name):
    return dict(apiVersion='apps/v1', kind=kind, name=name, uid='synthetic-' + name,
                controller=True, blockOwnerDeletion=True)


def deployment(name):
    ready = name == 'healthy'
    return dict(apiVersion='apps/v1', kind='Deployment', metadata=metadata(name),
                spec=dict(replicas=1, selector=dict(matchLabels=dict(app=name)),
                          template=dict(metadata=dict(labels=dict(app=name)), spec=dict(containers=[dict(name='app', image='synthetic.invalid/fixture:v1')]))),
                status=dict(replicas=1, readyReplicas=int(ready), availableReplicas=int(ready), updatedReplicas=1,
                            conditions=[dict(type='Available', status='True' if ready else 'False', reason='MinimumReplicasAvailable' if ready else 'MinimumReplicasUnavailable', message='Synthetic fixture deployment readiness', lastTransitionTime=TIME)]))


def pod(name):
    crashing = name == 'crashing-pod'
    pending = name == 'pending'
    app = 'crashing' if crashing else 'healthy' if name == 'healthy-pod' else name
    containers = [dict(name='app', image='synthetic.invalid/fixture:v1')]
    if name == 'healthy-pod':
        containers.append(dict(name='sidecar', image='synthetic.invalid/sidecar:v1'))
    meta = metadata(name, labels=dict(app=app))
    if name.endswith('-pod'):
        meta['ownerReferences'] = [owner('ReplicaSet', app + '-rs')]
    statuses = []
    for c in containers:
        state = dict(waiting=dict(reason='CrashLoopBackOff', message='Synthetic exit 42 fixture')) if crashing else dict(running=dict(startedAt=TIME))
        statuses.append(dict(name=c['name'], image=c['image'], imageID='synthetic-image', containerID='synthetic://' + c['name'], ready=not crashing, started=not crashing, restartCount=3 if crashing else 0, state=state,
                             lastState=dict(terminated=dict(exitCode=42, reason='Error', message='Synthetic failure', startedAt=TIME, finishedAt=TIME)) if crashing else {}))
    return dict(apiVersion='v1', kind='Pod', metadata=meta, spec=dict(containers=containers, nodeName=None if pending else 'synthetic-node', restartPolicy='Always'),
                status=dict(phase='Pending' if pending else 'Running', podIP=None if pending else '192.0.2.10',
                            conditions=[dict(type='PodScheduled', status='False' if pending else 'True', reason='Unschedulable' if pending else 'Scheduled', message='Synthetic unmatched node selector' if pending else 'Synthetic scheduling', lastTransitionTime=TIME),
                                        dict(type='Ready', status='False' if crashing or pending else 'True', reason='ContainersNotReady' if crashing or pending else 'ContainersReady', lastTransitionTime=TIME)],
                            containerStatuses=[] if pending else statuses))


def objects(resource):
    if resource == 'namespaces':
        return [dict(apiVersion='v1', kind='Namespace', metadata=dict(name=n, uid='synthetic-ns-' + n, resourceVersion='opaque-fixture-v1')) for n in (NS, 'empty')]
    if resource == 'pods':
        return [pod(n) for n in ('healthy-pod', 'crashing-pod', 'pending', 'same-name')]
    if resource == 'deployments':
        return [deployment(n) for n in ('healthy', 'crashing')]
    if resource == 'replicasets':
        return [dict(apiVersion='apps/v1', kind='ReplicaSet', metadata=metadata(n + '-rs', ownerReferences=[owner('Deployment', n)]), spec=deepcopy(deployment(n)['spec'])) for n in ('healthy', 'crashing')]
    if resource == 'events':
        return [dict(apiVersion='v1', kind='Event', metadata=metadata('failure-event'), involvedObject=dict(apiVersion='v1', kind='Pod', namespace=NS, name='crashing-pod', uid='synthetic-crashing-pod'), reason='BackOff', message='Synthetic fixture: container exits with code 42', type='Warning', count=3, firstTimestamp=TIME, lastTimestamp=TIME, source=dict(component='synthetic-kubelet')),
                dict(apiVersion='v1', kind='Event', metadata=metadata('pending-event'), involvedObject=dict(apiVersion='v1', kind='Pod', namespace=NS, name='pending', uid='synthetic-pending'), reason='FailedScheduling', message='Synthetic fixture: no matching node', type='Warning', count=1, firstTimestamp=TIME, lastTimestamp=TIME, source=dict(component='synthetic-scheduler'))]
    return []
