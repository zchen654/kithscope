#!/usr/bin/env python3
"""The promo video and the README hero loop, from real motion of a diagnostic Kithscope copy.

Drives `Kithscope UI Fixtures.app` (prepare-fixture-app.py) with the in-process capture
library on one synthetic cluster, `large-fixture.py --demo --context prod-us-east`
(10,000 Pods across 500 namespaces, changing live). Each shot is recorded from the app's
own window at 60 fps by `promo-kit` (ScreenCaptureKit: the window alone, real glass, even
when covered), so the screen can stay in use. Every click, key and scroll is logged with
its time and place, and `promo-kit overlay` draws the system pointer, click ripples and
key caps from that log. The user's kubeconfig and settings are never read.

Writes `kithscope-promo.mp4` (1920x1080, 60 fps, no audio) to `--out` (under
native/artifacts, never committed) and the README hero loop to `docs/media/hero.webp`.
`--compose-only` re-cuts the shots already recorded in `--out`.

  promo.py --app APP --kubeconfig DEMO/selected.kubeconfig --out native/artifacts/promo
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
CAPTURE = ROOT / 'native/tools/packaged-capture/capture'
KIT_SOURCE = Path(__file__).with_name('promo-kit.swift')
ICON = ROOT / 'native/assets/app-icon/Kithscope.png'
MEDIA = ROOT / 'docs/media'
p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument('--app', type=Path)
p.add_argument('--kubeconfig', type=Path, help='large-fixture.py --demo --context prod-us-east')
p.add_argument('--out', type=Path, required=True)
p.add_argument('--compose-only', action='store_true')
a = p.parse_args()
out = a.out.resolve()
if not out.is_relative_to(ROOT / 'native/artifacts'):
    p.error('The promo stays under native/artifacts/ (not committed).')
if not a.compose_only and not (a.app and a.kubeconfig):
    p.error('Give --app and --kubeconfig, or --compose-only.')
clips, work = out / 'clips', out / 'work'
for d in (clips, work):
    d.mkdir(parents=True, exist_ok=True)
kit = out / 'promo-kit'
if not kit.exists() or kit.stat().st_mtime < KIT_SOURCE.stat().st_mtime:
    subprocess.run(['swiftc', '-O', str(KIT_SOURCE), '-o', str(kit)], check=True)

W, H, FPS = 1920, 1080, 60
ROW = (330, 144)  # the first row, in window points (where the pointer rests)
# The demo cluster names its first failing and first healthy Pod (large-fixture.py --demo).
DEMO = json.loads(((a.kubeconfig.parent if a.kubeconfig else out) / 'demo.json').read_text())
if a.kubeconfig:
    (out / 'demo.json').write_text(json.dumps(DEMO))
CRASHING, RUNNING = DEMO['crashing'], DEMO['running']


# ---------------------------------------------------------------- recording

def window_id(binary):
    pids = subprocess.run(['pgrep', '-f', binary], capture_output=True, text=True).stdout.split()
    script = ('ObjC.import("CoreGraphics");const l=ObjC.castRefToObject($.CGWindowListCopyWindowInfo('
              '$.kCGWindowListOptionOnScreenOnly,0));const pids=[' + ','.join(pids) + '];let id=0;'
              'for(let i=0;i<l.count;i++){const o=ObjC.deepUnwrap(l.objectAtIndex(i));'
              'if(pids.includes(o.kCGWindowOwnerPID)&&o.kCGWindowLayer===0)id=o.kCGWindowNumber;}id')
    return subprocess.run(['osascript', '-l', 'JavaScript', '-e', script], capture_output=True, text=True,
                          check=True).stdout.strip()


KEYS = {'cmd+p': '⌘ P', 'Return': 'Return ↩'}


def record(run, wid, name, seconds, steps, rest):
    """Records one shot while running `steps` one at a time, logging each pointer
    and key event (window points) for the overlay. `rest` is where the pointer
    waits when the shot starts."""
    send = lambda step: subprocess.run([str(CAPTURE), 'send', '--out', str(run), step], capture_output=True,
                                       text=True).stdout
    recorder = subprocess.Popen([str(kit), 'record', wid, str(seconds), str(clips / f'{name}.mov')],
                                stdout=subprocess.PIPE, text=True)
    size = recorder.stdout.readline().split()  # "recording W H": frames flow from here
    start = time.monotonic()
    events = [dict(t=0.0, kind='point', x=rest[0], y=rest[1])]
    failed = []
    for step in steps:
        word, _, args = step.partition(' ')
        if word == 'wait':
            time.sleep(float(args))
            continue
        before = time.monotonic() - start
        result = send(step)
        at = (before + time.monotonic() - start) / 2
        if ' error ' in result:
            failed.append(result.strip())
        coords = re.search(r'ok (\d+),(\d+)', result)
        if word == 'clickax' and coords:
            events.append(dict(t=at, kind='click', x=int(coords[1]), y=int(coords[2])))
        elif word in ('click', 'scroll'):
            x, y = map(int, args.split()[:2])
            events.append(dict(t=at, kind='click' if word == 'click' else 'point', x=x, y=y))
        elif word == 'key' and args in KEYS:
            events.append(dict(t=at, kind='key', label=KEYS[args]))
    recorder.wait()
    (clips / f'{name}.json').write_text(json.dumps(dict(width=int(size[1]), height=int(size[2]), scale=2,
                                                        seconds=seconds, events=events)))
    if failed:
        raise SystemExit(f'{name}: ' + '; '.join(failed))
    print(name, flush=True)


def typed(text, pause=0.07):
    return [s for ch in text for s in (f'type {ch}', f'wait {pause}')]


def shots():
    settings = work / 'settings.json'
    settings.write_text(json.dumps(dict(
        version=1, appearance='dark', accent='default', selectedConnection=0, hideTimestamps=False,
        reduceMotion=False, unwrappedLogs=False,
        connections=[dict(name='Production', path=str(a.kubeconfig.resolve()), context='prod-us-east', namespace='',
                          namespaces=[])])))
    settings.chmod(0o600)
    run = work / 'run'
    binary = str((a.app / 'Contents/MacOS/kithscope-native').resolve())
    subprocess.run([str(CAPTURE), 'launch', '--app', str(a.app), '--settings', str(settings), '--out', str(run)],
                   check=True, capture_output=True)
    send = lambda *c: subprocess.run([str(CAPTURE), 'send', '--out', str(run), *c], capture_output=True,
                                     text=True).stdout
    try:
        time.sleep(3)
        send('reopen', 'resize 1440 900', 'wait 2')
        # The first connection can land before the fixture answers: retry until Pods is there.
        for _ in range(4):
            send('clickax Connect Production', 'wait 6')
            if ' ok ' in send('clickax Pods'):
                break
        else:
            raise SystemExit('the demo cluster never connected')
        send('wait 3', 'clickax Overview', 'wait 2')
        wid = window_id(binary)
        record(run, wid, 'overview', 3.2, ['wait 0.5', 'scroll 700 300 0 1 16', 'wait 2.4'], (900, 560))
        record(run, wid, 'live', 4.2, ['clickax Pods', 'wait 3.6'], (700, 300))
        record(run, wid, 'scroll', 3.4, ['wait 0.2', 'scroll 820 520 -80 50 12', 'wait 0.1',
                                        'scroll 820 520 -110 50 12', 'wait 0.5', 'scroll 820 520 160 60 8',
                                        'wait 0.6'], (820, 520))
        # Churn stops (its Pods come back up) so the filtered list holds still.
        (a.kubeconfig.parent / 'churn').unlink(missing_ok=True)
        send('wait 1.5')
        record(run, wid, 'attention', 3.2, ['wait 0.5', 'clickax Needs attention', 'wait 2.2'], (820, 400))
        record(run, wid, 'inspect', 3.4, ['wait 0.5', f'clickax {CRASHING}', 'wait 2.4'], (1240, 70))
        record(run, wid, 'crashlogs', 3.6, ['wait 0.4', f'clickax Current logs for container {DEMO["crashing_container"]}',
                                           'wait 2.8'],
               ROW)
        send(f'clickax Close Logs · {CRASHING}', 'wait 0.6', 'clickax All', 'wait 1.2', 'key Escape', 'wait 0.6')
        record(run, wid, 'stream', 7.0, ['wait 0.3', f'clickax {RUNNING}', 'wait 1.2',
                                        f'clickax Current logs for container {DEMO["running_container"]}', 'wait 2.4',
                                        'clickax Find in logs', 'wait 0.3', *typed('campaign', 0.08), 'wait 1.2'],
               (700, 500))
        send(f'clickax Close Logs · {RUNNING}', 'wait 0.6', 'key Escape', 'wait 0.6', 'clickax Overview', 'wait 1.2')
        record(run, wid, 'goto', 4.6, ['wait 0.4', 'key cmd+p', 'wait 0.7', *typed(CRASHING[-5:], 0.12), 'wait 0.8',
                                      'key Return', 'wait 1.6'], (900, 420))
        send('key Escape', 'wait 0.4', 'clickax Settings', 'wait 1.5')
        themes = ['Theme Dracula', 'Appearance Light', 'Theme Catppuccin', 'Appearance Dark', 'Theme Default']
        record(run, wid, 'themes', 4.0, ['wait 0.3', *[s for t in themes for s in (f'clickax {t}', 'wait 0.55')],
                                        'wait 0.3'], (1000, 600))
    finally:
        (a.kubeconfig.parent / 'churn').touch()
        subprocess.run([str(CAPTURE), 'stop', '--out', str(run)], capture_output=True)


if not a.compose_only:
    shots()


# ---------------------------------------------------------------- composition
#
# Each shot is the window's recording, cropped inside the window (zoom at least 4/3 of
# the 2x frame) and shown as a rounded panel on a dark stage, with its caption in a
# band below. Shots are composed at the recordings' backing scale, so a camera move
# stays sharp, rendered at 60 fps and joined with hard cuts.
MINT, MUTED = '#86e5bd', '#b4c6be'
WX, WY = 480, 180  # the 2880x1800 window in the 3840x2160 frame
FULL = 1.34        # the widest view that stays inside the window


def magick(*args):
    subprocess.run(['magick', *map(str, args)], check=True)


def text(name, points, weight, colour, string):
    path = work / f'text-{name}.png'
    subprocess.run([str(kit), 'text', str(path), str(points), weight, colour, string], check=True)
    return path


def encode(args, target, seconds):
    subprocess.run(['ffmpeg', '-v', 'error', '-y', *args, '-t', f'{seconds:.3f}', '-r', str(FPS), '-c:v', 'libx264',
                    '-crf', '14', '-preset', 'medium', '-pix_fmt', 'yuv420p', str(target)], check=True)
    return target


def stage(w, h):
    """A deep green stage lit from above, with fine grain against banding."""
    path = work / f'stage-{w}x{h}.png'
    if not path.exists():
        magick('-size', f'{w * 2}x{h * 2}', 'radial-gradient:#0f2a20-#030504', '-gravity', 'north', '-crop',
               f'{w}x{h}+0+0', '+repage', '(', '-size', f'{w}x{h}', 'xc:gray50', '-attenuate', '0.3', '+noise',
               'Gaussian', '-colorspace', 'gray', ')', '-compose', 'softlight', '-composite', path)
    return path


def panel_parts(pw, ph):
    """The rounded mask, hairline edge and shadow of a pw x ph panel."""
    r = max(12, pw // 80)
    mask, edge = work / f'mask-{pw}x{ph}.png', work / f'edge-{pw}x{ph}.png'
    if not mask.exists():
        magick('-size', f'{pw}x{ph}', 'xc:black', '-fill', 'white', '-draw', f'roundrectangle 0,0 {pw - 1},{ph - 1} {r},{r}',
               mask)
        magick('-size', f'{pw}x{ph}', 'xc:none', '-fill', 'none', '-stroke', 'rgba(255,255,255,0.14)', '-strokewidth', '2',
               '-draw', f'roundrectangle 1,1 {pw - 2},{ph - 2} {r},{r}', edge)
    return mask, edge


def at(zoom, x, y):
    """The camera at `zoom` centred on window point (x, y), as (zoom, fx, fy); the view
    stays inside the window."""
    zoom = max(zoom, FULL)
    vw, vh = 3840 / zoom, 2160 / zoom
    x = min(max(x, vw / 4), 1440 - vw / 4)
    y = min(max(y, vh / 4), 900 - vh / 4)
    fx = (WX + 2 * x - vw / 2) / (3840 - vw)
    fy = (WY + 2 * y - vh / 2) / (2160 - vh)
    return zoom, round(min(max(fx, 0), 1), 4), round(min(max(fy, 0), 1), 4)


def overlay(name):
    target = work / f'overlay-{name}.mov'
    if not target.exists() or target.stat().st_mtime < (clips / f'{name}.json').stat().st_mtime:
        subprocess.run([str(kit), 'overlay', str(clips / f'{name}.json'), str(target)], check=True)
    return target


def shot(name, clip, start, seconds, caption, camera, size=(W, H)):
    """A recorded clip with its pointer overlay as a panel on the stage. `camera` is
    ((zoom, fx, fy) at the start, the same at the end, seconds to move): one eased
    move, then a hold. The caption sits in the band below the panel."""
    (z0, x0, y0), (z1, x1, y1), move = camera
    frames = max(1, int(move * FPS))
    e = f'(1-pow(1-min(in/{frames},1),3))'  # ease out
    zoom = f'({z0}+({z1}-{z0})*{e})'
    fx, fy = f'({x0}+({x1}-{x0})*{e})', f'({y0}+({y1}-{y0})*{e})'
    cw, ch = size
    band = round(ch * 0.1)
    ph = ch - band - round(ch * 0.025)
    pw = round(ph * 16 / 9) // 2 * 2
    ph = pw * 9 // 16 // 2 * 2
    px, py = (cw - pw) // 2, round(ch * 0.025)
    mask, edge = panel_parts(pw, ph)
    cap = text(f'cap-{name}-{cw}', round(ch * 0.042), 'bold', '#ffffff', caption)
    keys = [e for e in json.loads((clips / f'{clip}.json').read_text())['events'] if e['kind'] == 'key']
    graph = [f'[1:v]fps={FPS},tpad=stop_mode=clone:stop_duration=6,format=rgba[c]',
             f'[2:v]fps={FPS},tpad=stop_mode=clone:stop_duration=6,format=rgba[o]',
             f'[c][o]overlay=shortest=1,pad=3840:2160:{WX}:{WY}:black,'
             f"zoompan=z='{zoom}':x='(iw-iw/zoom)*{fx}':y='(ih-ih/zoom)*{fy}':d=1:s={pw}x{ph}:fps={FPS},format=rgba[z]",
             '[3:v]format=gray[m]', '[z][m]alphamerge[p]', '[p][4:v]overlay[pe]',
             f'[0:v][pe]overlay={px}:{py}:shortest=1[v]',
             '[5:v]format=rgba,fade=in:st=0.05:d=0.25:alpha=1[t]',
             f"[v][t]overlay=x=(W-w)/2:y='{py + ph + (band - round(ch * 0.042) * 1.25) / 2:.0f}+10*max(0,1-(t-0.05)/0.25)'"]
    inputs = ['-loop', '1', '-i', stage(cw, ch), '-ss', str(start), '-i', clips / f'{clip}.mov',
              '-ss', str(start), '-i', overlay(clip), '-loop', '1', '-i', mask, '-loop', '1', '-i', edge,
              '-loop', '1', '-i', cap]
    # Key caps sit on the panel's lower edge while the shortcut shows.
    last = '[out]'
    graph[-1] += last
    for k, e in enumerate(keys):
        t0 = e['t'] - start
        if t0 < -0.8 or t0 > seconds:
            continue
        inputs += ['-loop', '1', '-i', keycap(e['label'], round(ch * 0.04))]
        n = 6 + k
        graph.append(f'[{n}:v]format=rgba,fade=in:st={max(t0, 0):.2f}:d=0.12:alpha=1,'
                     f'fade=out:st={t0 + 1.0:.2f}:d=0.2:alpha=1[k{k}]')
        graph.append(f"{last}[k{k}]overlay=x=(W-w)/2:y={py + ph}-h-{round(ch * 0.04)}:"
                     f"enable='between(t,{max(t0, 0):.2f},{t0 + 1.25:.2f})'[kk{k}]")
        last = f'[kk{k}]'
    graph[-1] = graph[-1][:-len(last)]  # the last stage is the output
    return encode([*inputs, '-filter_complex', ';'.join(graph)], work / f'seg-{name}-{cw}.mp4', seconds)


def keycap(label, points):
    """A shortcut as a dark key cap."""
    path = work / f'keycap-{points}-{abs(hash(label))}.png'
    words = text(f'key-{points}-{abs(hash(label))}', points, 'semibold', '#ffffff', label)
    w, h = map(int, subprocess.run(['magick', 'identify', '-format', '%w %h', str(words)], capture_output=True,
                                   text=True, check=True).stdout.split())
    kw, kh = w + points * 2, h + points
    magick('-size', f'{kw}x{kh}', 'xc:none', '-fill', 'rgba(14,18,16,0.92)', '-stroke', 'rgba(255,255,255,0.22)',
           '-strokewidth', '2', '-draw', f'roundrectangle 1,1 {kw - 2},{kh - 2} {points // 2},{points // 2}', words,
           '-gravity', 'center', '-composite', path)
    return path


def card(name, seconds, layers):
    """A type card on the stage: `layers` are (png, x centre or None, y in the 2x frame,
    appear-at), each rising and fading in, with a gentle settle of the whole card."""
    inputs = ['-loop', '1', '-i', stage(3840, 2160)]
    graph, last = [], '[0:v]'
    for i, (png, x, y, at_) in enumerate(layers, 1):
        inputs += ['-loop', '1', '-i', png]
        graph.append(f'[{i}:v]format=rgba,fade=in:st={at_}:d=0.3:alpha=1[l{i}]')
        xs = '(W-w)/2' if x is None else f'{x}-w/2'
        graph.append(f"{last}[l{i}]overlay=x={xs}:y='{y}+36*pow(max(0,1-(t-{at_})/0.4),3)'[o{i}]")
        last = f'[o{i}]'
    graph.append(f"{last}zoompan=z='1.04-0.04*(1-pow(1-min(in/{int(0.8 * FPS)},1),3))':x='(iw-iw/zoom)/2':"
                 f"y='(ih-ih/zoom)/2':d=1:s={W}x{H}:fps={FPS}")
    return encode([*inputs, '-filter_complex', ';'.join(graph)], work / f'seg-{name}.mp4', seconds)


def join(segments, target, fps=FPS):
    inputs, chain = [], ''
    for i, path in enumerate(segments):
        inputs += ['-i', path]
        chain += f'[{i}:v]settb=AVTB,fps={fps},format=yuv420p[s{i}];'
    chain += ''.join(f'[s{i}]' for i in range(len(segments))) + f'concat=n={len(segments)}:v=1:a=0[v]'
    subprocess.run(['ffmpeg', '-v', 'error', '-y', *inputs, '-filter_complex', chain, '-map', '[v]', '-c:v',
                    'libx264', '-crf', '19', '-preset', 'slow', '-pix_fmt', 'yuv420p', '-movflags', '+faststart',
                    str(target)], check=True)
    return target


def compose():
    icon = work / 'icon.png'
    magick(ICON, '-resize', '380x380', icon)
    tagline = 'A native Mac app for Kubernetes.'
    pods, spaces = f"{DEMO['pods']:,}", DEMO['namespaces']
    segments = [
        card('intro', 1.9, [(icon, None, 560, 0.0), (text('title', 250, 'heavy', '#ffffff', 'Kithscope'), None, 990, 0.15),
                            (text('tagline', 92, 'semibold', MINT, tagline), None, 1290, 0.45)]),
        shot('overview', 'overview', 0.2, 2.6, f'One cluster. {pods} Pods. {spaces} namespaces.',
             (at(FULL, 720, 450), at(1.7, 760, 200), 1.2)),
        shot('live', 'live', 0.9, 2.8, 'Live. Changes land as they happen.',
             (at(FULL, 720, 450), at(1.9, 700, 280), 0.9)),
        shot('scroll', 'scroll', 0.2, 2.4, 'Every Pod in one list, without paging.',
             (at(FULL, 720, 450), at(1.45, 760, 460), 1.0)),
        shot('attention', 'attention', 0.3, 2.5, 'What needs attention, first.',
             (at(1.45, 800, 380), at(1.8, 780, 240), 0.7)),
        shot('inspect', 'inspect', 0.3, 2.8, 'Why it fails, at a glance.',
             (at(1.45, 800, 380), at(1.9, 1110, 330), 1.0)),
        shot('crashlogs', 'crashlogs', 0.3, 3.0, 'Its last run, right there.',
             (at(1.45, 800, 500), at(1.9, 760, 740), 1.0)),
        shot('stream', 'stream', 2.2, 3.4, 'Logs that keep up. Search while they stream.',
             (at(1.8, 760, 740), at(1.95, 760, 750), 3.4)),
        shot('goto', 'goto', 0.3, 3.0, '⌘P to anything.', (at(1.5, 720, 330), at(1.5, 720, 330), 0.1)),
        shot('themes', 'themes', 0.2, 3.3, 'Twelve themes. Light and dark.',
             (at(1.5, 600, 300), at(1.8, 560, 230), 1.0)),
    ]
    cells = [('25 MB', 'zipped app'), ('~45 MB', 'memory on a small cluster'), ('AppKit + Rust', 'no browser engine'),
             ('0', 'accounts, trackers or telemetry')]
    layers = []
    for i, (big, small) in enumerate(cells):
        x, y = (1260, 2580)[i % 2], (540, 1180)[i // 2]
        layers += [(text(f'fact-{i}', 210, 'heavy', '#ffffff', big), x, y, 0.1 + i * 0.1),
                   (text(f'fact-label-{i}', 76, 'medium', MUTED, small), x, y + 290, 0.2 + i * 0.1)]
    segments.append(card('facts', 3.0, layers))
    segments.append(card('end', 3.2, [
        (icon, None, 520, 0.0), (text('end-title', 230, 'heavy', '#ffffff', 'Kithscope'), None, 950, 0.1),
        (text('end-tag', 92, 'semibold', MINT, tagline), None, 1240, 0.3),
        (text('end-foot', 64, 'medium', MUTED, 'Free and open source · macOS 14 or later · Apple silicon'), None, 1460,
         0.6)]))
    promo = join(segments, out / 'kithscope-promo.mp4')
    print(promo.relative_to(ROOT), f'{promo.stat().st_size / 1e6:.1f} MB')

    # README hero: three readable close-ups, made at twice the 880 points GitHub shows.
    hero_size = (1760, 1080)
    hero_shots = [
        shot('live', 'live', 0.9, 3.4, f'Live. {pods} Pods, changes as they happen.',
             (at(2.0, 715, 300), at(2.0, 715, 300), 0.1), hero_size),
        shot('inspect', 'inspect', 0.3, 3.4, 'Why a Pod fails, at a glance.',
             (at(1.9, 1110, 330), at(1.9, 1110, 330), 0.1), hero_size),
        shot('stream', 'stream', 3.0, 3.4, 'Search logs while they stream.',
             (at(2.0, 715, 750), at(2.0, 715, 750), 0.1), hero_size),
    ]
    frames = work / 'hero'
    frames.mkdir(exist_ok=True)
    for f in frames.iterdir():
        f.unlink()
    inputs = [x for s in hero_shots for x in ('-i', s)]
    chain = ''.join(f'[{i}:v]settb=AVTB,fps=15[h{i}];' for i in range(len(hero_shots)))
    chain += ''.join(f'[h{i}]' for i in range(len(hero_shots))) + f'concat=n={len(hero_shots)}:v=1:a=0'
    subprocess.run(['ffmpeg', '-v', 'error', '-y', *inputs, '-filter_complex', chain, str(frames / '%04d.png')],
                   check=True)
    hero = MEDIA / 'hero.webp'
    # Animated WebP (img2webp): GitHub plays it in an <img>, far smaller than a GIF.
    subprocess.run(['img2webp', '-loop', '0', '-lossy', '-q', '88', '-m', '6', '-d', '67',
                    *map(str, sorted(frames.glob('*.png'))), '-o', str(hero)], check=True, capture_output=True)
    print(hero.relative_to(ROOT), f'{hero.stat().st_size / 1e6:.1f} MB')


compose()
