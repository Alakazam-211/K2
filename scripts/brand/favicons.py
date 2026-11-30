#!/usr/bin/env python3
"""Make a brand's browser-tab icons ([look] favicons) from its own files.

    python3 -I scripts/brand/favicons.py --svg <icon.svg> [--png512 <icon-512.png>] --out <folder>

Every file is made from the brand's own artwork, never redrawn: the PNGs
are the SVG rendered at each size (rsvg-convert), icon-512.png is the
brand's own 512 PNG byte for byte when one is given (else the SVG at 512),
favicon.svg is the SVG byte for byte, and favicon.ico holds the 16, 32 and
48 renders as PNG entries. The folder then holds exactly the files
scripts/brand/lint.py FAVICON_FILES names, which the lint checks.

Needs rsvg-convert (librsvg). Runs on a workstation; the files it makes are
kept in the brand folder, so a build needs no image tool.
"""
import argparse
import os
import shutil
import struct
import subprocess
import sys

SIZES = {"favicon-16.png": 16, "favicon-32.png": 32, "apple-touch-icon.png": 180, "icon-192.png": 192,
         "icon-512.png": 512}
ICO_SIZES = (16, 32, 48)
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"


def render(svg, size):
    exe = shutil.which("rsvg-convert")
    if not exe:
        sys.exit("favicons: rsvg-convert is not on PATH (brew install librsvg, or apt install librsvg2-bin)")
    data = subprocess.run([exe, "-w", str(size), "-h", str(size), "-f", "png", svg],
                          check=True, capture_output=True).stdout
    if not data.startswith(PNG_MAGIC) or png_size(data) != (size, size):
        sys.exit(f"favicons: rsvg-convert did not give a {size}x{size} PNG")
    return data


def png_size(data):
    return struct.unpack(">II", data[16:24])


def ico(pngs):
    """An ICO file holding each (size, PNG bytes) as a PNG entry."""
    head = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries, body = b"", b""
    for size, data in pngs:
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset + len(body))
        body += data
    return head + entries + body


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--svg", required=True)
    ap.add_argument("--png512")
    ap.add_argument("--out", required=True)
    a = ap.parse_args(argv[1:])
    with open(a.svg, "rb") as f:
        svg = f.read()
    if b"<svg" not in svg:
        sys.exit(f"favicons: {a.svg} is not an SVG")
    files = {name: render(a.svg, size) for name, size in SIZES.items()}
    if a.png512:
        with open(a.png512, "rb") as f:
            own = f.read()
        if not own.startswith(PNG_MAGIC) or png_size(own) != (512, 512):
            sys.exit(f"favicons: {a.png512} is not a 512x512 PNG")
        files["icon-512.png"] = own
    files["favicon.ico"] = ico([(s, render(a.svg, s)) for s in ICO_SIZES])
    files["favicon.svg"] = svg
    os.makedirs(a.out, exist_ok=True)
    stale = [n for n in os.listdir(a.out) if n not in files]
    if stale:
        sys.exit(f"favicons: {a.out} holds {', '.join(sorted(stale))}; it holds only the favicon files")
    for name, data in sorted(files.items()):
        with open(os.path.join(a.out, name), "wb") as f:
            f.write(data)
        print(f"favicons: {os.path.join(a.out, name)} ({len(data)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
