#!/usr/bin/env python3
"""brand/xy's stand-in app icons (look.icons = "assets/icons").

brand/xy is a test partner, never shipped. Its icons are plain squares of
its accent colour, so its Tauri overlay has a whole icon set to name (the
files scripts/brand-values.mjs appIconNames lists), and a black square
for the menu bar (crates/k2-brand brand_file_tray.rs), without real art.
Its disk image background (icons/dmg-background.png) is made by
scripts/brand/dmg-background.py --brand brand/xy.
Standard library only; the output is the same on every run:

    python3 -I brand/xy/assets/make-icons.py
"""
import os
import struct
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "icons")
RGBA = bytes((0x3A, 0x6F, 0xF7, 0xFF))  # brand/xy [look] accent


def png(size, rgba=RGBA):
    row = b"\x00" + rgba * size
    raw = row * size

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def icns(entries):
    body = b"".join(kind + struct.pack(">I", len(data) + 8) + data for kind, data in entries)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def ico(sizes):
    images = [png(s) for s in sizes]
    head = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    dirs = b""
    for s, data in zip(sizes, images):
        dim = 0 if s >= 256 else s
        dirs += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return head + dirs + b"".join(images)


def main():
    os.makedirs(OUT, exist_ok=True)
    files = {
        "32x32.png": png(32),
        "128x128.png": png(128),
        "128x128@2x.png": png(256),
        "256x256.png": png(256),
        "512x512.png": png(512),
        "icon.png": png(512),
        # ic07 128, ic08 256, ic09 512: PNG entries.
        "icon.icns": icns([(b"ic07", png(128)), (b"ic08", png(256)), (b"ic09", png(512))]),
        "icon.ico": ico([16, 32, 48, 256]),
        # The menu bar / tray icon (crates/k2-brand brand_file_tray.rs):
        # 44x44, black, as a macOS template image is drawn.
        "menubar/xy-template-blocks-22@2x.png": png(44, bytes((0, 0, 0, 0xFF))),
    }
    os.makedirs(os.path.join(OUT, "menubar"), exist_ok=True)
    for name, data in files.items():
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(data)
    print(f"brand/xy/assets/icons: {len(files)} files")


if __name__ == "__main__":
    main()
