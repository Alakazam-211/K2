#!/usr/bin/env python3
"""Build the K5 icon set from the SVGs in this folder.

Run on a Mac: python3 brand/k5/icons/build.py
Needs rsvg-convert, iconutil and Pillow. Every PNG is drawn from the
vector at its own size; nothing is scaled down from a bitmap.

Sources:
  k5.svg                 rounded square: macOS, Windows, Linux, favicons
  k5-square.svg          square: iOS, Android adaptive, PWA maskable
  k5-template.svg        the mark alone, one colour: menu bar and tray
  k5-template-blocks.svg the mark's solid blocks only, for small sizes
"""
import io, os, re, shutil, struct, subprocess, sys, tempfile
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
CREAM = "#F7F4EA"


def read(name):
    with open(os.path.join(HERE, name)) as f:
        return f.read()


ROUNDED = read("k5.svg")
SQUARE = read("k5-square.svg")
DEFS = re.search(r"<defs>.*?</defs>", ROUNDED, re.S).group(0)
MARK = re.search(r'<path fill="url\(#g\)".*?/>', ROUNDED, re.S).group(0)
T_FULL = re.search(r"<path .*?/>", read("k5-template.svg"), re.S).group(0)
T_BLOCKS = re.search(r"<path .*?/>", read("k5-template-blocks.svg"), re.S).group(0)
# The mark's bounding box in the 1500 canvas (x0, y0, x1, y1).
BOX_FULL = (216.95, 368.93, 1283.06, 1131.07)
BOX_BLOCKS = (216.95, 368.93, 1235.53, 1078.69)


def svg(view, body):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view}">'
            f"{body}</svg>")


def padded(side):
    """A viewBox of the given side, centred on the 1500 canvas."""
    o = (1500 - side) / 2
    return o, f"{o:g} {o:g} {side:g} {side:g}"


def macos():
    # Apple's grid: the 824 body centred in the 1024 canvas.
    _, view = padded(1500 * 1024 / 824)
    body = re.sub(r"^<svg[^>]*>|</svg>\s*$", "", ROUNDED.strip())
    return svg(view, body)


def on_cream(side, shape):
    o, view = padded(side)
    if shape == "circle":
        bg = f'<circle cx="750" cy="750" r="{side / 2:g}" fill="{CREAM}"/>'
    else:
        bg = f'<rect x="{o:g}" y="{o:g}" width="{side:g}" height="{side:g}" fill="{CREAM}"/>'
    return svg(view, DEFS + bg + MARK)


def mark_only(side):
    return svg(padded(side)[1], DEFS + MARK)


def template(blocks, colour):
    x0, y0, x1, y1 = BOX_BLOCKS if blocks else BOX_FULL
    side = (x1 - x0) / 0.88
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    view = f"{cx - side / 2:g} {cy - side / 2:g} {side:g} {side:g}"
    path = (T_BLOCKS if blocks else T_FULL).replace('fill="#000"', f'fill="{colour}"')
    return svg(view, path)


# PWA maskable: the mark inside the 80% safe circle. Android adaptive
# foreground: the mark inside the 66 of 108 safe circle.
MASKABLE = on_cream(1700, "rect")
ROUND = on_cream(1700, "circle")
FOREGROUND = mark_only(2200)
MACOS = macos()


def render(src, size):
    with tempfile.NamedTemporaryFile("w", suffix=".svg", delete=False) as f:
        f.write(src)
    try:
        out = subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size), f.name],
                             check=True, capture_output=True).stdout
    finally:
        os.unlink(f.name)
    return Image.open(io.BytesIO(out)).convert("RGBA")


