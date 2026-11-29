#!/usr/bin/env python3
"""Exercise usability regressions in a packaged diagnostic app against an owned visual fixture."""
import argparse
import hashlib
import json
from datetime import datetime, timezone
from pathlib import Path
import re
import socket
import subprocess
import time

root = Path(__file__).resolve().parents[3]
capture = root / 'native/tools/packaged-capture/capture'
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--app', type=Path, required=True)
parser.add_argument('--fixture', type=Path, required=True)
parser.add_argument('--out', type=Path, required=True)
parser.add_argument('route', choices=['operations', 'navigation', 'first-launch', 'helm', 'forwards', 'paired'])
args = parser.parse_args()
peer = args.fixture.resolve()
out = args.out.resolve()
if not peer.is_relative_to(root / 'native/artifacts') or not out.is_relative_to(root / 'native/artifacts'):
    parser.error('Supply an owned fixture and a fresh output directory under native/artifacts.')
receipt = json.loads((peer / 'OWNER.json').read_text())
if not receipt.get('synthetic') or receipt.get('stopped') or not receipt['endpoint'].startswith('https://127.0.0.1:'):
    parser.error('A running visual-fixture.py peer is required.')
out.mkdir(exist_ok=False)
def save(path, obj):
    path.write_text(json.dumps(obj))
def send(*cmds):
    result = subprocess.check_output([capture, 'send', '--out', out, *cmds], text=True)
    if ' -> error ' in result:
        raise RuntimeError(result)
    return result
def state(name, expected=(), absent=(), timeout=12):
    deadline = time.monotonic() + timeout
    while True:
        send('ax ' + name)
        tree = (out / (name + '.ax.txt')).read_text()
        if all(word in tree for word in expected) and all(word not in tree for word in absent):
            send('shot ' + name)
            print('PASS', name, flush=True)
            return tree
        if time.monotonic() >= deadline:
            raise AssertionError((name, [w for w in expected if w not in tree], [w for w in absent if w in tree]))
        time.sleep(.2)
def click(label):
    # The capture tool posts real clicks. Scroll distant rows into the visible window first.
    frame = re.compile(r'@(-?[0-9]+),(-?[0-9]+) ([0-9]+)x([0-9]+)$')
    end = time.monotonic() + 8
    while time.monotonic() < end:
        send('ax locate')
        lines = (out/'locate.ax.txt').read_text().splitlines()
        win = frame.search(lines[0]) if lines else None
        match = next((frame.search(line) for line in lines if any(
            f'{attr}="{label}"' in line for attr in ('label','title','value')) and frame.search(line)), None)
        if win and match:
            x, y, w, h = map(int, match.groups())
            left, bottom, width, height = map(int,win.groups())
            centre = y + h/2 - bottom
            if 7 < centre < height - 36:
                break
            dx = max(260,min(width-30,int(x+w/2-left)))
            send(f'scroll {dx} 480 {-65 if centre <= 7 else 65} 4 16','wait 0.25')
        else:
            time.sleep(.15)
    send('clickax ' + label, 'wait 0.3')
config = json.loads((peer / 'selected.kubeconfig').read_text())
namespace = 'test' if args.route in ('operations','helm') else 'payments'
config['contexts'] = [dict(name='east', context=dict(cluster='owned', user='owned', namespace=namespace)),
                      dict(name='west', context=dict(cluster='offline', user='owned', namespace=namespace))]
config['clusters'].append(dict(name='offline', cluster={'server':'https://127.0.0.1:1'}))
path = out / 'review.kubeconfig'
save(path, config)
path.chmod(0o600)
settings = out / 'settings.json'
contexts = [] if args.route == 'first-launch' else [
    dict(name='Production', context=c['name'], path=str(path), namespace=namespace, namespaces=[namespace]) for c in config['contexts']]
save(settings, dict(version=1, connections=contexts, selectedConnection=0, appearance='light', reduceMotion=True))
if args.route == 'operations':
    dep = json.loads((peer / 'operations-deployment.json').read_text())
    dep['spec'].update(paused=True, replicas=1)
    dep['metadata']['annotations'] = {'deployment.kubernetes.io/revision':'41'}
    save(peer / 'operations-deployment.json', dep)
    save(peer / 'admit-scale.json', 6)
    revisions = []
    for n in range(1, 42):
        template = json.loads(json.dumps(dep['spec']['template']))
        template['spec']['serviceAccountName'] = 'batch-runner'
        revisions.append(dict(apiVersion='apps/v1', kind='ReplicaSet', metadata=dict(
            name='replica-'+str(n), uid='rs-'+str(n), resourceVersion=str(n), namespace='test',
            annotations={'deployment.kubernetes.io/revision':str(n)}, ownerReferences=[dict(
                apiVersion='apps/v1',kind='Deployment',name='owned-operation',uid=dep['metadata']['uid'],controller=True)]), spec=dict(template=template)))
    save(peer / 'related-rs.json', revisions)
    save(peer / 'cronjob.json', dict(apiVersion='batch/v1',kind='CronJob',metadata=dict(name='nightly-report',uid='cron',namespace='test',resourceVersion='1'),spec=dict(schedule='0 2 * * *', jobTemplate=dict(spec=dict(template=dep['spec']['template'])))))
