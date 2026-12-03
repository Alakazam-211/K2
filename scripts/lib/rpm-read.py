#!/usr/bin/env python3
"""Read an .rpm without the rpm tools (a node may have none).

Usage: rpm-read.py <file.rpm> [<path in the package> ...]
       rpm-read.py --extract <dir> <file.rpm>

Prints the package's name, summary, description, vendor, packager,
provides, obsoletes and conflicts (one line each), and every file path; then, for each path asked, that file's text.
--extract writes the payload's directories, regular files and symlinks
under <dir> (an empty or new directory; no path may leave it) and prints
nothing. Payloads: gzip, xz, or zstd (Python 3.14's compression.zstd, the
zstandard module, or the zstd command). Exit 1 on anything it can't read.
"""

import gzip
import io
import lzma
import os
import struct
import subprocess
import sys

TAGS = {1000: "name", 1004: "summary", 1005: "description", 1011: "vendor", 1015: "packager", 1047: "provides", 1090: "obsoletes",
        1054: "conflicts", 1116: "dirindexes", 1117: "basenames", 1118: "dirnames", 1125: "compressor"}


def header(b, at):
    if b[at:at + 3] != b"\x8e\xad\xe8":
        sys.exit(f"rpm-read: no header at {at}")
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


def payload(h, data):
    comp = h.get("compressor", "gzip")
    if comp == "gzip":
        return gzip.decompress(data)
    if comp in ("xz", "lzma"):
        return lzma.decompress(data)
    if comp == "zstd":
        try:
            from compression import zstd  # Python 3.14
            return zstd.decompress(data)
        except ImportError:
            pass
        try:
            import zstandard
            return zstandard.ZstdDecompressor().decompressobj().decompress(data)
        except ImportError:
            pass
        r = subprocess.run(["zstd", "-dc"], input=data, capture_output=True)
        if r.returncode != 0:
            sys.exit("rpm-read: zstd payload, and no zstd reader (zstd: %s)" % r.stderr.decode(errors="replace")[:200])
        return r.stdout
    sys.exit(f"rpm-read: payload compressor {comp!r}")


def entries(raw):
    """(name without a leading ./ or /, mode, body) for each newc cpio entry."""
    r = io.BytesIO(raw)
    while True:
        hd = r.read(110)
        if len(hd) < 110 or hd[:6] not in (b"070701", b"070702"):
            sys.exit("rpm-read: the payload is not a newc cpio archive")
        mode, size, nlen = int(hd[14:22], 16), int(hd[54:62], 16), int(hd[94:102], 16)
        name = r.read(nlen).rstrip(b"\0").decode()
        r.read((4 - (110 + nlen) % 4) % 4)
        body = r.read(size)
        r.read((4 - size % 4) % 4)
        if name == "TRAILER!!!":
            return
        yield name.lstrip(".").lstrip("/"), mode, body


def load(path):
    b = open(path, "rb").read()
    if b[:4] != b"\xed\xab\xee\xdb":
        sys.exit("rpm-read: not an rpm")
    _, end = header(b, 96)  # the signature header
    end = (end + 7) // 8 * 8
    h, at = header(b, end)
    return h, b[at:]


def extract(dest, rpm):
    h, data = load(rpm)
    top = os.path.realpath(dest)
    os.makedirs(top, exist_ok=True)
    for name, mode, body in entries(payload(h, data)):
        if not name:
            continue
        out = os.path.realpath(os.path.join(top, name))
        if out != top and not out.startswith(top + os.sep):
            sys.exit(f"rpm-read: {name!r} leaves the folder")
        kind = mode & 0o170000
        if kind == 0o040000:
            os.makedirs(out, exist_ok=True)
        elif kind == 0o120000:
            os.makedirs(os.path.dirname(out), exist_ok=True)
            os.symlink(body.decode(), out)
        elif kind == 0o100000:
            os.makedirs(os.path.dirname(out), exist_ok=True)
            with open(out, "wb") as f:
                f.write(body)
            os.chmod(out, mode & 0o755)


def main(argv):
    if len(argv) == 4 and argv[1] == "--extract":
        return extract(argv[2], argv[3])
    if len(argv) < 2 or argv[1].startswith("-"):
        sys.exit("usage: rpm-read.py <file.rpm> [<path> ...] | --extract <dir> <file.rpm>")
    h, data = load(argv[1])
    files = ["%s%s" % (h["dirnames"][d], n) for d, n in zip(h.get("dirindexes", []), h.get("basenames", []))]
    for k in ("name", "summary", "description", "vendor", "packager", "provides", "obsoletes", "conflicts"):
        print("%s: %s" % (k, str(h.get(k, "")).replace("\n", " ")))
    for f in files:
        print("file: " + f)
    if len(argv) == 2:
        return
    want, got = {p.lstrip("/") for p in argv[2:]}, set()
    for name, _, body in entries(payload(h, data)):
        if name in want:
            got.add(name)
            print("== /%s\n%s" % (name, body.decode(errors="replace")))
    if want - got:
        sys.exit("rpm-read: not in the payload: %s" % ", ".join(sorted(want - got)))


if __name__ == "__main__":
    main(sys.argv)
