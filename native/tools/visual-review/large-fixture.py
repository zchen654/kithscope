#!/usr/bin/env python3
"""Finite synthetic Large workload (performance plan): many Kubernetes-shaped Pods
across many namespaces, paginated lists, a watch that changes Pods at a steady
rate, Deployments and current metrics. Only task-owned loopback resources are
served; no kubeconfig of the user's is read.

    large-fixture.py --output native/artifacts/perf/large --pods 10000 --namespaces 500 --updates 100

Writes `selected.kubeconfig` (context `large`, or `--context`) once ready. `--demo`
dresses the same workload for the promo and README media: UUIDs, `ghcr.io/example`
images, an `otel-agent` sidecar, app logs that stream when followed, BackOff events
for the crashing Pods, and a few Pods at the top of the list restarting and
recovering so the list visibly changes while a `churn` file exists in the output
directory (removing it sends every churned Pod back up)."""
import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import signal
import subprocess
import sys
import time
import uuid

root = Path(__file__).resolve().parents[3]
parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument('--output', type=Path, required=True)
parser.add_argument('--seconds', type=int, default=1800)
parser.add_argument('--pods', type=int, default=10000)
parser.add_argument('--namespaces', type=int, default=500)
parser.add_argument('--updates', type=int, default=100, help='Pod changes per second on each watch')
parser.add_argument('--demo', action='store_true', help='realistic identities, logs, events and visible churn (promo)')
parser.add_argument('--context', default='large', help='the kubeconfig context name')
args = parser.parse_args()
state = args.output.resolve()
if (not state.is_relative_to(root/'native/artifacts') or state.exists() or not 1 <= args.seconds <= 3600
        or not 1 <= args.pods <= 50000 or not 1 <= args.namespaces <= 2000 or not 0 <= args.updates <= 1000):
    parser.error('Use a fresh task-owned artifact directory, a finite lifetime and bounded sizes.')
state.mkdir(mode=0o700, parents=True)
now = datetime.now(timezone.utc)
stamp = lambda minutes: (now-timedelta(minutes=minutes)).isoformat(timespec='seconds').replace('+00:00', 'Z')

namespaces = [f'team-{i:04d}' for i in range(args.namespaces)]
apps = ['checkout', 'payments', 'catalog', 'search', 'gateway', 'ledger', 'notify', 'session', 'inventory', 'billing']
# --demo: product areas in four regions, five workloads each, Kubernetes-style generated suffixes.
AREAS = ['ads', 'analytics', 'auth', 'billing', 'catalog', 'checkout', 'fraud', 'identity', 'inventory', 'ledger',
         'loyalty', 'media', 'messaging', 'notifications', 'orders', 'partners', 'payments', 'platform', 'pricing',
         'recommendations', 'reporting', 'returns', 'reviews', 'search', 'shipping', 'storefront', 'support', 'tax',
         'warehouse', 'experiments']
ROLES = ['api', 'worker', 'web', 'consumer', 'scheduler']
ALPHABET = 'bcdfghjklmnpqrstvwxz2456789'
# --demo: failures sit in a few workloads, as a bad rollout or a full node pool would.
BROKEN = {('auth-eu-west', 'auth-web'), ('checkout-us-east', 'checkout-api'), ('inventory-us-east', 'inventory-api'),
          ('ledger-ap-south', 'ledger-scheduler'), ('payments-eu-west', 'payments-worker'),
          ('search-us-west', 'search-consumer')}
STUCK = {('analytics-us-west', 'analytics-worker'), ('media-ap-south', 'media-consumer')}
if args.demo:
    namespaces = [f'{area}-{region}' for area in AREAS for region in ['us-east', 'us-west', 'eu-west', 'ap-south']]
uid = (lambda kind, key: str(uuid.uuid5(uuid.NAMESPACE_URL, f'kithscope-demo/{kind}/{key}'))) if args.demo \
    else (lambda kind, key: f'large-{kind}-{key}')
registry = 'ghcr.io/example' if args.demo else 'registry.example.invalid'
sidecar = 'otel-agent' if args.demo else 'telemetry'
digest = lambda key: hashlib.sha256(key.encode()).hexdigest()


