"""C3 phase 3, from the files the c3-spike workflow's `tauri` job writes. Markdown on stdout.

    python3 spike/c3/analyse.py <out dir>

Two parts:
- CEF inside Tauri's event loop (tauri-<s>.json) beside phase 2's CEF on its own (cef-<s>.json, when present)
  and Chrome (chrome-<s>.json, when present).
- The container dragged and folded, plain (the layer follows the hole) and snap (a still picture stands in the
  hole while it moves): every window capture is read for gaps in the hole and texture outside the container.
  A capture is found by its own pixels (the green border), not by where the page said the hole was, so a
  capture that lands a little after it was asked for is still read correctly.
"""
import json, os, statistics, struct, subprocess, sys

out = sys.argv[1]


def load(name):
    try:
        with open(os.path.join(out, name)) as f:
            return json.load(f)
    except Exception:
        return None


def bmp(path):
    """(width, height, pixel(x, y) -> (r, g, b)) of a BMP, 24 or 32 bits, either row order."""
    d = open(path, 'rb').read()
    off = struct.unpack_from('<I', d, 10)[0]
    w, h = struct.unpack_from('<ii', d, 18)
    bpp = struct.unpack_from('<H', d, 28)[0] // 8
    stride = (w * bpp + 3) & ~3
    top_down = h < 0
    h = abs(h)

    def px(x, y):
        row = y if top_down else h - 1 - y
        i = off + row * stride + x * bpp
        return d[i + 2], d[i + 1], d[i]

    return w, h, px


def kind(c):
    r, g, b = c
    # Magenta, cyan, or a blend of the two where a band's edge falls between pixels (blue full, red + green ~255).
    if b > 200 and 190 < r + g < 320 and abs(r - g) > 0 or (r > 200 and g < 80 and b > 200) or (r < 80 and g > 200 and b > 200):
        return 'texture'
    if r > 220 and g > 220 and b < 90:
        return 'menu'
    if g > 150 and r < 80 and b < 80:
        return 'green'
    return 'other'


def read_capture(png, tmp):
    subprocess.run(['/usr/bin/sips', '-s', 'format', 'bmp', png, '--out', tmp], capture_output=True)
    w, h, px = bmp(tmp)
    s = w / 1000.0
    top = h - 700 * s  # the capture includes the title bar
    at = lambda x, y: kind(px(min(w - 1, int(x * s)), min(h - 1, int(top + y * s))))
    # The container: the green border and header, found on a 2 px grid.
    greens = [(x, y) for y in range(0, 700, 2) for x in range(0, 1000, 2) if at(x, y) == 'green']
    if not greens:
        return None
    L = min(x for x, _ in greens); R = max(x for x, _ in greens)
    T = min(y for _, y in greens); B = max(y for _, y in greens)
    hole = (L + 3, T + 31, R - 3, B - 3)  # inside the 3 px border, under the 28 px header
    # The menu over the hole, with its 1 px dark border and a margin: not the page, and not a gap either.
    menus = [(x, y) for y in range(T, B + 1, 2) for x in range(L, R + 1, 2) if at(x, y) == 'menu']
    mb = (min(x for x, _ in menus) - 3, min(y for _, y in menus) - 3, max(x for x, _ in menus) + 3, max(y for _, y in menus) + 3) if menus else None
    inside = gap = 0
    if hole[3] - hole[1] > 4:
        for y in range(hole[1] + 1, hole[3] - 1, 2):
            for x in range(hole[0] + 1, hole[2] - 1, 2):
                if mb and mb[0] <= x <= mb[2] and mb[1] <= y <= mb[3]:
                    continue
                k = at(x, y)
                inside += 1
                if k != 'texture':
                    gap += 1
    # The gap a person sees: on each side, the rows or columns next to the border where the page is missing
    # (dark: the window behind showing through), counted at full resolution from the border inwards.
    edge = {}
    if hole[3] - hole[1] > 8:
        def dark_line(points):
            ks = [at(x, y) for x, y in points]
            ks = [k for k in ks if k != 'menu']
            return bool(ks) and sum(1 for k in ks if k == 'other') > 0.6 * len(ks)
        def run(lines):
            n = 0
            for pts in lines:
                if not dark_line(pts):
                    break
                n += 1
            return n
        xs = range(hole[0] + 4, hole[2] - 4, 3)
        ys = range(hole[1] + 4, hole[3] - 4, 3)
        edge = {
            'top': run([[(x, y) for x in xs] for y in range(hole[1], hole[1] + 60)]),
            'bottom': run([[(x, y) for x in xs] for y in range(hole[3], hole[3] - 60, -1)]),
            'left': run([[(x, y) for y in ys] for x in range(hole[0], hole[0] + 60)]),
            'right': run([[(x, y) for y in ys] for x in range(hole[2], hole[2] - 60, -1)]),
        }
    stray = sum(1 for y in range(0, 700, 4) for x in range(0, 1000, 4)
                if not (L - 2 <= x <= R + 2 and T - 2 <= y <= B + 2) and at(x, y) == 'texture')
    return {'gapPercent': 100.0 * gap / inside if inside else 0.0, 'edgeGapPx': max(edge.values()) if edge else 0, 'edges': edge,
            'strayPoints': stray, 'folded': hole[3] - hole[1] <= 4}


PHASE = {'move-start': 'moving', 'fold': 'folded', 'still': 'still', 'settled': 'still', 'end': 'still'}

med = lambda v: statistics.median(v) if v else float('nan')
fmt = lambda v, d=0: '—' if v is None or (isinstance(v, float) and v != v) else f'{v:.{d}f}'


