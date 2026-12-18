"""CI captures of the actual app window. Locate the test card by its green border."""
import json
import os
import struct
import subprocess
import sys
import tempfile


def image(path):
    with tempfile.TemporaryDirectory() as work:
        bmp = os.path.join(work, 'capture.bmp')
        subprocess.run(['sips', '-s', 'format', 'bmp', path, '--out', bmp], check=True, stdout=subprocess.DEVNULL)
        with open(bmp, 'rb') as src:
            data = src.read()
    off = struct.unpack_from('<I', data, 10)[0]
    width, height = struct.unpack_from('<ii', data, 18)
    depth = struct.unpack_from('<H', data, 28)[0] // 8
    stride = (width * depth + 3) & ~3

    def pixel(x, y):
        row = y if height < 0 else height - 1 - y
        start = off + row * stride + x * depth
        b, g, r = data[start:start + 3]
        return r, g, b

    return width, abs(height), pixel


def contrast(row):
    # Mean contrast across each 2 CSS pixel stripe boundary.
    return sum(abs(a - b) for a, b in zip(row, row[1:])) / (len(row) // 2 - 1)


def card(path):
    w, h, pixel = image(path)
    def border(x, y):
        r, g, b = pixel(x, y)
        return g > 200 and r < 50 and b < 50

    green = [(x, y) for y in range(0, h, 2) for x in range(0, w, 2) if border(x, y)]
    if not green:
        raise ValueError('Missing green card in ' + path)
    left = min(x for x, _ in green)
    top = min(y for _, y in green)
    # The search grid can miss an odd origin by one physical pixel.
    if left and border(left - 1, top + 2):
        left -= 1
    if top and border(left + 2, top - 1):
        top -= 1
    scale = round((max(x for x, _ in green) - left + 2) / 336)
    if scale < 1:
        raise ValueError('Bad card width')
    return lambda x, y: pixel(left + (x + 8) * scale, top + (y + 8) * scale)


def check():
    chrome = image('chrome.png')[2]
    control = contrast([chrome(x, 80)[0] for x in range(320)])
    live = card('live.png')
    if min(live(150, 110)[0:2]) < 210 or live(150, 110)[2] > 60:
        raise ValueError('Menu did not cover the native layer')
    sharp = contrast([live(x, 80)[0] for x in range(320)])
    if card('hidden.png')(150, 110)[2] > 90:
        raise ValueError('Folded layer is still visible')
    if not control:
        raise ValueError(f'Chrome reference lacks stripes. First pixels {[chrome(x, 80) for x in range(8)]}, native contrast {sharp}')
    gap = 0
    for name in sys.argv[1:]:
        at = card(name)
        # With the marker gone the moving snapshot is cyan/magenta, blue on every edge.
        for point in (lambda i: (i, 80), lambda i: (319-i, 80),
                      lambda i: (80, i), lambda i: (80, 239-i)):
            gap = max(gap, next((i for i in range(60) if at(*point(i))[2] > 190), 60))
    print(json.dumps(dict(sharpnessRatio=sharp / control, edgeGapPx=gap)))


if __name__ == '__main__':
    check()
