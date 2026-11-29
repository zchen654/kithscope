#!/usr/bin/env python3
"""Finite synthetic workspace-review fixture. Only task-owned loopback resources are served."""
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
parser.add_argument('--forward', action='store_true',
                    help='declare ports on api-gateway and serve an echoing port-forward peer (connects to nothing)')
parser.add_argument('--shell', action='store_true',
                    help='serve an echoing shell (the owned test peer; runs no command) for api-gateway-6f9c7b-x2h8n')
parser.add_argument('--rich-logs', action='store_true',
                    help='serve a few dozen synthetic service log lines per container (README media), not one')
parser.add_argument('--streaming-logs', action='store_true',
                    help='with --rich-logs: a followed log keeps streaming synthetic lines, about 12 a second, for two minutes (promo)')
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
for item in pods:
    item['spec'].update(serviceAccountName='web',securityContext=dict(runAsNonRoot=True),volumes=[dict(name='settings',configMap=dict(name='web-settings')),dict(name='api-access',projected=dict(sources=[dict(serviceAccountToken=dict(path='token',expirationSeconds=3607)),dict(configMap=dict(name='root-ca')),dict(downwardAPI=dict(items=[dict(path='namespace',fieldRef=dict(fieldPath='metadata.namespace'))]))]))])
    for container in item['spec']['containers']:
        container.update(resources=dict(requests=dict(cpu='100m',memory='128Mi'),limits=dict(cpu='500m',memory='256Mi')),ports=[dict(name='http',containerPort=8080)],readinessProbe=dict(httpGet=dict(path='/ready',port='http')),env=[dict(name='SYNTHETIC_TOKEN',value='fixture-only-protected-value')],volumeMounts=[dict(name='settings',mountPath='/etc/web')])
    if args.forward and item['spec']['containers'][0]['name'] == 'api-gateway':
        item['spec']['containers'][0]['ports']=[dict(name='http',containerPort=8080,protocol='TCP'),dict(name='metrics',containerPort=9090,protocol='TCP')]
(state/'visual-pods.json').write_text(json.dumps(pods)+'\n')
# Current metrics use explicit synthetic quantities, stamped by the owned server.
metrics=[dict(metadata=dict(name=item['metadata']['name'],namespace='payments'),window='30s',containers=[dict(name=item['spec']['containers'][0]['name'],usage=dict(cpu=f'{(index+1)*125}m',memory=f'{(index+1)*64}Mi'))]) for index,item in enumerate(pods)]
(state/'metrics.json').write_text(json.dumps(metrics)+'\n')

# Explicit extension/Node fixtures for final native acceptance. No ambient API.
controls={
 'operations-deployment.json':dict(apiVersion='apps/v1',kind='Deployment',metadata=dict(name='owned-operation',namespace='test',uid='visual-operation-uid',resourceVersion='op-1'),spec=dict(replicas=1,selector=dict(matchLabels=dict(app='operation')),template=dict(metadata=dict(labels=dict(app='operation')),spec=dict(containers=[dict(name='api',image='fixture:1')]))),status=dict(replicas=1,readyReplicas=1,availableReplicas=1,updatedReplicas=1)),
 'widget-override.json':dict(apiVersion='sample.io/v1',kind='Widget',metadata=dict(name='one',namespace='test',uid='owned-widget-uid',resourceVersion='visual-widget-1'),spec=dict(enabled=False,count=0,policy=dict(mode='observe',regions=['east','west'])),status=dict(factual=True)),
 'printer-table.json':dict(columns=[dict(name='Name',format='name',type='string'),dict(name='Enabled',type='boolean',description='Configured enablement'),dict(name='Count',type='integer'),dict(name='Observed',type='string',priority=1)],cells=['one',False,0,None]),
 'crd-object.json':dict(apiVersion='apiextensions.k8s.io/v1',kind='CustomResourceDefinition',metadata=dict(name='widgets.sample.io',uid='owned-crd-uid',resourceVersion='visual-crd-1'),spec=dict(group='sample.io',scope='Namespaced',names=dict(kind='Widget',plural='widgets'),versions=[dict(name='v1',served=True,storage=True,schema=dict(openAPIV3Schema=dict(type='object',properties=dict(spec=dict(type='object',required=['enabled'],properties=dict(enabled=dict(type='boolean',default=False,description='Enables the synthetic widget'),count=dict(type='integer',minimum=0)))))))])),
 'node-object.json':dict(apiVersion='v1',kind='Node',metadata=dict(name='worker-01',uid='owned-node-uid',resourceVersion='visual-node-1'),spec=dict(unschedulable=True),status=dict(conditions=[dict(type='Ready',status='True'),dict(type='MemoryPressure',status='False')],allocatable=dict(cpu='4',memory='8Gi',pods='110'),capacity=dict(cpu='4',memory='8Gi',pods='110'),nodeInfo=dict(kubeletVersion='v1.34.0',osImage='Synthetic Linux',architecture='arm64'))),
}
if args.shell:
    controls['pod-shell.json']=dict(mode='echo')
if args.forward:
    controls['pod-forward.json']=True
