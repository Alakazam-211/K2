#!/usr/bin/env python3
"""Read an .rpm without the rpm tools (a node may have none).

Usage: rpm-info.py <file.rpm> [<path in the package> ...]

Prints the package's name, vendor, packager, provides, obsoletes and
conflicts, and every file path; then, for each path asked, that file's text
(gzip, xz or zstd payloads; zstd needs the zstandard module or Python 3.14).
Read only. Exit 1 on anything it can't read.
"""

import gzip
import io
import lzma
import struct
import sys

TAGS = {1000: "name", 1011: "vendor", 1015: "packager", 1047: "provides", 1090: "obsoletes",
        1054: "conflicts", 1116: "dirindexes", 1117: "basenames", 1118: "dirnames", 1125: "compressor"}


def header(b, at):
    if b[at:at + 3] != b"\x8e\xad\xe8":
        sys.exit(f"rpm-info: no header at {at}")
    n, size = struct.unpack(">II", b[at + 8:at + 16])
    index, store = at + 16, at + 16 + 16 * n
    out = {}
    for i in range(n):
        tag, typ, off, cnt = struct.unpack(">IIII", b[index + 16 * i:index + 16 * i + 16])
        if tag not in TAGS:
            continue
        p = store + off
        if typ == 4:  # INT32
            out[TAGS[tag]] = list(struct.unpack(">%dI" % cnt, b[p:p + 4 * cnt]))
        elif typ in (6, 8, 9):  # STRING, STRING_ARRAY, I18NSTRING
            vals, q = [], p
            for _ in range(cnt if typ == 8 else 1):
                e = b.index(b"\0", q)
                vals.append(b[q:e].decode())
                q = e + 1
            out[TAGS[tag]] = vals if typ == 8 else vals[0]
    return out, store + size


def main(argv):
    if len(argv) < 2:
        sys.exit("usage: rpm-info.py <file.rpm> [<path> ...]")
    b = open(argv[1], "rb").read()
    if b[:4] != b"\xed\xab\xee\xdb":
        sys.exit("rpm-info: not an rpm")
    _, end = header(b, 96)  # the signature header
    end = (end + 7) // 8 * 8
    h, payload = header(b, end)
    files = ["%s%s" % (h["dirnames"][d], n) for d, n in zip(h.get("dirindexes", []), h.get("basenames", []))]
    for k in ("name", "vendor", "packager", "provides", "obsoletes", "conflicts"):
        print("%s: %s" % (k, h.get(k, "")))
    for f in files:
        print("file: " + f)
    if len(argv) == 2:
        return
    comp, data = h.get("compressor", "gzip"), b[payload:]
    if comp == "gzip":
        raw = gzip.decompress(data)
    elif comp in ("xz", "lzma"):
        raw = lzma.decompress(data)
    elif comp == "zstd":
        try:
            from compression import zstd  # Python 3.14
            raw = zstd.decompress(data)
        except ImportError:
            import zstandard
            raw = zstandard.ZstdDecompressor().decompressobj().decompress(data)
    else:
        sys.exit(f"rpm-info: payload compressor {comp!r}")
    want = {p.lstrip("/") for p in argv[2:]}
    r, got = io.BytesIO(raw), set()
    while True:  # newc cpio
        hd = r.read(110)
        if len(hd) < 110 or hd[:6] not in (b"070701", b"070702"):
            break
        size, nlen = int(hd[54:62], 16), int(hd[94:102], 16)
        name = r.read(nlen).rstrip(b"\0").decode()
        r.read((4 - (110 + nlen) % 4) % 4)
        body = r.read(size)
        r.read((4 - size % 4) % 4)
        if name == "TRAILER!!!":
            break
        if name.lstrip("./") in want:
            got.add(name.lstrip("./"))
            print("== %s\n%s" % (name.lstrip("."), body.decode(errors="replace")))
    if want - got:
        sys.exit("rpm-info: not in the payload: %s" % ", ".join(sorted(want - got)))


if __name__ == "__main__":
    main(sys.argv)