def generated(key, length):
    value = int(hashlib.sha256(key.encode()).hexdigest(), 16)
    return ''.join(ALPHABET[(value >> (5 * k)) % len(ALPHABET)] for k in range(length))


def pod(i):
    ns = namespaces[i % len(namespaces)]
    app = apps[(i // len(namespaces)) % len(apps)]
    owner = f'{app}-{i % 7:x}f9c7b'
    name = f'{app}-{i % 7:x}f9c7b-{i:05d}'
    case = (i * 7 + i // len(namespaces)) % 50
    crash, pending = case == 0, case == 1
    if args.demo:
        app = f'{ns.split("-")[0]}-{ROLES[(i // len(namespaces)) % len(ROLES)]}'
        owner = f'{app}-{generated(ns + app, 10)}'
        name = f'{owner}-{generated(str(i), 5)}'
        crash, pending = (ns, app) in BROKEN, (ns, app) in STUCK
    containers = [dict(name=app, image=f'{registry}/{app}:2.{i % 9}.{i % 13}',
                       resources=dict(requests=dict(cpu='100m', memory='128Mi'), limits=dict(cpu='500m', memory='256Mi')),
                       ports=[dict(name='http', containerPort=8080, protocol='TCP')]),
                  dict(name=sidecar, image=f'{registry}/{sidecar}:1.4.0')]
    statuses = [dict(name=c['name'], image=c['image'],
                     imageID=f'{c["image"]}@sha256:{digest(c["image"])}' if args.demo else 'fixture',
                     containerID=f'containerd://{digest(name + c["name"])}' if args.demo else f'fixture://{name}/{c["name"]}',
                     ready=not crash, restartCount=7 if crash and c['name'] == app else 0,
                     state=dict(waiting=dict(reason='CrashLoopBackOff')) if crash and c['name'] == app
                     else dict(running=dict(startedAt=stamp(60 + i % 600))),
                     lastState=dict(terminated=dict(exitCode=1, reason='Error', finishedAt=stamp(2))) if crash and c['name'] == app else {})
                for c in containers]
    return dict(apiVersion='v1', kind='Pod', metadata=dict(
        name=name, namespace=ns, uid=uid('pod', f'{i:06d}'), resourceVersion='100', creationTimestamp=stamp(60 + i % 600),
        labels={'app.kubernetes.io/name': app, 'app.kubernetes.io/part-of': 'storefront' if args.demo else 'large-fixture',
                'pod-template-hash': owner.rsplit('-', 1)[1]},
        annotations={} if args.demo else {'synthetic.example.invalid/revision': str(i % 17),
                                          'synthetic.example.invalid/note': 'deterministic Large workload'},
        ownerReferences=[dict(apiVersion='apps/v1', kind='ReplicaSet', name=owner, uid=uid('rs', f'{ns}-{owner}'), controller=True)]),
        spec=dict(nodeName=f'worker-{i % 20:02d}', serviceAccountName='default', containers=containers),
        status=dict(phase='Pending' if pending else 'Running', qosClass='Burstable', podIP=f'10.{i // 65536 % 256}.{i // 256 % 256}.{i % 256}',
                    conditions=[dict(type=k, status='False' if (crash or pending) and k != 'PodScheduled' else 'True') for k in ['Ready', 'PodScheduled', 'ContainersReady']],
                    containerStatuses=[] if pending else statuses))


pods = [pod(i) for i in range(args.pods)]
(state/'large-pods.json').write_text(json.dumps(pods)+'\n')
deployments = [dict(apiVersion='apps/v1', kind='Deployment', metadata=dict(name=f'{apps[i % len(apps)]}-{i:03d}', namespace=namespaces[i % len(namespaces)],
                    uid=uid('deploy', f'{i:04d}'), resourceVersion='100', generation=1, creationTimestamp=stamp(900)),
                    spec=dict(replicas=3, selector=dict(matchLabels={'app.kubernetes.io/name': apps[i % len(apps)]}),
                              template=dict(metadata=dict(labels={'app.kubernetes.io/name': apps[i % len(apps)]}), spec=dict(containers=[dict(name='app', image=f'{registry}/app:1')]))),
                    status=dict(observedGeneration=1, replicas=3, readyReplicas=3 if i % 9 else 2, availableReplicas=3 if i % 9 else 2, updatedReplicas=3,
                                conditions=[dict(type='Available', status='True' if i % 9 else 'False',
                                                 reason='MinimumReplicasAvailable' if i % 9 else 'MinimumReplicasUnavailable'),
                                            dict(type='Progressing', status='True', reason='NewReplicaSetAvailable')]))
               for i in range(min(100, args.pods))]
if args.demo:
    # One Deployment and ReplicaSet per workload in each namespace, owning its Pods.
    owners = {}
    for p in pods:
        rs = p['metadata']['ownerReferences'][0]['name']
        owners.setdefault((p['metadata']['namespace'], rs), []).append(p)
    deployments, replicasets = [], []
    for (ns, rs), members in sorted(owners.items()):
        app = rs.rsplit('-', 1)[0]
        ready = sum(all(c.get('ready') for c in m['status'].get('containerStatuses', [])) and m['status']['containerStatuses'] != []
                    for m in members)
        ok = ready * 4 >= len(members) * 3  # maxUnavailable 25%
        status = dict(observedGeneration=1, replicas=len(members), readyReplicas=ready, availableReplicas=ready,
                      updatedReplicas=len(members))
        template = dict(metadata=dict(labels={'app.kubernetes.io/name': app}),
                        spec=dict(containers=[dict(name=app, image=members[0]['spec']['containers'][0]['image'])]))
        deployments.append(dict(apiVersion='apps/v1', kind='Deployment', metadata=dict(
            name=app, namespace=ns, uid=uid('deploy', f'{ns}/{app}'), resourceVersion='100', generation=1,
            creationTimestamp=stamp(43200), labels={'app.kubernetes.io/name': app}),
            spec=dict(replicas=len(members), selector=dict(matchLabels={'app.kubernetes.io/name': app}), template=template),
            status=dict(status, conditions=[dict(type='Available', status='True' if ok else 'False',
                                                 reason='MinimumReplicasAvailable' if ok else 'MinimumReplicasUnavailable'),
                                            dict(type='Progressing', status='True', reason='NewReplicaSetAvailable')])))
        replicasets.append(dict(apiVersion='apps/v1', kind='ReplicaSet', metadata=dict(
            name=rs, namespace=ns, uid=uid('rs', f'{ns}-{rs}'), resourceVersion='100', generation=1, creationTimestamp=stamp(43200),
            labels={'app.kubernetes.io/name': app, 'pod-template-hash': rs.rsplit('-', 1)[1]},
            ownerReferences=[dict(apiVersion='apps/v1', kind='Deployment', name=app, uid=uid('deploy', f'{ns}/{app}'), controller=True)]),
            spec=dict(replicas=len(members), selector=dict(matchLabels={'app.kubernetes.io/name': app}), template=template), status=status))
    (state/'large-replicasets.json').write_text(json.dumps(replicasets)+'\n')
    ordered = sorted(pods, key=lambda q: q['metadata']['name'])
    crashing = next(q for q in ordered if any(c.get('state', {}).get('waiting') for c in q['status'].get('containerStatuses', [])))
    running = next(q for q in ordered if q['status']['phase'] == 'Running' and all(c['ready'] for c in q['status']['containerStatuses']))
    (state/'demo.json').write_text(json.dumps(dict(
        crashing=crashing['metadata']['name'], crashing_container=crashing['spec']['containers'][0]['name'],
        running=running['metadata']['name'], running_container=running['spec']['containers'][0]['name'],
        pods=len(pods), namespaces=len(namespaces)))+'\n')
(state/'large-deployments.json').write_text(json.dumps(deployments)+'\n')
metrics = [dict(metadata=dict(name=p['metadata']['name'], namespace=p['metadata']['namespace']), window='30s',
                containers=[dict(name=p['spec']['containers'][0]['name'], usage=dict(cpu=f'{(i * 37) % 900 + 5}m', memory=f'{(i * 53) % 400 + 32}Mi'))])
           for i, p in enumerate(pods)]
(state/'metrics.json').write_text(json.dumps(metrics)+'\n')
if args.demo:
    (state/'churn').touch()
(state/'large-config.json').write_text(json.dumps(dict(namespaces=namespaces, updates=args.updates, demo=args.demo,
                                                      ns_uids={n: uid('ns', n) for n in namespaces}))+'\n')

source = root/'native/crates/kithscope-app/src/resource_workflow_tests.rs'
base = source.read_text().split('const TLS_API: &str = r#"', 1)[1].split('"#;', 1)[0]
needle = "        path=urlsplit(self.path).path; query=parse_qs(urlsplit(self.path).query)\n"
insert = '''        large=LARGE
        if path=='/api/v1/namespaces' and query.get('watch')!=['true']:
            return self.respond(200,listing('NamespaceList',[dict(apiVersion='v1',kind='Namespace',metadata=dict(name=n,uid=large['ns_uids'][n],resourceVersion='100')) for n in large['namespaces']]))
        if path=='/api/v1/pods' or (path.startswith('/api/v1/namespaces/') and path.endswith('/pods') and path.count('/')==5):
            ns=None if path=='/api/v1/pods' else path.split('/')[4]
            items=[p for p in large['pods'] if ns is None or p['metadata']['namespace']==ns]
            if query.get('watch')==['true']:
                self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Transfer-Encoding','chunked');self.end_headers()
                rate=large['updates'];started=time.monotonic();sent=0;churned=0;settled=True;version=int(query.get('resourceVersion',['100'])[0] or 100)
                try:
                    lifetime = min(240, int(query.get('timeoutSeconds', ['240'])[0]))
                    while time.monotonic() - started < lifetime and items:
                        due=int((time.monotonic()-started)*rate)
                        while sent<due:
                            p=json.loads(json.dumps(items[(sent*7919)%len(items)]));version+=1;sent+=1
                            p['metadata']['resourceVersion']=str(version)
                            for c in p['status'].get('containerStatuses',[]):
                                if c['name']=='telemetry':c['restartCount']=sent%3
                            payload=(json.dumps(dict(type='MODIFIED',object=p))+'\\n').encode()
                            self.wfile.write(('%x\\r\\n'%len(payload)).encode()+payload+b'\\r\\n')
                        if large['demo'] and not (FOLDER/'churn').exists() and not settled:
                            settled=True
                            for q in demo_settle(items):
                                version+=1;q['metadata']['resourceVersion']=str(version)
                                payload=(json.dumps(dict(type='MODIFIED',object=q))+'\\n').encode()
                                self.wfile.write(('%x\\r\\n'%len(payload)).encode()+payload+b'\\r\\n')
                        if large['demo'] and (FOLDER/'churn').exists() and int((time.monotonic()-started)*2)>churned:
                            churned+=1;settled=False;version+=1
                            payload=(json.dumps(dict(type='MODIFIED',object=demo_churn(items,churned,version)))+'\\n').encode()
                            self.wfile.write(('%x\\r\\n'%len(payload)).encode()+payload+b'\\r\\n')
                        self.wfile.flush();time.sleep(0.01 if rate else 1)
                    self.wfile.write(b'0\\r\\n\\r\\n');self.wfile.flush()
                except (BrokenPipeError,ConnectionResetError,ssl.SSLError): pass
                return
            limit = int(query.get('limit', ['0'])[0]) or len(items)
            start = int(query.get('continue', ['0'])[0])
            page=items[start:start+limit];more=start+limit<len(items)
            body=dict(apiVersion='v1',kind='PodList',metadata=dict(resourceVersion='100'),items=page)
            if more:body['metadata']['continue']=str(start+limit);body['metadata']['remainingItemCount']=len(items)-start-limit
            return self.respond(200,body)
        if path.startswith('/api/v1/namespaces/') and '/pods/' in path:
            ns=path.split('/')[4];name=path.split('/pods/',1)[1].split('/',1)[0]
            item=large['by_name'].get((ns,name))
            if item is not None and path.endswith('/log') and large['demo']:
                return self.demo_logs(item,query)
            if item is not None and path.endswith('/log'):
                payload=''.join('2026-11-21T01:00:%02dZ INFO synthetic Large workload line %d\\n'%(i%60,i) for i in range(200)).encode()
                self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Content-Length',str(len(payload)));self.end_headers();self.wfile.write(payload);return
            if item is not None:return self.respond(200,item)
        if large['demo'] and path.startswith('/apis/apps/v1/') and '/replicasets' in path and query.get('watch')!=['true']:
            parts=path.split('/')
            ns=parts[5] if len(parts)>5 and parts[4]=='namespaces' else None
            name=parts[7] if len(parts)>7 else None
            items=[r for r in large['replicasets'] if (ns is None or r['metadata']['namespace']==ns) and (name is None or r['metadata']['name']==name)]
            if name is not None:
                return self.respond(200,items[0]) if items else self.respond(404,dict(kind='Status',apiVersion='v1',status='Failure',reason='NotFound',code=404))
            return self.respond(200,listing('ReplicaSetList',items))
        if large['demo'] and path.startswith('/apis/apps/v1/namespaces/') and '/deployments/' in path and query.get('watch')!=['true']:
            ns=path.split('/')[5];name=path.split('/deployments/',1)[1].split('/',1)[0]
            item=next((d for d in large['deployments'] if d['metadata']['namespace']==ns and d['metadata']['name']==name),None)
            return self.respond(200,item) if item else self.respond(404,dict(kind='Status',apiVersion='v1',status='Failure',reason='NotFound',code=404))
        if path in ('/apis/apps/v1/deployments',) or (path.startswith('/apis/apps/v1/namespaces/') and path.endswith('/deployments')):
            if query.get('watch')!=['true']:
                ns=None if path=='/apis/apps/v1/deployments' else path.split('/')[5]
                return self.respond(200,listing('DeploymentList',[d for d in large['deployments'] if ns is None or d['metadata']['namespace']==ns]))
        if path=='/api/v1/nodes' and large['demo'] and query.get('watch')!=['true']:
            return self.respond(200,listing('NodeList',[dict(apiVersion='v1',kind='Node',metadata=dict(name='worker-%02d'%i,uid=large['ns_uids'][large['namespaces'][i]][::-1],resourceVersion='100',
                creationTimestamp=_now(86400*30)[:19]+'Z',labels={'kubernetes.io/arch':'arm64','node.kubernetes.io/instance-type':'m7g.2xlarge','topology.kubernetes.io/zone':'us-east-1'+'abc'[i%3]}),
                status=dict(conditions=[dict(type='Ready',status='True'),dict(type='MemoryPressure',status='False')],allocatable=dict(cpu='8',memory='32Gi',pods='110'),
                capacity=dict(cpu='8',memory='32Gi',pods='110'),nodeInfo=dict(kubeletVersion='v1.34.2',osImage='Ubuntu 24.04.1 LTS',architecture='arm64')))
                for i in range(20)]))
        if path.endswith('/events') and query.get('watch')!=['true']:
            return self.respond(200,listing('EventList',demo_events(query) if large['demo'] else []))
'''
assert needle in base
prelude = '''
def _large():
    import json as _json, pathlib as _pathlib, sys as _sys
    folder=_pathlib.Path(_sys.argv[1]);config=_json.loads((folder/'large-config.json').read_text())
    pods=_json.loads((folder/'large-pods.json').read_text())
    return dict(namespaces=config['namespaces'],updates=config['updates'],pods=pods,
                by_name={(p['metadata']['namespace'],p['metadata']['name']):p for p in pods},
                deployments=_json.loads((folder/'large-deployments.json').read_text()),
                demo=config['demo'],ns_uids=config['ns_uids'],
                replicasets=_json.loads((folder/'large-replicasets.json').read_text()) if config['demo'] else [])
LARGE=_large()
import pathlib as _pathlib
FOLDER=_pathlib.Path(__import__('sys').argv[1])
import datetime as _dt,random as _random
def _now(seconds=0):
    return (_dt.datetime.now(_dt.timezone.utc)-_dt.timedelta(seconds=seconds)).isoformat(timespec='milliseconds').replace('+00:00','Z')
def _crashing(p):
    return any(c.get('state',{}).get('waiting',{}).get('reason')=='CrashLoopBackOff' for c in p['status'].get('containerStatuses',[]))
def demo_events(query):
    selector=query.get('fieldSelector',[''])[0]
    crashing=sorted((p for p in LARGE['pods'] if _crashing(p)),key=lambda p:p['metadata']['name'])
    if 'involvedObject.uid=' in selector:
        wanted=selector.split('involvedObject.uid=',1)[1].split(',',1)[0]
        crashing=[p for p in crashing if p['metadata']['uid']==wanted]
    return [dict(apiVersion='v1',kind='Event',metadata=dict(name=p['metadata']['name']+'.backoff',namespace=p['metadata']['namespace'],uid=p['metadata']['uid'][:-4]+'e7e7'),
                 involvedObject=dict(kind='Pod',namespace=p['metadata']['namespace'],name=p['metadata']['name'],uid=p['metadata']['uid']),
                 reason='BackOff',type='Warning',count=7,lastTimestamp=_now(90+i*13)[:19]+'Z',
                 message='Back-off restarting failed container %s in pod %s'%(p['spec']['containers'][0]['name'],p['metadata']['name']))
            for i,p in enumerate(crashing[:200])]
_TOP=None
def demo_churn(items,n,version):
    # A few Pods at the top of the list restart and recover: the list visibly changes.
    global _TOP
    if _TOP is None:
        _TOP=[p for p in sorted(items,key=lambda p:p['metadata']['name'])[:24] if not _crashing(p) and p['status']['phase']=='Running'][1::3]
    # One at a time: every two seconds the next one goes down for a second.
    k=n//4;p=json.loads(json.dumps(_TOP[k%len(_TOP)]));p['metadata']['resourceVersion']=str(version)
    app=p['status'].get('containerStatuses',[None])[0]
    if app is not None:
        down=n%4 in (1,2)
        app['ready']=not down;app['restartCount']=app.get('restartCount',0)+1+k//len(_TOP)
        app['state']=dict(waiting=dict(reason='CrashLoopBackOff')) if down else dict(running=dict(startedAt=_now()[:19]+'Z'))
        for c in p['status']['conditions']:
            if c['type'] in ('Ready','ContainersReady'):c['status']='False' if down else 'True'
    return p
def demo_settle(items):
    # Churn stopped: every churned Pod back up, so lists settle.
    demo_churn(items,0,0)
    return [json.loads(json.dumps(p)) for p in _TOP]
_LINES={'checkout':['POST /v1/orders 201 {ms}ms order=ord_{id}','GET /v1/orders/ord_{id} 200 {ms}ms','payment authorized order=ord_{id} amount={amt}',
                    'cart priced items={n} total={amt}'],
        'payments':['charge captured order=ord_{id} amount={amt}','POST /v1/charges 201 {ms}ms','webhook delivered provider=stripe id=evt_{id}'],
        'ads':['ad served campaign=cmp_{id} slot=home bid={amt}','POST /v1/impressions 202 {ms}ms','budget checked campaign=cmp_{id} remaining={amt}',
               'GET /v1/campaigns/cmp_{id} 200 {ms}ms'],
        'billing':['invoice issued inv_{id} order=ord_{id} amount={amt}','POST /v1/invoices 201 {ms}ms','payment reconciled order=ord_{id}',
                   'GET /v1/invoices/inv_{id} 200 {ms}ms'],
        '*':['GET /healthz 200 0.{n}ms','GET /v1/items/{id} 200 {ms}ms','cache hit key=sku-{id}','processed batch size={n} in {ms}ms']}
_RARE=['WARN  upstream slow response {s}s attempt=1','ERROR upstream timeout after 5s order=ord_{id}']
def _line(app,rng,k):
    pick=rng.choice(_LINES.get(app,_LINES['*'])+_LINES['*'][:1])
    level='INFO '
    if k%11==5:pick,level=_RARE[0][6:],'WARN '
    if k%29==17:pick,level=_RARE[1][6:],'ERROR'
    return level+' '+pick.format(ms=rng.randint(3,90),id='%05x'%rng.randint(0,0xfffff),amt='%d.%02d'%(rng.randint(5,400),rng.randint(0,99)),
                                 n=rng.randint(2,9),s='%.1f'%(rng.random()*3+1.5))

'''
demo_logs = '''    def demo_logs(self,item,query):
        app=item['spec']['containers'][0]['name'].split('-')[0];rng=_random.Random(item['metadata']['uid'])
        crash=_crashing(item);history=[]
        for k in range(60):
            history.append(_now(600-k*9)+' '+(_line(app,rng,k) if not (crash and k>55) else
                           ['ERROR dial tcp 10.0.4.12:5432: connection refused','ERROR migrations failed: database unavailable',
                            'FATAL exiting with status 1','INFO  shutting down'][k-56]))
        follow=query.get('follow')==['true'] and not crash
        self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Transfer-Encoding','chunked');self.end_headers()
        def chunk(text):
            data=text.encode();self.wfile.write(('%x\\r\\n'%len(data)).encode()+data+b'\\r\\n');self.wfile.flush()
        try:
            chunk('\\n'.join(history)+'\\n')
            for k in range(1440 if follow else 0):
                time.sleep(1/12);chunk(_now()+' '+_line(app,rng,60+k)+'\\n')
            chunk('')
        except (BrokenPipeError,ConnectionResetError,ssl.SSLError): pass

'''
script = base.replace(needle, needle+insert, 1).replace(
    "class Handler(http.server.BaseHTTPRequestHandler):",
    prelude+"class Handler(http.server.BaseHTTPRequestHandler):\n    protocol_version = 'HTTP/1.1'\n"+demo_logs, 1)
compile(script, 'owned-large-fixture', 'exec')
(state/'fixture.py').write_text(script)
receipt = dict(schema=1, source=str(source.relative_to(root)), source_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
               fixture_sha256=hashlib.sha256(script.encode()).hexdigest(), loopback_only=True, real_kubeconfig_used=False,
               synthetic=True, lifetime_seconds=args.seconds, pods=args.pods, namespaces=args.namespaces, updates_per_second=args.updates,
               pods_json_bytes=(state/'large-pods.json').stat().st_size)
stopping = False


def stop(_sig, _frame):
    global stopping
    stopping = True


for sig in [signal.SIGINT, signal.SIGTERM]:
    signal.signal(sig, stop)
with (state/'fixture.stderr').open('x') as log:
    child = subprocess.Popen([sys.executable, str(state/'fixture.py'), str(state)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log)
    receipt['owned_child_pid'] = child.pid
    try:
        deadline = time.monotonic()+60
        while not (state/'ready.json').exists():
            if child.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError('Owned fixture failed to start')
            time.sleep(.05)
        ready = json.loads((state/'ready.json').read_text())
        assert ready['endpoint'].startswith('https://127.0.0.1:')
        config = dict(apiVersion='v1', kind='Config', **{'current-context': 'never-selected'},
                      clusters=[dict(name='owned', cluster={'server': ready['endpoint'], 'certificate-authority': str(state/'ca.crt')})],
                      users=[dict(name='owned', user={'token': 'owned-resource-fixture-token'})],
                      contexts=[dict(name=args.context, context=dict(cluster='owned', user='owned'))])
        (state/'selected.kubeconfig').write_text(json.dumps(config)+'\n')
        (state/'selected.kubeconfig').chmod(0o600)
        receipt.update(endpoint=ready['endpoint'], ready=True)
        (state/'OWNER.json').write_text(json.dumps(receipt, indent=2)+'\n')
        print(json.dumps(receipt), flush=True)
        deadline = time.monotonic()+args.seconds
        while not stopping and time.monotonic() < deadline:
            if child.poll() is not None:
                raise RuntimeError('Owned fixture exited')
            time.sleep(.2)
    finally:
        child.terminate()
        try:
            child.wait(timeout=3)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=3)
        receipt.update(stopped=True, child_reaped=True, exit_code=child.returncode)
        (state/'OWNER.json').write_text(json.dumps(receipt, indent=2)+'\n')
        for name in ['ca.key', 'server.key']:
            (state/name).unlink(missing_ok=True)