def save(img, rel, opaque=False):
    path = os.path.join(HERE, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if opaque:
        flat = Image.new("RGB", img.size, CREAM)
        flat.paste(img, mask=img.getchannel("A"))
        img = flat
    img.save(path, optimize=True)


def text(rel, body):
    path = os.path.join(HERE, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(body)


def png_bytes(img):
    b = io.BytesIO()
    img.save(b, "PNG", optimize=True)
    return b.getvalue()


def ico(src, sizes, rel):
    """An ICO with one PNG entry per size."""
    blobs = [png_bytes(render(src, s)) for s in sizes]
    head = struct.pack("<HHH", 0, 1, len(sizes))
    off = 6 + 16 * len(sizes)
    table = b""
    for s, b in zip(sizes, blobs):
        d = 0 if s >= 256 else s
        table += struct.pack("<BBBBHHII", d, d, 0, 0, 1, 32, len(b), off)
        off += len(b)
    path = os.path.join(HERE, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(head + table + b"".join(blobs))


def icns(rel):
    tmp = tempfile.mkdtemp()
    try:
        iconset = os.path.join(tmp, "icon.iconset")
        os.mkdir(iconset)
        for s in (16, 32, 128, 256, 512):
            render(MACOS, s).save(os.path.join(iconset, f"icon_{s}x{s}.png"))
            render(MACOS, 2 * s).save(os.path.join(iconset, f"icon_{s}x{s}@2x.png"))
        subprocess.run(["iconutil", "-c", "icns", "-o", os.path.join(HERE, rel), iconset], check=True)
    finally:
        shutil.rmtree(tmp)


def main():
    # Tauri's set, the names src-tauri/icons has. Rounded, full canvas.
    for s in (32, 64, 128, 256, 512):
        save(render(ROUNDED, s), f"{s}x{s}.png")
    save(render(ROUNDED, 256), "128x128@2x.png")
    save(render(ROUNDED, 512), "icon.png")
    for s in (30, 44, 71, 89, 107, 142, 150, 284, 310):
        save(render(ROUNDED, s), f"Square{s}x{s}Logo.png")
    save(render(ROUNDED, 50), "StoreLogo.png")
    ico(ROUNDED, (16, 24, 32, 48, 64, 128, 256), "icon.ico")
    icns("icon.icns")

    # iOS masks the icon itself: square, no transparency.
    ios = {"20x20@1x": 20, "20x20@2x": 40, "20x20@2x-1": 40, "20x20@3x": 60,
           "29x29@1x": 29, "29x29@2x": 58, "29x29@2x-1": 58, "29x29@3x": 87,
           "40x40@1x": 40, "40x40@2x": 80, "40x40@2x-1": 80, "40x40@3x": 120,
           "60x60@2x": 120, "60x60@3x": 180, "76x76@1x": 76, "76x76@2x": 152,
           "83.5x83.5@2x": 167, "512@2x": 1024}
    for name, s in ios.items():
        save(render(SQUARE, s), f"ios/AppIcon-{name}.png", opaque=True)

    # Android: adaptive foreground on the cream background colour; the
    # legacy icons for launchers before adaptive icons.
    for d, s in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
        save(render(ROUNDED, s), f"android/mipmap-{d}/ic_launcher.png")
        save(render(ROUND, s), f"android/mipmap-{d}/ic_launcher_round.png")
        save(render(FOREGROUND, s * 108 // 48), f"android/mipmap-{d}/ic_launcher_foreground.png")
    text("android/values/ic_launcher_background.xml",
         '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n'
         f'  <color name="ic_launcher_background">{CREAM}</color>\n</resources>\n')
    text("android/mipmap-anydpi-v26/ic_launcher.xml",
         '<?xml version="1.0" encoding="utf-8"?>\n'
         '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
         '  <foreground android:drawable="@mipmap/ic_launcher_foreground"/>\n'
         '  <background android:drawable="@color/ic_launcher_background"/>\n'
         '</adaptive-icon>\n')

    # Linux hicolor sizes. Rounded, full canvas.
    for s in (16, 24, 32, 48, 64, 128, 256, 512):
        save(render(ROUNDED, s), f"linux/{s}x{s}.png")

    # Web.
    ico(ROUNDED, (16, 32, 48), "web/favicon.ico")
    save(render(ROUNDED, 32), "web/favicon-32.png")
    save(render(SQUARE, 180), "web/apple-touch-icon.png", opaque=True)
    save(render(ROUNDED, 192), "web/icon-192.png")
    save(render(ROUNDED, 512), "web/icon-512.png")
    save(render(MASKABLE, 512), "web/icon-maskable-512.png", opaque=True)

    # macOS menu bar: template images (black on transparent), 16, 18 and
    # 22 pt at @1x and @2x; the full mark and the blocks-only mark.
    for pt in (16, 18, 22):
        for scale, tag in ((1, ""), (2, "@2x")):
            save(render(template(False, "#000"), pt * scale), f"menubar/k5-template-{pt}{tag}.png")
            save(render(template(True, "#000"), pt * scale), f"menubar/k5-template-blocks-{pt}{tag}.png")

    # Tray on Windows (ico) and Linux (PNGs). Neither recolours a tray
    # icon, so a white one is here for dark panels too.
    for colour, tag in (("#000", "black"), ("#FFF", "white")):
        ico(template(False, colour), (16, 20, 24, 32, 40, 48), f"tray/k5-tray-{tag}.ico")
        for s in (16, 22, 24, 32, 48):
            save(render(template(False, colour), s), f"tray/k5-tray-{tag}-{s}.png")


if __name__ == "__main__":
    sys.exit(main())
