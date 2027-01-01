"""CEF off-screen (C3's source) against Chrome, from the files the c3-spike workflow writes. Markdown on stdout.

    python3 spike/c3/report.py <out dir>
"""
import json, statistics, struct, sys, zlib, os

out = sys.argv[1]

def load(name):
    try:
        with open(os.path.join(out, name)) as f:
            return json.load(f)
    except Exception:
        return None

def png_gray(path):
    """Luminance of an 8-bit RGB or RGBA PNG, non-interlaced, as rows of floats."""
    data = open(path, 'rb').read()
    pos, chunks, w, h, ct = 8, b'', 0, 0, 0
    while pos < len(data):
        n, kind = struct.unpack('>I4s', data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b'IHDR':
            w, h, depth, ct = struct.unpack('>IIBB', body[:10])
        elif kind == b'IDAT':
            chunks += body
        pos += 12 + n
    raw = zlib.decompress(chunks)
    bpp = 4 if ct == 6 else 3
    stride = w * bpp
    rows, prev, i = [], bytearray(stride), 0
    for _ in range(h):
        f = raw[i]; line = bytearray(raw[i + 1:i + 1 + stride]); i += 1 + stride
        for x in range(stride):
            a = line[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if f == 1: line[x] = (line[x] + a) & 255
            elif f == 2: line[x] = (line[x] + b) & 255
            elif f == 3: line[x] = (line[x] + ((a + b) >> 1)) & 255
            elif f == 4:
                p = a + b - c; pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        rows.append([0.299 * line[x] + 0.587 * line[x + 1] + 0.114 * line[x + 2] for x in range(0, stride, bpp)])
        prev = line
    return rows

def bgra_gray(path, w, h):
    data = open(path, 'rb').read()
    return [[0.299 * data[(y * w + x) * 4 + 2] + 0.587 * data[(y * w + x) * 4 + 1] + 0.114 * data[(y * w + x) * 4] for x in range(w)] for y in range(h)]

def edges(rows):
    """The bench's edge energy: mean |4L - its four neighbours| (`bench/smooth/chrome.ts`, `compare`)."""
    h, w = len(rows), len(rows[0])
    s = 0.0
    for y in range(1, h - 1):
        r, up, dn = rows[y], rows[y - 1], rows[y + 1]
        for x in range(1, w - 1):
            s += abs(4 * r[x] - r[x - 1] - r[x + 1] - up[x] - dn[x])
    return s / ((w - 2) * (h - 2))

med = lambda v: statistics.median(v) if v else float('nan')
def fmt(v, d=0):
    return '—' if v is None or (isinstance(v, float) and v != v) else f'{v:.{d}f}'

print('## C3: Chromium off-screen (CEF, shared texture) against Chrome, macOS runner\n')
for scale in (1, 2):
    cef, chrome = load(f'cef-{scale}.json'), load(f'chrome-{scale}.json')
    print(f'### Device pixel ratio {scale}\n')
    if not cef:
        print('CEF did not run (see the log).\n'); continue
    page = cef.get('page', {})
    lat = (page.get('react') or {}).get('r', {}).get('lat', [])
    n = len(cef.get('clickMs', []))
    w60 = cef.get('wheel60') or {}
    cores = cef.get('coresWheel60') or {}
    long60 = (page.get('long60') or {}).get('r', {})
    in_page_wheel = long60.get('scrollLat', [])
    print('| | CEF off-screen | Chrome |')
    print('|---|---|---|')
    print(f"| Frames as shared textures | {cef.get('sharedTextureFrames')} of {cef.get('frames')}, {cef.get('frameSize')} px | — |")
    print(f"| First paint (ms): CEF load → green on the texture; Chrome's own FCP | {fmt(cef.get('firstGreenMs'))} (page FCP {fmt((page.get('react') or {}).get('fcp'))}) | {fmt((chrome or {}).get('firstPaint'))} |")
    if chrome:
        cl, ke = chrome.get('click', []), chrome.get('key', [])
    else:
        cl = ke = []
    print(f"| Click → frame, in page (ms, median) | {fmt(med(lat[:15]))} | {fmt(med(cl))} |")
    # CEF's synthetic key events carry no usable event.timeStamp, so the page cannot time them: end to end only.
    print(f"| Key → frame, in page (ms, median) | — | {fmt(med(ke))} |")
    print(f"| Click → texture changed, end to end (ms, median) | {fmt(med(cef.get('clickMs', [])))} | — |")
    print(f"| Key → texture changed, end to end (ms, median) | {fmt(med(cef.get('keyMs', [])))} | — |")
    print(f"| Wheel step → texture changed, end to end (ms, median) | {fmt(med(cef.get('wheelMs', [])))} | {fmt(med((chrome or {}).get('wheel', [])))} (in page) |")
    sc = (chrome or {}).get('scroll', {})
    print(f"| Wheel at 60 Hz: frames that moved, per second | {fmt(w60.get('changedPerSecond'), 1)} | {fmt(sc.get('fps'), 1)} |")
    print(f"| … longest gap (ms) | {fmt(w60.get('worstGapMs'))} | {fmt(sc.get('worstGap'))} |")
    by = ', '.join(f'{k} {v:.2f}' for k, v in sorted((cores.get('byKind') or {}).items(), key=lambda kv: -kv[1]) if v > 0.005)
    print(f"| Processor while the wheel turns (cores) | {fmt(cores.get('total'), 2)} ({by}) | {fmt((chrome or {}).get('cpu'), 2)} |")
    still = cef.get('coresStill') or {}
    print(f"| Processor, page still (cores) | {fmt(still.get('total'), 2)} | — |")
    dump = cef.get('dump')
    png = os.path.join(out, f'chrome-{scale}.png')
    raw = os.path.join(out, os.path.basename(dump['file'])) if dump else ''
    if dump and os.path.exists(raw) and os.path.exists(png):
        e_cef = edges(bgra_gray(raw, dump['width'], dump['height']))
        e_chrome = edges(png_gray(png))
        print(f"| Sharpness of the quality page (edge energy, more is sharper) | {e_cef:.2f} ({dump['width']}×{dump['height']}) | {e_chrome:.2f} |")
    print()
