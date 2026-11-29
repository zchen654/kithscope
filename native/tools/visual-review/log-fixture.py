#!/usr/bin/env python3
"""Finite task-owned loopback TLS Pod fixture with one owner chain (Pod -> ReplicaSet -> Deployment)."""
import argparse
import copy
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import signal
import subprocess
import sys
import time

root = Path(__file__).resolve().parents[3]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--output', type=Path, required=True)
parser.add_argument('--seconds', type=int, default=1800)
args = parser.parse_args()
state = args.output.resolve()
if not state.is_relative_to(root/'native/artifacts') or state.exists() or not 1 <= args.seconds <= 3600:
    parser.error('Use a fresh task-owned artifact directory and finite lifetime.')
state.mkdir(mode=0o700)
now = datetime.now(timezone.utc)
stamp = lambda minutes: (now-timedelta(minutes=minutes)).isoformat(timespec='seconds').replace('+00:00','Z')

def pod(name, app, *, crash=False, extras=False, long=False):
    item = dict(apiVersion='v1',kind='Pod',metadata=dict(name=name,namespace='payments',uid='visual-'+name,resourceVersion='38',creationTimestamp=stamp(42),labels=dict(app='visual-review')),spec=dict(nodeName='worker-01',containers=[dict(name=app,image='registry.example.invalid/workloads/'+app+':1.8.2')]),status=dict(phase='Running',conditions=[dict(type=k,status='False' if crash and k!='PodScheduled' else 'True',reason='ContainersNotReady' if crash else 'Ready',message='Explicit synthetic visual fixture') for k in ['Ready','PodScheduled','ContainersReady']],containerStatuses=[dict(name=app,image='registry.example.invalid/workloads/'+app+':1.8.2',imageID='fixture',containerID='fixture://'+app,ready=not crash,restartCount=12 if crash else 0,state=dict(waiting=dict(reason='CrashLoopBackOff',message='Synthetic exit')) if crash else dict(running=dict(startedAt=stamp(41))),lastState=dict(terminated=dict(exitCode=1,reason='Error',finishedAt=stamp(2))) if crash else {})]))
    if extras:
        item['spec']['initContainers']=[dict(name='setup',image='registry.example.invalid/setup:1')]
        item['status']['initContainerStatuses']=[dict(name='setup',ready=True,restartCount=0,state=dict(terminated=dict(exitCode=0,reason='Completed',finishedAt=stamp(40))))]
        item['spec']['ephemeralContainers']=[dict(name='debugger',image='registry.example.invalid/debug:1')]
        item['status']['ephemeralContainerStatuses']=[dict(name='debugger',ready=False,restartCount=0,state=dict(terminated=dict(exitCode=0,reason='Completed',finishedAt=stamp(3))))]
        side='telemetry-sidecar-with-a-deliberately-long-container-name-0000001' if long else 'telemetry'
        item['spec']['containers'].append(dict(name=side,image='registry.example.invalid/telemetry:2'))
        item['status']['containerStatuses'].append(dict(name=side,ready=True,restartCount=0,state=dict(running=dict(startedAt=stamp(41)))))
    return item

