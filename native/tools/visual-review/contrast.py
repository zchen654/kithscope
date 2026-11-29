#!/usr/bin/env python3
"""Kithscope Glass: extends the production pass table with the new surfaces.

WCAG 2.x contrast table for the shipped theme roles (Default, Graphite, Dracula; Light and Dark).

Pairs are the foreground/surface combinations the native UI actually draws.
Text pairs need 4.5:1 (AA normal text). Non-text indicators (status dots,
focus ring, selected-tab underline, input borders) need 3:1 (WCAG 1.4.11).

  contrast.py [--markdown OUT.md] [--json OUT.json]
Exit status 1 when any pair fails.
"""
import argparse
import json
from pathlib import Path

THEMES = Path(__file__).resolve().parents[2] / 'ui/themes'

TEXT_ON = {
    'foreground': ['background', 'card', 'sidebar', 'selection', 'hover', 'raised', 'popover', 'warning-surface', 'danger-surface', 'success-surface', 'neutral-surface'],
    'muted-foreground': ['background', 'card', 'sidebar', 'selection', 'hover', 'raised', 'popover', 'danger-surface', 'warning-surface', 'success-surface', 'neutral-surface'],
    'primary': ['background', 'card', 'sidebar', 'selection', 'hover'],
    'sidebar-accent-foreground': ['sidebar-accent'],
    'success': ['background', 'card', 'sidebar', 'selection', 'hover', 'raised', 'success-surface'],
    'warning': ['background', 'card', 'selection', 'hover', 'raised', 'warning-surface'],
    'destructive': ['background', 'card', 'sidebar', 'selection', 'hover', 'raised', 'danger-surface'],
    'muted-foreground ': [],
    'code': ['background', 'card', 'raised'],
    'foreground ': [],
    'primary-foreground': ['primary'],
}
NON_TEXT_ON = {
    'ring': ['background', 'card', 'sidebar', 'hover'],
    'primary': ['background'],          # selected tab underline, primary fill edge
    'input': ['background', 'card'],    # field borders
    'success': ['background'],          # status dots
    'warning': ['background'],
    'destructive': ['background'],
}


def rgb(value):
    value = value.lstrip('#')
    if len(value) == 3:
        value = ''.join(c * 2 for c in value)
    return [int(value[i:i + 2], 16) / 255 for i in (0, 2, 4)]


def luminance(value):
    lin = [c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in rgb(value)]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


def ratio(a, b):
    la, lb = sorted([luminance(a), luminance(b)], reverse=True)
    return (la + 0.05) / (lb + 0.05)


def rows():
    for path in sorted(THEMES.glob('*.json')):
        doc = json.loads(path.read_text())
        if 'cssVars' not in doc:
            continue
        for mode in ('light', 'dark'):
            roles = doc['cssVars'][mode]
            for table, need, kind in ((TEXT_ON, 4.5, 'text'), (NON_TEXT_ON, 3.0, 'non-text')):
                for fg, grounds in table.items():
                    for bg in grounds:
                        if fg in roles and bg in roles:
                            r = ratio(roles[fg], roles[bg])
                            yield dict(theme=doc['name'], mode=mode, kind=kind, fg=fg, bg=bg,
                                       fg_hex=roles[fg], bg_hex=roles[bg], ratio=round(r, 2), need=need, ok=r >= need)


def composite(top, alpha, bottom):
    t, b = rgb(top), rgb(bottom)
    return '#' + ''.join(f'{round((t[i] * alpha + b[i] * (1 - alpha)) * 255):02x}' for i in range(3))


def glass_rows():
    """Menus and popovers draw `popover` at 95% over whatever is behind them. The
    worst case is the darkest/lightest content: the theme's own foreground."""
    for path in sorted(THEMES.glob('*.json')):
        doc = json.loads(path.read_text())
        if 'cssVars' not in doc:
            continue
        for mode in ('light', 'dark'):
            roles = doc['cssVars'][mode]
            for under in ('background', 'foreground'):
                ground = composite(roles['popover'], 0.95, roles[under])
                for fg in ('foreground', 'muted-foreground'):
                    r = ratio(roles[fg], ground)
                    yield dict(theme=doc['name'], mode=mode, kind='text', fg=fg, bg=f'popover 95% over {under}',
                               fg_hex=roles[fg], bg_hex=ground, ratio=round(r, 2), need=4.5, ok=r >= 4.5)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--markdown', type=Path)
    p.add_argument('--json', type=Path)
    a = p.parse_args()
    data = list(rows()) + list(glass_rows())
    failures = [r for r in data if not r['ok']]
    if a.json:
        a.json.write_text(json.dumps(data, indent=1) + '\n')
    if a.markdown:
        lines = ['| Theme | Mode | Kind | Foreground | Surface | Ratio | Needs | Result |', '|---|---|---|---|---|---|---|---|']
        for r in data:
            lines.append(f"| {r['theme']} | {r['mode']} | {r['kind']} | {r['fg']} `{r['fg_hex']}` | {r['bg']} `{r['bg_hex']}` | {r['ratio']:.2f} | {r['need']} | {'pass' if r['ok'] else '**FAIL**'} |")
        a.markdown.write_text('\n'.join(lines) + '\n')
    for r in failures:
        print(f"FAIL {r['theme']:9} {r['mode']:5} {r['kind']:8} {r['fg']} {r['fg_hex']} on {r['bg']} {r['bg_hex']}: {r['ratio']:.2f} < {r['need']}")
    print(f'{len(data) - len(failures)}/{len(data)} pairs pass')
    raise SystemExit(1 if failures else 0)


if __name__ == '__main__':
    main()
