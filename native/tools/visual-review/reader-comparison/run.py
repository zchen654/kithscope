#!/usr/bin/env python3
"""Run the Mac log-reader comparison against the same deterministic synthetic stream."""
import argparse
import json
import os
from pathlib import Path
import platform
import subprocess

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--out', required=True, type=Path, help='fresh directory under native/artifacts')
parser.add_argument('--runs', type=int, choices=range(1, 11), default=3, metavar='1..10')
args = parser.parse_args()
out = args.out.resolve()
if platform.system() != 'Darwin' or not out.is_relative_to(ROOT / 'native/artifacts'):
    parser.error('choose a Mac and an output directory under native/artifacts')
out.mkdir(exist_ok=False, parents=True)
lib = out / 'Probe.dylib'
subprocess.run(['clang', '-fobjc-arc', '-fblocks', '-framework', 'AppKit', '-dynamiclib',
                HERE / 'Probe.m', '-o', lib], check=True)
build = subprocess.run([ROOT / 'native/scripts/cargo-local', 'build', '-p', 'kithscope-app',
                        '--example', 'reader_comparison', '--locked', '--offline', '--message-format=json'],
                       cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True)
exe = next(msg['executable'] for msg in map(json.loads, build.stdout.splitlines())
           if msg.get('executable') and msg['target']['name'] == 'reader_comparison')
env = dict(os.environ, KITHSCOPE_READER_PROBE='1', DYLD_INSERT_LIBRARIES=str(lib))
failed = []
for run in range(1, args.runs+1):
    for mode in ('native', 'stock', 'anchored'):
        run_env = env
        if mode == 'anchored' and run == 1:
            run_env = dict(env, KITHSCOPE_READER_CAPTURE=str(out / 'editor.png'))
        result = subprocess.run([exe, mode], env=run_env, timeout=45, capture_output=True, text=True)
        (out / f'{run}-{mode}.jsonl').write_text(result.stdout)
        (out / f'{run}-{mode}.stderr').write_text(result.stderr)
        result.check_returncode()
        states = {item['stage']: item for item in map(json.loads, result.stdout.splitlines())}
        copy = states['copy']
        checks = dict(copy=copy['exact'] and copy['selected'] and copy['newlines'] == 2,
                      selection_freeze=copy['frozen'] and copy['new_records'] >= 2)
        if mode == 'anchored':
            notes = states['annotations']
            for key in ('copy_skipped_note', 'rotor', 'reset_selection', 'tail_visible'):
                checks[key] = notes[key]
            checks['no_undo_history'] = not notes['can_undo']
        for i, row in enumerate((16,27)):
            initial = states[f'{i}-initial']
            checks[f'{i}-setup'] = initial['row'] == row and initial['column'] > 0
            previous = initial
            for event in ('expand', 'collapse', 'unwrap', 'rewrap'):
                actual = states[f'{i}-{event}']
                checks[f'{i}-{event}'] = (actual['row'] == row if event == 'unwrap'
                                            else actual['top'] == initial['top'])
                checks[f'{i}-{event}-layout'] = (actual['expanded'] == (event == 'expand')
                                                 and actual['wrap'] == (event != 'unwrap'))
                checks[f'{i}-{event}-live'] = (actual['ingested'] > previous['ingested']
                                               and actual['displayed'] == actual['ingested'])
                previous = actual
        problems = [k for k,v in checks.items() if not v]
        print(f'{run} {mode}: {", ".join(problems) if problems else "PASS"}', flush=True)
        if mode != 'stock' or any(k not in ('0-unwrap','0-rewrap','1-unwrap','1-rewrap') for k in problems):
            failed.extend(problems)
if failed:
    raise SystemExit('A required comparison check failed; see the per-run records.')
