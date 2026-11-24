#!/usr/bin/env python3
"""Build the K5 icon set from the sources in this folder.

Run on a Mac: python3 brand/k5/icons/build.py
Needs rsvg-convert, iconutil and Pillow. Every output is made here from
the sources below; nothing in the set is edited by hand.

Sources:
  k5-master.jpg          the square artwork as delivered: the macOS app
                         icon (masked to Apple's shape) and the iOS app
                         icon (as it is; iOS rounds it)
  k5.svg                 rounded square: Tauri PNGs, Windows icon.ico,
                         Linux, favicons
  k5-square.svg          square: Windows tiles, Android adaptive, PWA
  k5-template.svg        the mark alone, one colour: tray at 32 px and
                         up, Android themed icon
  k5-template-blocks.svg the mark's solid blocks only: menu bar at every
                         size, tray below 32 px, Android notification

The master's pixel values are used as they are (sRGB, like the SVGs'
colours), not converted from the profile tagged in the file.
"""
import io, math, os, re, shutil, struct, subprocess, sys, tempfile
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
CREAM = "#F7F4EA"
# Below this many pixels the tray uses the blocks-only mark.
BLOCKS_BELOW = 32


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


def master():
    """The square artwork, squared off (centre crop) if it isn't."""
    img = Image.open(os.path.join(HERE, "k5-master.jpg"))
    img.load()
    img = img.convert("RGB")
    w, h = img.size
    side = min(w, h)
    left, top = (w - side) // 2, (h - side) // 2
    return img.crop((left, top, left + side, top + side))


def svg(view, body):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view}">'
            f"{body}</svg>")


def padded(side):
    """A viewBox of the given side, centred on the 1500 canvas."""
    o = (1500 - side) / 2
    return o, f"{o:g} {o:g} {side:g} {side:g}"


def on_cream(side, shape):
    o, view = padded(side)
    if shape == "circle":
        bg = f'<circle cx="750" cy="750" r="{side / 2:g}" fill="{CREAM}"/>'
    else:
        bg = f'<rect x="{o:g}" y="{o:g}" width="{side:g}" height="{side:g}" fill="{CREAM}"/>'
    return svg(view, DEFS + bg + MARK)


def mark_only(side):
    return svg(padded(side)[1], DEFS + MARK)


def mono(side, blocks, colour):
    """The one-colour mark on a square canvas of the given side (1500 units
    is the artwork's own canvas), centred on the mark's own box."""
    x0, y0, x1, y1 = BOX_BLOCKS if blocks else BOX_FULL
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    view = f"{cx - side / 2:g} {cy - side / 2:g} {side:g} {side:g}"
    path = (T_BLOCKS if blocks else T_FULL).replace('fill="#000"', f'fill="{colour}"')
    return svg(view, path)


def template(blocks, colour, fill=0.88):
    """The one-colour mark, its width the given share of the canvas."""
    x0, _, x1, _ = BOX_BLOCKS if blocks else BOX_FULL
    return mono((x1 - x0) / fill, blocks, colour)


def small(colour):
    """Tray: the blocks-only mark below BLOCKS_BELOW px."""
    return lambda size: template(size < BLOCKS_BELOW, colour)