if args.route == 'paired':
    node_path = peer / 'node-object.json'
    node = json.loads(node_path.read_text())
    node['spec']['unschedulable'] = True
    save(node_path, node)
if args.route == 'navigation':
    hpas = []
    for n in range(12):
        name = f'worker-{n:02}'
        hpas.append(dict(apiVersion='autoscaling/v2',kind='HorizontalPodAutoscaler',
            metadata=dict(name=name,namespace='payments',uid=name+'-current',resourceVersion='1'),
            spec=dict(minReplicas=1,maxReplicas=2,scaleTargetRef=dict(apiVersion='apps/v1',kind='Deployment',name=name)),
            status=dict(conditions=[dict(type='ScalingActive',status='False',reason='FailedGetScale')])))
    save(peer / 'hpa.json', hpas)
    save(peer / 'usability-events.json', [dict(apiVersion='v1', kind='Event',type='Warning',reason='OldTargetFailure',
         message='Previous object only',lastTimestamp=datetime.now(timezone.utc).isoformat(),count=2,
         metadata=dict(name='previous-owner',namespace='payments', uid='event-prev',resourceVersion='13'),
         involvedObject=dict(kind='HorizontalPodAutoscaler',namespace='payments',name='worker-00',uid='previous-incarnation'))])
if args.route == 'helm':
    # A fixture-owned Helm executable. Isolate both its approval and its responses.
    fake = out / 'helm'
    status = dict(name='web', namespace='test', version=1, info=dict(status='deployed', description='Owned release',
        notes='first page '+('x' * 4090)+'LAST NOTES PAGE'), chart=dict(metadata=dict(name='web', version='1.0.0')))
    release = dict(name='web',namespace='test',revision='1',updated='2026-01-01',status='deployed',chart='web-1.0.0',app_version='1')
    answers = {'version':'v3.15.4','list':json.dumps([release]),'status':json.dumps(status),'history':'[]','get':'{}'}
    fake.write_text('#!/bin/sh\ncase "$1" in\n' + ''.join(f"{key}) printf '%s' '{answer}';;\n" for key, answer in answers.items()) + '*) exit 1;;\nesac\n')
    fake.chmod(0o700)
    save(out/'helm.json', dict(version=1, path=str(fake), sha256=hashlib.sha256(fake.read_bytes()).hexdigest()))
occupied = None
if args.route == 'forwards':
    occupied = socket.socket()
    occupied.bind(('127.0.0.1',0))
    occupied.listen()
    reserved = occupied.getsockname()[1]
    pods = json.loads((peer/'visual-pods.json').read_text())
    pod = next(p for p in pods if p['metadata']['name']=='api-gateway-6f9c7b-z7m2q')
    pod['spec']['containers'][0]['ports'] = [
        dict(name=name,containerPort=port,protocol='TCP') for name,port in [('busy',reserved),('http',8080),('metrics',9090)]]
    save(peer/'visual-pods.json',pods)
def forwards():
    click('Pods')
    state('ports-pod',['Actions for api-gateway-6f9c7b-z7m2q'])
    click('Actions for api-gateway-6f9c7b-z7m2q')
    click('Forward port')
    state('ports',['Forward port busy to a chosen local port'])
    click('Forward port metrics')
    state('metrics-live', ['Stop forwarding port metrics'])
    click('Forward port http')
    state('two-live', ['Forwards · 2 running', 'Stop forwarding port http', 'Stop forwarding port metrics'])
    click('Forward port busy to a chosen local port')
    click(f'Forward port {reserved} to the chosen local port')
    state('bind-error', ['That local port is in use', 'Forwards · 2 running'])
    click('Forwards · 2 running')
    click('Stop all')
    state('stopped',['Forwards · 0 running', 'That local port is in use',f'Forward api-gateway-6f9c7b-z7m2q · {reserved} again'],['label="Stop all"'])
def helm():
    click('Helm releases')
    state('release-list',['Release test/web'])
    click('Release test/web')
    state('notes-first',['Next notes','first page'])
    click('Next notes')
    state('notes-last',['LAST NOTES PAGE','Previous notes'])