rs=dict(apiVersion='apps/v1',kind='ReplicaSet',metadata=dict(name='api-gateway-6f9c7b',namespace='payments',uid='visual-rs-api-gateway',resourceVersion='38',creationTimestamp=stamp(45),ownerReferences=[dict(apiVersion='apps/v1',kind='Deployment',name='api-gateway',uid='visual-deploy-api-gateway',controller=True)]),spec=dict(replicas=1,selector=dict(matchLabels=dict(app='visual-review')),template=dict(metadata=dict(labels=dict(app='visual-review')),spec=dict(containers=[dict(name='api-gateway',image='registry.example.invalid/workloads/api-gateway:1.8.2')]))),status=dict(replicas=1,readyReplicas=1))
deploy=dict(apiVersion='apps/v1',kind='Deployment',metadata=dict(name='api-gateway',namespace='payments',uid='visual-deploy-api-gateway',resourceVersion='38',creationTimestamp=stamp(46)),spec=dict(replicas=1,selector=dict(matchLabels=dict(app='visual-review')),template=dict(metadata=dict(labels=dict(app='visual-review')),spec=dict(containers=[dict(name='api-gateway',image='registry.example.invalid/workloads/api-gateway:1.8.2')]))),status=dict(replicas=1,readyReplicas=1,availableReplicas=1,updatedReplicas=1))
owned=pod('api-gateway-6f9c7b-z7m2q','api-gateway')
owned['metadata']['ownerReferences']=[dict(apiVersion='apps/v1',kind='ReplicaSet',name='api-gateway-6f9c7b',uid='visual-rs-api-gateway',controller=True)]
(state/'visual-owners.json').write_text(json.dumps(dict(rs=rs,deploy=deploy))+'\n')
pods=[owned,pod('checkout-api-7d8f5c-9fpx3','checkout-api',crash=True),pod('api-gateway-6f9c7b-x2h8n','api-gateway',extras=True),pod('configuration-controller-with-a-long-resource-name-for-native-wrap-review-7d8f5c-9fpx3','configuration-controller-with-a-long-application-container-name',extras=True,long=True)]
(state/'visual-pods.json').write_text(json.dumps(pods)+'\n')
source=root/'native/crates/kithscope-app/src/resource_workflow_tests.rs'
base=source.read_text().split('const TLS_API: &str = r#"',1)[1].split('"#;',1)[0]
needle="        path=urlsplit(self.path).path; query=parse_qs(urlsplit(self.path).query)\n"
insert='''        visual=json.loads((state/'visual-pods.json').read_text())
        if path=='/api/v1/namespaces':
            return self.respond(200,listing('NamespaceList',[dict(apiVersion='v1',kind='Namespace',metadata=dict(name='payments',uid='visual-payments',resourceVersion='38'))]))
        if path in ('/api/v1/pods','/api/v1/namespaces/payments/pods'):
            if query.get('watch')==['true']:
                self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Transfer-Encoding','chunked');self.end_headers()
                try:
                    for _ in range(14):
                        payload=(json.dumps(dict(type='BOOKMARK',object=dict(apiVersion='v1',kind='Pod',metadata=dict(resourceVersion='38'))))+'\\n').encode()
                        self.wfile.write(('%x\\r\\n'%len(payload)).encode()+payload+b'\\r\\n');self.wfile.flush();time.sleep(2)
                    self.wfile.write(b'0\\r\\n\\r\\n');self.wfile.flush()
                except (BrokenPipeError,ConnectionResetError,ssl.SSLError): pass
                return
            return self.respond(200,dict(apiVersion='v1',kind='PodList',metadata=dict(resourceVersion='38'),items=visual))
        if path.startswith('/api/v1/namespaces/payments/pods/'):
            name=path.split('/pods/',1)[1].split('/',1)[0]
            item=next((p for p in visual if p['metadata']['name']==name),None)
            if item is not None and path.endswith('/log'):
                lines=[]
                for i in range(1, 1001):
                    stamp='2026-11-12T05:%02d:%02d.123Z'%((i//60)%60,i%60)
                    if i%5==0: message='1:M 12 Nov 2026 05:17:05.827 # Background save delayed; disk busy'
                    elif i%5==1: message='1:M 12 Nov 2026 05:17:05.827 * Background append only file rewriting completed'
                    elif i%5==2: message='level=error source=cache msg="Connection refused; retry scheduled"'
                    elif i%5==3: message=json.dumps(dict(level='info',message='Request completed 界',duration_ms=12,route='/health'))
                    else: message='Unstructured application output; no severity inferred'
                    lines.append(stamp+' '+message)
                payload=('\\n'.join(lines)+'\\n').encode()
                self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Content-Length',str(len(payload)));self.end_headers();self.wfile.write(payload);return
            if item is not None:return self.respond(200,item)
        owners=json.loads((state/'visual-owners.json').read_text())
        if path=='/apis/apps/v1/namespaces/payments/replicasets/api-gateway-6f9c7b':
            return self.respond(200,owners['rs'])
        if path=='/apis/apps/v1/namespaces/payments/replicasets':
            return self.respond(200,listing('ReplicaSetList',[owners['rs']]))
        if path=='/apis/apps/v1/namespaces/payments/deployments/api-gateway':
            return self.respond(200,owners['deploy'])
        if path in ('/apis/apps/v1/namespaces/payments/deployments','/apis/apps/v1/deployments') and query.get('watch')!=['true']:
            return self.respond(200,listing('DeploymentList',[owners['deploy']]))
        if path.endswith('/events'):
            selector=query.get('fieldSelector',[''])[0]
            if selector and ('involvedObject.uid='+visual[1]['metadata']['uid']) not in selector:return self.respond(200,listing('EventList',[]))
            return self.respond(200,listing('EventList',[dict(apiVersion='v1',kind='Event',metadata=dict(name='visual-event',namespace='payments',uid='visual-event'),involvedObject=dict(kind='Pod',namespace='payments',name=visual[1]['metadata']['name'],uid=visual[1]['metadata']['uid']),reason='BackOff',message='Explicit synthetic restart evidence',type='Warning',count=12,lastTimestamp='2026-11-11T01:00:00Z')]))
'''
assert needle in base
script=base.replace(needle,needle+insert,1).replace("class Handler(http.server.BaseHTTPRequestHandler):", "class Handler(http.server.BaseHTTPRequestHandler):\n    protocol_version = 'HTTP/1.1'",1)
compile(script,'owned-visual-fixture','exec')
(state/'fixture.py').write_text(script)
receipt=dict(schema=1,source=str(source.relative_to(root)),source_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),fixture_sha256=hashlib.sha256(script.encode()).hexdigest(),loopback_only=True,real_kubeconfig_used=False,synthetic=True,lifetime_seconds=args.seconds)
stopping=False
def stop(_sig,_frame):
    global stopping
    stopping=True