def cores(j, key):
    v = (j or {}).get(key) or {}
    by = ', '.join(f'{k} {x:.2f}' for k, x in sorted((v.get('byKind') or {}).items(), key=lambda kv: -kv[1]) if x > 0.005)
    return f"{fmt(v.get('total'), 2)} ({by})" if v else '—'


print('## C3 phase 3: CEF inside Tauri\'s event loop (tao 0.37.1, wry 0.57.0), the pump scheduled by CEF\n')
for scale in (1, 2):
    t, c, ch = load(f'tauri-{scale}.json'), load(f'cef-{scale}.json'), load(f'chrome-{scale}.json')
    if not t:
        print(f'### {scale}×: the Tauri run wrote nothing (see its log)\n')
        continue
    print(f'### {scale}×\n')
    print(f"NSApplication: `{json.dumps(t.get('nsApp'))}`; CEF given work {fmt(t.get('pumpsPerSecond'), 0)} times a second.\n")
    print('| | CEF in Tauri, scheduled pump | CEF alone, polled (phase 2) | Chrome |')
    print('|---|---|---|---|')

    def g(*path):
        def f(j):
            for p in path:
                j = j.get(p) if isinstance(j, dict) else None
            return j
        return f
    print(f"| Frames as shared textures | {t.get('sharedTextureFrames')} of {t.get('frames')} | {c.get('sharedTextureFrames') if c else '—'} of {c.get('frames') if c else '—'} | — |")
    print(f"| Wheel at 60 Hz: frames that moved, per second | {fmt(g('wheel60', 'changedPerSecond')(t), 1)} | {fmt(g('wheel60', 'changedPerSecond')(c), 1) if c else '—'} | {fmt(g('scroll', 'fps')(ch), 1) if ch else '—'} |")
    print(f"| … longest gap (ms) | {fmt(g('wheel60', 'worstGapMs')(t))} | {fmt(g('wheel60', 'worstGapMs')(c)) if c else '—'} | {fmt(g('scroll', 'worstGap')(ch)) if ch else '—'} |")
    print(f"| Click → texture changed, end to end (ms, median) | {fmt(med(t.get('clickMs', [])))} | {fmt(med(c.get('clickMs', []))) if c else '—'} | — |")
    print(f"| Key → texture changed, end to end (ms, median) | {fmt(med(t.get('keyMs', [])))} | {fmt(med(c.get('keyMs', []))) if c else '—'} | — |")
    print(f"| Wheel step → texture changed, end to end (ms, median) | {fmt(med(t.get('wheelMs', [])))} | {fmt(med(c.get('wheelMs', []))) if c else '—'} | — |")
    lat = lambda j: med(((j or {}).get('page', {}).get('react') or {}).get('r', {}).get('lat', [])[:15])
    print(f"| Click → frame, in page (ms, median) | {fmt(lat(t))} | {fmt(lat(c)) if c else '—'} | {fmt(med(ch.get('click', []))) if ch else '—'} |")
    print(f"| First paint at the react page (ms) | {fmt(t.get('firstGreenMs'))} | {fmt(c.get('firstGreenMs')) if c else '—'} | {fmt(ch.get('firstPaint')) if ch else '—'} |")

    print(f"| Processor while the wheel turns (cores) | {cores(t, 'coresWheel60')} | {cores(c, 'coresWheel60')} | {fmt(ch.get('cpu'), 2) if ch else '—'} |")
    print(f"| Processor, page still (cores) | {cores(t, 'coresStill')} | {cores(c, 'coresStill')} | — |")
    print()

print('## The container dragged and folded: the live layer, and the snapshot remedy\n')
print('Edge gap: rows or columns of missing page next to the container\'s border (CSS px, the worst side). Gap: share of the hole (menu excepted) not showing the page. Stray: texture found outside the container.\n')
print('| | mode | captures | edge gap px, median | edge gap px, worst | captures with an edge gap | gap % worst | stray points, worst |')
print('|---|---|---|---|---|---|---|---|')
detail = []
for scale in (1, 2):
    for mode in ('plain', 'snap'):
        j = load(f'{mode}-{scale}.json')
        if not j:
            print(f'| {scale}× | {mode} | — (no run) | | | | | |')
            continue
        caps = os.path.join(out, f'{mode}-{scale}')
        by = {}
        for cap in j.get('captures', []):
            if not cap.get('ok') or cap['markBefore'] != cap['markAfter']:
                continue
            phase = PHASE.get(cap['markBefore'])
            if not phase:
                continue
            r = read_capture(os.path.join(caps, cap['file']), os.path.join(caps, 'tmp.bmp'))
            if r:
                by.setdefault(phase, []).append(r)
        for phase in ('moving', 'folded', 'still'):
            rs = by.get(phase, [])
            gaps = [r['gapPercent'] for r in rs]
            e = [r['edgeGapPx'] for r in rs]
            print(f"| {scale}× {phase} | {mode} | {len(rs)} | {fmt(med(e))} | {fmt(max(e) if e else None)} | {sum(1 for x in e if x > 0)} | {fmt(max(gaps) if gaps else None, 1)} | {max((r['strayPoints'] for r in rs), default=0)} |")
        page = j.get('page') or {}
        detail.append(f"- {scale}× {mode}: frames presented while moving {fmt(j.get('framesPerSecondMoving'), 1)}/s, hole messages {fmt(j.get('holeMessagesPerSecondMoving'), 1)}/s; "
                      f"cores still {cores(j, 'coresStill')}, moving {cores(j, 'coresMoving')}"
                      + (f"; snapshot made in {', '.join(fmt(x, 1) for x in j.get('snapshotMs', []))} ms, in the hole after {', '.join(fmt(x) for x in page.get('freezeMs', []))} ms" if mode == 'snap' else ''))
print()
print('\n'.join(detail))