def operations():
    click('Deployments')
    row = 'Actions for owned-operation'
    state('deployment', [row, 'Live updates denied'])
    click('Watch error details')
    state('rbac-expanded', ['Live updates denied', 'Access denied by Kubernetes RBAC'])
    click('Watch error details')
    click(row)
    state('verbs', ['Restart', 'Scale'], ['Restart…','Scale…'])
    click('Edit')
    state('clean-editor', ['Reload from cluster'], ['Keep draft & close','label="Discard draft"','Apply reviewed change'])
    for n in range(2):
        click('Reload from cluster')
        state('clean-reload-'+str(n), ['Reloaded from cluster.'], ['Retained local draft'])
    click('Close')
    click('Deployments')
    click(row)
    click('Restart')
    state('paused', ['Pods will restart after the Deployment resumes'], ['Review restart'])
    click('Operation target details')
    state('pinned-identity', ['UID visual-operation-uid'])
    click('Restart')
    state('accepted', ['Restart requested for owned-operation'], ['label="Done"'])
    click(row)
    click('Scale')
    click('Increase replicas')
    click('Review scale')
    state('admitted-scale',['Replicas: 1 → 6 (requested 2)','Scale to 6'])
    click('Cancel')
    click(row)
    click('Roll back')
    state('ordered-history',['Roll back to Revision 40','Older revisions','Review roll back'],['Roll back to Revision 41'])
    click('Older revisions')
    state('older-history',['Roll back to Revision 1','Newer revisions'])
    click('Roll back to Revision 8')
    click('Review roll back')
    state('template-review',['serviceAccountName','batch-runner'])
    click('Back')
    state('editable-history',['Older revisions','Review roll back'])
    click('Cancel')
    click('CronJobs')
    state('cron-list',['nightly-report'])
    click('nightly-report')
    click('Resource actions')
    click('Run now')
    state('job-name',['nightly-report-manual-'])
    send('clickax Job name#2', 'wait 0.2', 'type -batch-')
    edited = state('edited-job-name', ['-batch-'])
    entered = re.search(r'AXTextField [^\n]*label="Job name" value="([a-z0-9-]+)"', edited).group(1)
    assert '-batch-' in entered
    click('Review run now')
    state('job-review',[f'Creates Job {entered} from this CronJob'])
    click('Back')
    state('job-back',[f'value="{entered}"','Review run now'])
def paired():
    click('Cluster')
    click('Nodes')
    state('nodes', ['worker-01'])
    click('worker-01')
    click('Resource actions')
    click('Uncordon')
    state('uncordon-review', ['New Pods can schedule on this Node again.', 'label="Uncordon"'])
    click('Uncordon')
    state('uncordoned', ['Uncordon requested for worker-01'])
    click('Resource actions')
    state('paired-verb', ['value="Cordon"'], ['value="Uncordon"'])
    state('refreshed-node', ['Schedulable'], ['Ready · Cordoned', 'Cordoned · v1.34.0'], timeout=5)
def navigation():
    tree = state('current-identity', ['OldTargetFailure', 'Recent warnings', 'worker-00', 'Next issues'])
    attention, warnings = tree.split('label="Recent warnings"', 1)
    assert 'OldTargetFailure' not in attention and 'OldTargetFailure' in warnings
    click('Next issues')
    state('older-issues', ['worker-11', '9–12 of 12'])
    click('Events')
    state('events-list', ['previous-owner', 'Events'])
    click('Pods')
    click('Logs for api-gateway-6f9c7b-z7m2q')
    click('Log level filter')
    click('Filter logs: Trace')
    state('filtered', ['20 loaded', '0 match Trace', 'Clear log filters'])
    click('Clear log filters')
    state('restored', ['20 loaded', 'Lines 1'], ['0 match Trace'])
    click('Overview')
    click('Investigate Pods')
    state('investigate-pods', ['label="Needs attention" selected', 'label="Search pods"'])
    click('All')
    click('Overview')
    send('appkey cmd+p','wait 0.4','type west')
    state('other-context', ['Connect to Production','west'])
    send('key Return')
    state('other-overview', ['Production · Offline'], ['Inspect payments / checkout-api','worker-00','OldTargetFailure','/ 4 ready'])
try:
    subprocess.run([capture, 'launch', '--app', args.app, '--settings', settings, '--out', out], check=True)
    time.sleep(1)
    send('reopen', 'resize 1280 1000' if args.route == 'forwards' else 'resize 1280 820')
    if args.route == 'first-launch':
        state('first-launch',['Choose kubeconfig','Manage connections'])
        click('Manage connections')
        state('empty-connections',['Add kubeconfig'],['Forget remembered plugin approvals'])
        click('Close settings')
        click('Choose kubeconfig')
        time.sleep(1)
        windows = send('windows')
        assert 'OpenPanel' in windows or 'Add kubeconfig' in windows, windows
        print('PASS explicit-file-picker', flush=True)
    else:
        click('Connect Production')
        state('connected', ['Browse Deployments', 'east'])
        {'operations':operations, 'navigation':navigation, 'helm':helm,'forwards':forwards,'paired':paired}[args.route]()
finally:
    if occupied is not None:
        occupied.close()
    if (out / 'process.json').exists():
        subprocess.run([capture, 'stop', '--out', out], check=True)