def squircle(canvas, body, radius, smoothing):
    """Apple's app icon shape: a rounded square with continuous corners
    (corner smoothing as Figma and Sketch draw it), as an SVG path."""
    o = (canvas - body) / 2
    r = radius
    p = min((1 + smoothing) * r, body / 2)
    arc = 90 * (1 - smoothing)
    arc_len = math.sin(math.radians(arc / 2)) * r * math.sqrt(2)
    alpha = (90 - arc) / 2
    p34 = r * math.tan(math.radians(alpha / 2))
    beta = 45 * smoothing
    c = p34 * math.cos(math.radians(beta))
    d = c * math.tan(math.radians(beta))
    b = (p - arc_len - c - d) / 3
    a = 2 * b
    f = lambda v: f"{v:.4f}"
    s = body - 2 * p
    path = (
        f"M{f(o + p)} {f(o)}h{f(s)}"
        f"c{f(a)} 0 {f(a + b)} 0 {f(a + b + c)} {f(d)}"
        f"a{f(r)} {f(r)} 0 0 1 {f(arc_len)} {f(arc_len)}"
        f"c{f(d)} {f(c)} {f(d)} {f(b + c)} {f(d)} {f(a + b + c)}"
        f"v{f(s)}"
        f"c0 {f(a)} 0 {f(a + b)} {f(-d)} {f(a + b + c)}"
        f"a{f(r)} {f(r)} 0 0 1 {f(-arc_len)} {f(arc_len)}"
        f"c{f(-c)} {f(d)} {f(-b - c)} {f(d)} {f(-a - b - c)} {f(d)}"
        f"h{f(-s)}"
        f"c{f(-a)} 0 {f(-a - b)} 0 {f(-a - b - c)} {f(-d)}"
        f"a{f(r)} {f(r)} 0 0 1 {f(-arc_len)} {f(-arc_len)}"
        f"c{f(-d)} {f(-c)} {f(-d)} {f(-b - c)} {f(-d)} {f(-a - b - c)}"
        f"v{f(-s)}"
        f"c0 {f(-a)} 0 {f(-a - b)} {f(d)} {f(-a - b - c)}"
        f"a{f(r)} {f(r)} 0 0 1 {f(arc_len)} {f(-arc_len)}"
        f"c{f(c)} {f(-d)} {f(b + c)} {f(-d)} {f(a + b + c)} {f(-d)}Z")
    return svg(f"0 0 {canvas} {canvas}", f'<path fill="#000" d="{path}"/>')


def macos_app():
    """The macOS app icon at 1024: the master, unchanged, scaled into
    Apple's 824 px body (100 px margin) and cut to its shape (corner
    radius 185.4, continuous corners)."""
    body = master().resize((824, 824), Image.LANCZOS)
    img = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    img.paste(body, (100, 100))
    img.putalpha(render(squircle(1024, 824, 185.4, 0.6), 1024).getchannel("A"))
    return img


def scaled(img, size):
    return img if img.size == (size, size) else img.resize((size, size), Image.LANCZOS)


# PWA maskable: the mark inside the 80% safe circle. Android adaptive
# foreground and themed layer: the mark inside the 66 of 108 safe circle.
MASKABLE = on_cream(1700, "rect")
ROUND = on_cream(1700, "circle")
FOREGROUND = mark_only(2200)
MONOCHROME = mono(2200, False, "#FFF")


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
    if opaque and img.mode != "RGB":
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
    """An ICO with one PNG entry per size. src is an SVG, or a function
    from the size to the SVG for that size."""
    pick = src if callable(src) else (lambda _: src)
    blobs = [png_bytes(render(pick(s), s)) for s in sizes]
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


def icns(app, rel):
    tmp = tempfile.mkdtemp()
    try:
        iconset = os.path.join(tmp, "icon.iconset")
        os.mkdir(iconset)
        for s in (16, 32, 128, 256, 512):
            scaled(app, s).save(os.path.join(iconset, f"icon_{s}x{s}.png"))
            scaled(app, 2 * s).save(os.path.join(iconset, f"icon_{s}x{s}@2x.png"))
        subprocess.run(["iconutil", "-c", "icns", "-o", os.path.join(HERE, rel), iconset], check=True)
    finally:
        shutil.rmtree(tmp)


