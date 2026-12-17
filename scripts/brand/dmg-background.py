#!/usr/bin/env python3
"""A brand's disk image background: <look.icons>/dmg-background.png.

The disk image window is 660x400 points (tauri.conf.json bundle.macOS.dmg,
release-mac.sh), with the app icon at (180,170) and the Applications link at
(480,170). Finder draws the labels under the icons in its own text colour,
black, which nothing in the disk image can change. So the picture is a dark
canvas with a soft light plate under each label, and black labels read on
it in light and dark mode alike. At the top: the maker's wordmark,
"Alakazam Labs", cut from the light-text lockup (only cropped and
scaled down, never redrawn or recoloured). Between the icons: an orange
arrow. No other words, so nothing names the wrong product; the window title
and the app icon say the product's name.

Everything but the wordmark is drawn here from numbers (canvas, glows,
plates, arrow), dithered, in plain Python, so the file is the same on every
run. release.sh and scripts/lib/release-mac.sh take it through
`brand-values.mjs dmg-background`; brand k2 keeps its own file, byte for
byte.

    python3 scripts/brand/dmg-background.py --brand brand/k5          write it
    python3 scripts/brand/dmg-background.py --brand brand/k5 --check  exit 1 when
                                                                      the file differs
    python3 scripts/brand/dmg-background.py --brand brand/k5 --scale 2 --out <file>
                                    the same picture at 1320x800 (a Retina copy)

The PNG is written here with the standard library's zlib, not Pillow's
encoder (whose output differs between builds), so --check compares bytes
on any machine with the same Pillow (it draws and scales the wordmark).

Needs Pillow (writing and checking only; no build runs this). After
writing into brand/k5, run brand/k5/make-assets-sha256.sh (the list holds
the file).
"""
import argparse
import math
import os
import struct
import sys
import tomllib
import zlib

from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
W, H = 660, 400  # the window, in points; the 1x picture is this many pixels

# The maker's wordmark comes from the lockup with light text (for dark
# backgrounds) minus its "by": the lockup's bottom row reads "by Alakazam
# Labs", and "by" (descender included) ends at x=279 with nothing drawn
# until "A" at x=308, so cutting at x=294 drops "by" and the space after it.
# make() checks that the columns around the cut are empty.
LOCKUP = os.path.join(ROOT, "assets", "brand", "k2-lockup-light-text.png")
LOCKUP_SIZE = (1500, 1800)
WORDMARK_ROW_TOP = 1500  # the row under the mark's plate
BY_CUT = 294
BY_GAP = (280, 308)  # empty columns either side of the cut, right exclusive
# "Alakazam Labs" 310 points wide, centred, its top 40 points down: the
# artwork's cap height ("L", 110 of its 1065 px) comes to 32 points, and its
# bottom stays 45 points above the icons' 100-point boxes.
WORDMARK_W = 310
WORDMARK_TOP = 40

# Label plates, centred under each icon. Finder's 16-point labels sit with
# their tops at y=232 and baselines at y=244 (measured on macOS 15);
# "Applications" is about 88 points wide.
PLATE_XS = (180, 480)
PLATE_CY = 239.5
PLATE_W, PLATE_H, PLATE_R = 120.0, 28.0, 9.0
PLATE_FEATHER = 0.8
PLATE = (226.0, 219.0, 205.0)
PLATE_ALPHA = 0.84

# The canvas: near black, darker at the edges, two faint warm glows.
BASE = (15.0, 14.0, 18.0)
EDGE = (9.0, 9.0, 11.0)
WARM_TOP = (38.0, 28.0, 26.0)
WARM_LOW = (52.0, 30.0, 22.0)

# The arrow: a shaft and a two-armed head, red-orange to orange.
ARROW_X0, ARROW_X1, ARROW_Y = 301.5, 353.5, 170.0
ARROW_ARM = (11.5, 8.5)  # back and out from the tip
ARROW_W = 2.6
ARROW_FROM = (255.0, 90.0, 60.0)
ARROW_TO = (255.0, 171.0, 60.0)

# 8x8 ordered dither: the gradients get no bands, and the result is fixed.
BAYER = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
]


def fail(msg):
    print(f"dmg-background: {msg}", file=sys.stderr)
    sys.exit(1)


def icons_dir(brand):
    try:
        with open(os.path.join(brand, "brand.toml"), "rb") as f:
            doc = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        fail(f"{brand}/brand.toml: {e}")
    icons = doc.get("look", {}).get("icons")
    if not isinstance(icons, str) or not icons:
        fail(f"{brand}/brand.toml has no [look] icons: a brand without its own icons keeps the app's background")
    parts = icons.split("/")
    if icons.startswith("/") or "\\" in icons or any(p in ("", ".", "..") for p in parts):
        fail(f"{brand}/brand.toml: [look] icons {icons!r} must be a path inside the brand folder")
    return os.path.join(brand, icons)


def smoothstep(e0, e1, x):
    t = min(1.0, max(0.0, (x - e0) / (e1 - e0)))
    return t * t * (3 - 2 * t)


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def glow(u, v, cx, cy, rx, ry):
    d = math.sqrt(((u - cx) / rx) ** 2 + ((v - cy) / ry) ** 2)
    return max(0.0, 1.0 - d) ** 2


def plate_cover(u, v):
    best = 0.0
    for cx in PLATE_XS:
        qx = abs(u - cx) - (PLATE_W / 2 - PLATE_R)
        qy = abs(v - PLATE_CY) - (PLATE_H / 2 - PLATE_R)
        out = math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - PLATE_R
        best = max(best, 1.0 - smoothstep(-PLATE_FEATHER, PLATE_FEATHER, out))
    return best


