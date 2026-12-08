#!/usr/bin/env python3
"""A brand's disk image background: <look.icons>/dmg-background.png.

K2's background (src-tauri/icons/dmg-background.png, 660x400, the window
size tauri.conf.json's bundle.macOS.dmg and release.sh give) carries K2's
mark, "by Alakazam Labs" and "Drag K2 onto the Applications folder to
install". A brand with [look] icons gets its own made from it: the same
dark canvas and arrow, the mark and both lines of text painted out (each
row filled with a straight blend between the pixels either side, so the
canvas's glow carries through), and the brand's own app icon
(<icons>/icon.png) where K2's mark was, with K2's own "by Alakazam Labs"
wordmark put back under it, at the top (the owner, 12-07: the maker's logo; it
names Alakazam Labs, never a product). No other words, so nothing names
the wrong product. release.sh and scripts/lib/release-mac.sh take it
through `brand-values.mjs dmg-background`; brand k2 keeps its own file,
byte for byte.

    python3 scripts/brand/dmg-background.py --brand brand/k5          write it
    python3 scripts/brand/dmg-background.py --brand brand/k5 --check  exit 1 when
                                                                      the file differs

Needs Pillow (writing and checking only; no build runs this). After
writing into brand/k5, run brand/k5/make-assets-sha256.sh (the list holds
the file).
"""
import argparse
import io
import os
import sys
import tomllib

from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE = os.path.join(ROOT, "src-tauri", "icons", "dmg-background.png")
SIZE = (660, 400)
# K2's mark ("K2" and "by Alakazam Labs" under it) and the line at the
# bottom, with a margin for their soft edges: (left, top, right, bottom),
# right and bottom exclusive.
MARK = (284, 8, 376, 106)
TEXT = (176, 352, 484, 382)
# Where the brand's icon goes: K2's mark's own square.
ICON_AT = (295, 18)
ICON_PX = 70
# K2's "by Alakazam Labs" wordmark under its mark (inside MARK, below the
# icon square's bottom edge), copied back from K2's file to the same place.
WORDMARK = (296, 89, 364, 101)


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


def paint_out(img, box):
    """Each pixel of `box` becomes the mean of two straight blends from the
    pixels just outside it: left to right along its row, and top to bottom
    down its column (no streaks either way)."""
    px = img.load()
    x0, y0, x1, y1 = box
    left = [px[x0 - 1, y] for y in range(y0, y1)]
    right = [px[x1, y] for y in range(y0, y1)]
    top = [px[x, y0 - 1] for x in range(x0, x1)]
    bottom = [px[x, y1] for x in range(x0, x1)]
    nx, ny = x1 - x0 + 1, y1 - y0 + 1
    for y in range(y0, y1):
        ty = (y - y0 + 1) / ny
        for x in range(x0, x1):
            tx = (x - x0 + 1) / nx
            a, b = left[y - y0], right[y - y0]
            c, d = top[x - x0], bottom[x - x0]
            px[x, y] = tuple(
                round(((a[i] + (b[i] - a[i]) * tx) + (c[i] + (d[i] - c[i]) * ty)) / 2) for i in range(3)
            )


def make(brand):
    base = Image.open(BASE)
    if base.size != SIZE:
        fail(f"{BASE} is {base.size[0]}x{base.size[1]}, not {SIZE[0]}x{SIZE[1]}")
    img = base.convert("RGB")
    paint_out(img, MARK)
    paint_out(img, TEXT)
    icon_file = os.path.join(icons_dir(brand), "icon.png")
    try:
        icon = Image.open(icon_file).convert("RGBA")
    except OSError as e:
        fail(f"{icon_file}: {e}")
    icon = icon.resize((ICON_PX, ICON_PX), Image.LANCZOS)
    img.paste(icon, ICON_AT, icon)
    img.paste(base.convert("RGB").crop(WORDMARK), WORDMARK[:2])
    out = io.BytesIO()
    img.save(out, format="PNG", optimize=True)
    return out.getvalue()


def main():
    ap = argparse.ArgumentParser(description="A brand's disk image background")
    ap.add_argument("--brand", required=True, help="the brand folder (brand/k5)")
    ap.add_argument("--check", action="store_true", help="exit 1 when the file is not what this makes")
    args = ap.parse_args()
    brand = args.brand if os.path.isabs(args.brand) else os.path.join(ROOT, args.brand)
    data = make(brand)
    path = os.path.join(icons_dir(brand), "dmg-background.png")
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