if args.rich_logs:
    # Synthetic lines only: a checkout service starting, serving and failing.
    messages=['INFO  starting checkout-api 1.8.2 (build 7d8f5c)','INFO  config loaded from /etc/checkout/config.yaml',
              'INFO  connecting to postgres at payments-db:5432','INFO  connection pool ready (size=16)',
              'INFO  listening on :8080','INFO  GET /healthz 200 0.4ms','INFO  POST /v1/orders 201 38ms order=ord_8f2a',
              'INFO  POST /v1/orders 201 41ms order=ord_8f2b','DEBUG cache miss key=price:sku-1182',
              'INFO  GET /v1/orders/ord_8f2a 200 6ms','WARN  payment-gateway slow response 2.8s attempt=1',
              'INFO  POST /v1/orders 201 52ms order=ord_8f2c','WARN  payment-gateway slow response 4.1s attempt=2',
              'ERROR payment-gateway timeout after 5s order=ord_8f2d','INFO  retry scheduled in 2s order=ord_8f2d',
              'ERROR payment-gateway timeout after 5s order=ord_8f2d','ERROR circuit open for payment-gateway (5 failures)',
              'INFO  GET /healthz 503 0.3ms','FATAL readiness lost; shutting down','INFO  drained 3 in-flight requests']
    controls['rich-logs.json']=['2026-11-11T01:%02d:%02dZ %s'%(*divmod(i*9,60),m) for i,m in enumerate(messages)]
    if args.streaming_logs:
        controls['stream-logs.json']=True
for name,value in controls.items():(state/name).write_text(json.dumps(value)+'\n')
source=root/'native/crates/kithscope-app/src/resource_workflow_tests.rs'
base=source.read_text().replace('/api/v1/namespaces/test/services','/api/v1/namespaces/payments/services').replace("name='web-service',namespace='test'","name='web-service',namespace='payments'").replace('/api/v1/nodes/owned-node','/api/v1/nodes/worker-01').replace('/api/v1/namespaces/test/pods/owned-legacy-resource/exec','/api/v1/namespaces/payments/pods/api-gateway-6f9c7b-x2h8n/exec').split('const TLS_API: &str = r#"',1)[1].split('"#;',1)[0]
needle="        path=urlsplit(self.path).path; query=parse_qs(urlsplit(self.path).query)\n"
insert='''        visual=json.loads((state/'visual-pods.json').read_text())
        if path=='/api/v1/namespaces':
            return self.respond(200,listing('NamespaceList',[dict(apiVersion='v1',kind='Namespace',metadata=dict(name='payments',uid='visual-payments',resourceVersion='38')),dict(apiVersion='v1',kind='Namespace',metadata=dict(name='test',uid='visual-test',resourceVersion='38'))]))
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
            if item is not None and path.endswith('/exec') and (state/'pod-shell.json').exists():return self.shell(query)
            if item is not None and path.endswith('/portforward') and (state/'pod-forward.json').exists():return self.forward(query)
            if item is not None and path.endswith('/log') and query.get('follow')==['true'] and (state/'stream-logs.json').exists():
                return self.stream_logs()
            if item is not None and path.endswith('/log'):
                rich=state/'rich-logs.json'
                payload=(('\\n'.join(json.loads(rich.read_text()))+'\\n') if rich.exists() else ('2026-11-11T01:00:00Z INFO owned visual fixture container='+query.get('container',['app'])[0]+' previous='+query.get('previous',['false'])[0]+'\\n')).encode()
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
        if path.endswith('/events') and not (state/'usability-events.json').exists():
            selector=query.get('fieldSelector',[''])[0]
            if selector and ('involvedObject.uid='+visual[1]['metadata']['uid']) not in selector:return self.respond(200,listing('EventList',[]))
            return self.respond(200,listing('EventList',[dict(apiVersion='v1',kind='Event',metadata=dict(name='visual-event',namespace='payments',uid='visual-event'),involvedObject=dict(kind='Pod',namespace='payments',name=visual[1]['metadata']['name'],uid=visual[1]['metadata']['uid']),reason='BackOff',message='Explicit synthetic restart evidence',type='Warning',count=12,lastTimestamp='2026-11-11T01:00:00Z')]))
'''
assert needle in base
stream='''    def stream_logs(self):
        # Synthetic lines only: the rich history, then a busy service at about 12 lines a second.
        import datetime,random
        self.send_response(200);self.send_header('Content-Type','text/plain');self.send_header('Transfer-Encoding','chunked');self.end_headers()
        rng=random.Random(7)
        def chunk(text):
            data=text.encode();self.wfile.write(('%x\\r\\n'%len(data)).encode()+data+b'\\r\\n');self.wfile.flush()
        try:
            chunk('\\n'.join(json.loads((state/'rich-logs.json').read_text()))+'\\n')
            for i in range(1440):
                order='ord_%04x'%(0x9000+i); ms=rng.randint(4,90)
                line=rng.choice(['INFO  POST /v1/orders 201 %dms order=%s'%(ms,order),'INFO  GET /v1/orders/%s 200 %dms'%(order,ms//4+1),
                                 'INFO  GET /healthz 200 0.%dms'%rng.randint(2,9),'DEBUG cache hit key=price:sku-%d'%rng.randint(1000,1999),
                                 'INFO  payment captured order=%s amount=%d.%02d'%(order,rng.randint(5,400),rng.randint(0,99))]
                                +['WARN  payment-gateway slow response %.1fs attempt=1'%(rng.random()*3+1.5)]*(i%9==4)
                                +['ERROR payment-gateway timeout after 5s order=%s'%order]*(i%23==11))
                now=datetime.datetime.now(datetime.timezone.utc).isoformat(timespec='milliseconds').replace('+00:00','Z')
                chunk(now+' '+line+'\\n'); time.sleep(1/12)
            chunk('')
        except (BrokenPipeError,ConnectionResetError,ssl.SSLError): pass

'''
script=base.replace(needle,needle+insert,1).replace("class Handler(http.server.BaseHTTPRequestHandler):", "class Handler(http.server.BaseHTTPRequestHandler):\n    protocol_version = 'HTTP/1.1'\n"+stream,1)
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
