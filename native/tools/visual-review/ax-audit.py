#!/usr/bin/env python3
"""List accessibility problems in a sweep's tree dumps (sweep.py run/*.ax.txt).

  ax-audit.py native/artifacts/review/sweep/light/run

Reports, per step: controls VoiceOver would announce with no name (a button,
checkbox, field, link, menu item or switch without label, title or value),
and buttons on one screen that share a name, which a VoiceOver user cannot
tell apart. Prints Markdown.
"""
import re
import sys
from collections import Counter
from pathlib import Path

CONTROLS = {'AXButton', 'AXCheckBox', 'AXRadioButton', 'AXPopUpButton', 'AXTextField', 'AXTextArea',
            'AXLink', 'AXMenuItem', 'AXMenuButton', 'AXSlider', 'AXSwitch', 'AXComboBox', 'AXTab', 'AXDisclosureTriangle'}
LINE = re.compile(r'^\s*(AX\w+) <[^>]*>(.*?)(?: @-?\d+,-?\d+ \d+x\d+)?$')
FIELD = re.compile(r'(label|title|value)="((?:[^"\\]|\\.)*)"')

run = Path(sys.argv[1])
unnamed, shared = [], []
for dump in sorted(run.glob('*.ax.txt')):
    step = dump.name[:-len('.ax.txt')]
    names = Counter()
    for raw in dump.read_text().splitlines():
        m = LINE.match(raw)
        # The window's own close, minimize and zoom buttons are AppKit's.
        if not m or m.group(1) not in CONTROLS or '<_NSTheme' in raw:
            continue
        fields = dict(FIELD.findall(m.group(2)))
        name = fields.get('label') or fields.get('title') or ''
        if not (name or fields.get('value')):
            unnamed.append((step, raw.strip()[:140]))
        elif m.group(1) == 'AXButton':
            names[name] += 1
    shared += [(step, n, k) for n, k in names.items() if k > 1]
print('## Unnamed controls\n')
print('\n'.join(f'- {s}: `{l}`' for s, l in unnamed) or '- none')
print('\n## Buttons sharing a name on one screen\n')
print('\n'.join(f'- {s}: "{n}" ×{k}' for s, n, k in shared) or '- none')