for sig in [signal.SIGINT,signal.SIGTERM]:signal.signal(sig,stop)
with (state/'fixture.stderr').open('x') as log:
    child=subprocess.Popen([sys.executable,str(state/'fixture.py'),str(state)],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=log)
    receipt['owned_child_pid']=child.pid
    try:
        deadline=time.monotonic()+30
        while not (state/'ready.json').exists():
            if child.poll() is not None or time.monotonic()>deadline:raise RuntimeError('Owned fixture failed to start')
            time.sleep(.05)
        ready=json.loads((state/'ready.json').read_text());assert ready['endpoint'].startswith('https://127.0.0.1:')
        config=dict(apiVersion='v1',kind='Config',**{'current-context':'never-selected'},clusters=[dict(name='owned',cluster={'server':ready['endpoint'],'certificate-authority':str(state/'ca.crt')})],users=[dict(name='owned',user={'token':'owned-resource-fixture-token'})],contexts=[dict(name='visual-review',context=dict(cluster='owned',user='owned',namespace='payments'))])
        (state/'selected.kubeconfig').write_text(json.dumps(config)+'\n');(state/'selected.kubeconfig').chmod(0o600)
        receipt.update(endpoint=ready['endpoint'],ready=True);(state/'OWNER.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt),flush=True)
        deadline=time.monotonic()+args.seconds
        while not stopping and time.monotonic()<deadline:
            if child.poll() is not None:raise RuntimeError('Owned fixture exited')
            time.sleep(.2)
    finally:
        child.terminate()
        try:child.wait(timeout=3)
        except subprocess.TimeoutExpired:child.kill();child.wait(timeout=3)
        receipt.update(stopped=True,child_reaped=True,exit_code=child.returncode);(state/'OWNER.json').write_text(json.dumps(receipt,indent=2)+'\n')
        for name in ['ca.key','server.key']:(state/name).unlink(missing_ok=True)