def main():
    # Tauri's set, the names src-tauri/icons has. Rounded, full canvas.
    for s in (32, 64, 128, 256, 512):
        save(render(ROUNDED, s), f"{s}x{s}.png")
    save(render(ROUNDED, 256), "128x128@2x.png")
    save(render(ROUNDED, 512), "icon.png")
    ico(ROUNDED, (16, 24, 32, 48, 64, 128, 256), "icon.ico")

    # macOS: the master in Apple's shape, every size in the icns.
    icns(macos_app(), "icon.icns")

    # Windows tiles: the mark on a full cream tile.
    for s in (30, 44, 71, 89, 107, 142, 150, 284, 310):
        save(render(SQUARE, s), f"Square{s}x{s}Logo.png", opaque=True)
    save(render(SQUARE, 50), "StoreLogo.png", opaque=True)

    # iOS masks the icon itself: the master as it is, square, opaque.
    art = master()
    ios = {"20x20@1x": 20, "20x20@2x": 40, "20x20@2x-1": 40, "20x20@3x": 60,
           "29x29@1x": 29, "29x29@2x": 58, "29x29@2x-1": 58, "29x29@3x": 87,
           "40x40@1x": 40, "40x40@2x": 80, "40x40@2x-1": 80, "40x40@3x": 120,
           "60x60@2x": 120, "60x60@3x": 180, "76x76@1x": 76, "76x76@2x": 152,
           "83.5x83.5@2x": 167, "512@2x": 1024}
    for name, s in ios.items():
        save(art.resize((s, s), Image.LANCZOS), f"ios/AppIcon-{name}.png")

    # Android: adaptive foreground on the cream background colour, a
    # themed (monochrome) layer, the legacy icons for launchers before
    # adaptive icons, and the notification icon (white on transparent,
    # the blocks-only mark in the 22 of 24 dp live area).
    for d, s in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
        save(render(ROUNDED, s), f"android/mipmap-{d}/ic_launcher.png")
        save(render(ROUND, s), f"android/mipmap-{d}/ic_launcher_round.png")
        save(render(FOREGROUND, s * 108 // 48), f"android/mipmap-{d}/ic_launcher_foreground.png")
        save(render(MONOCHROME, s * 108 // 48), f"android/mipmap-{d}/ic_launcher_monochrome.png")
        save(render(template(True, "#FFF", 22 / 24), s // 2),
             f"android/drawable-{d}/ic_notification.png")
    text("android/values/ic_launcher_background.xml",
         '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n'
         f'  <color name="ic_launcher_background">{CREAM}</color>\n</resources>\n')
    text("android/mipmap-anydpi-v26/ic_launcher.xml",
         '<?xml version="1.0" encoding="utf-8"?>\n'
         '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
         '  <foreground android:drawable="@mipmap/ic_launcher_foreground"/>\n'
         '  <background android:drawable="@color/ic_launcher_background"/>\n'
         '  <monochrome android:drawable="@mipmap/ic_launcher_monochrome"/>\n'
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
    # 22 pt at @1x and @2x, the blocks-only mark at every size (the full
    # mark's fine lines blur at menu bar size, @2x too). k5-template-* is
    # the one to ship; k5-template-blocks-* is the same image under the
    # older name.
    for pt in (16, 18, 22):
        for scale, tag in ((1, ""), (2, "@2x")):
            px = pt * scale
            img = render(template(True, "#000"), px)
            save(img, f"menubar/k5-template-{pt}{tag}.png")
            save(img, f"menubar/k5-template-blocks-{pt}{tag}.png")

    # Tray on Windows (ico) and Linux (PNGs). Neither recolours a tray
    # icon: the white one is for the dark Windows taskbar and dark panels.
    # The blocks-only mark below 32 px, the full mark from 32 px.
    for colour, tag in (("#000", "black"), ("#FFF", "white")):
        ico(small(colour), (16, 20, 24, 32, 40, 48), f"tray/k5-tray-{tag}.ico")
        for s in (16, 22, 24, 32, 48):
            save(render(small(colour)(s), s), f"tray/k5-tray-{tag}-{s}.png")


if __name__ == "__main__":
    sys.exit(main())