def canvas(u, v):
    """The colour at (u, v) points, before the arrow and the wordmark."""
    d = math.sqrt(((u - 330) / 380) ** 2 + ((v - 200) / 260) ** 2)
    c = mix(BASE, EDGE, smoothstep(0.6, 1.3, d))
    c = mix(c, WARM_TOP, glow(u, v, 600, -20, 260, 170))
    c = mix(c, WARM_LOW, glow(u, v, 300, 430, 300, 120))
    p = plate_cover(u, v)
    if p > 0:
        c = mix(c, PLATE, PLATE_ALPHA * p)
    return c


def draw_canvas(s):
    img = Image.new("RGB", (W * s, H * s))
    px = img.load()
    for y in range(H * s):
        v = (y + 0.5) / s
        brow = BAYER[y & 7]
        for x in range(W * s):
            c = canvas((x + 0.5) / s, v)
            t = (brow[x & 7] + 0.5) / 64.0 - 0.5
            px[x, y] = tuple(min(255, max(0, int(math.floor(c[i] + t + 0.5)))) for i in range(3))
    return img


def seg_dist(u, v, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((u - ax) * dx + (v - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(u - (ax + t * dx), v - (ay + t * dy))


def draw_arrow(img, s):
    """Coverage from the distance to the strokes, so it is sharp at any scale."""
    px = img.load()
    segs = [
        (ARROW_X0, ARROW_Y, ARROW_X1, ARROW_Y),
        (ARROW_X1, ARROW_Y, ARROW_X1 - ARROW_ARM[0], ARROW_Y - ARROW_ARM[1]),
        (ARROW_X1, ARROW_Y, ARROW_X1 - ARROW_ARM[0], ARROW_Y + ARROW_ARM[1]),
    ]
    half = ARROW_W / 2
    for y in range(int((ARROW_Y - ARROW_ARM[1] - 4) * s), int((ARROW_Y + ARROW_ARM[1] + 4) * s)):
        v = (y + 0.5) / s
        for x in range(int((ARROW_X0 - 4) * s), int((ARROW_X1 + 4) * s)):
            u = (x + 0.5) / s
            cover = max(0.0, min(1.0, (half - min(seg_dist(u, v, *g) for g in segs)) * s + 0.5))
            if cover <= 0:
                continue
            col = mix(ARROW_FROM, ARROW_TO, max(0.0, min(1.0, (u - ARROW_X0) / (ARROW_X1 - ARROW_X0))))
            bg = px[x, y]
            px[x, y] = tuple(int(round(bg[i] + (col[i] - bg[i]) * cover)) for i in range(3))


def wordmark():
    """'Alakazam Labs' from the lockup: its bottom row, right of the cut."""
    try:
        lock = Image.open(LOCKUP).convert("RGBA")
    except OSError as e:
        fail(f"{LOCKUP}: {e}")
    if lock.size != LOCKUP_SIZE:
        fail(f"{LOCKUP} is {lock.size[0]}x{lock.size[1]}, not {LOCKUP_SIZE[0]}x{LOCKUP_SIZE[1]}: measure the cut again")
    alpha = lock.split()[3]
    if alpha.crop((BY_GAP[0], WORDMARK_ROW_TOP, BY_GAP[1], lock.height)).getbbox():
        fail(f"{LOCKUP}: the columns {BY_GAP[0]}-{BY_GAP[1] - 1} between 'by' and 'Alakazam' are not empty: measure the cut again")
    box = alpha.crop((BY_CUT, WORDMARK_ROW_TOP, lock.width, lock.height)).getbbox()
    return lock.crop((BY_CUT + box[0], WORDMARK_ROW_TOP + box[1], BY_CUT + box[2], WORDMARK_ROW_TOP + box[3]))


def png_bytes(img):
    """An 8-bit RGB PNG: one zlib stream, no filters, no extra chunks."""
    w, h = img.size
    raw = img.tobytes()
    rows = b"".join(b"\x00" + raw[y * w * 3:(y + 1) * w * 3] for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


def make(s=1):
    img = draw_canvas(s)
    draw_arrow(img, s)
    wm = wordmark()
    size = (WORDMARK_W * s, round(WORDMARK_W * wm.height / wm.width * s))
    wm = wm.convert("RGBa").resize(size, Image.LANCZOS).convert("RGBA")
    img.paste(wm, ((W * s - size[0]) // 2, WORDMARK_TOP * s), wm)
    return png_bytes(img.convert("RGB"))


def main():
    ap = argparse.ArgumentParser(description="A brand's disk image background")
    ap.add_argument("--brand", required=True, help="the brand folder (brand/k5)")
    ap.add_argument("--check", action="store_true", help="exit 1 when the file is not what this makes")
    ap.add_argument("--scale", type=int, choices=(1, 2), default=1, help="2: the 1320x800 Retina copy (needs --out)")
    ap.add_argument("--out", help="write here instead of the brand's icons folder")
    args = ap.parse_args()
    brand = args.brand if os.path.isabs(args.brand) else os.path.join(ROOT, args.brand)
    if args.scale != 1 and (args.check or not args.out):
        fail("--scale 2 writes a copy with --out; the brand's file is the 1x picture")
    path = args.out or os.path.join(icons_dir(brand), "dmg-background.png")
    data = make(args.scale)
    shown = os.path.relpath(path, ROOT)
    if args.check:
        try:
            with open(path, "rb") as f:
                have = f.read()
        except OSError as e:
            fail(f"{shown}: {e}")
        if have != data:
            fail(f"{shown} is not what this script makes (run it without --check)")
        print(f"dmg-background: {shown} is current")
        return
    with open(path, "wb") as f:
        f.write(data)
    print(f"dmg-background: wrote {shown}")


if __name__ == "__main__":
    main()
