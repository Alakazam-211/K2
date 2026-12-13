#!/usr/bin/env python3
"""Rewrite a .deb's control Version in place (release candidates, 0.47.5).

  python3 -I scripts/lib/deb-set-version.py <file.deb> <from> <to>

tauri writes the app's SemVer version into the deb's control file as it is.
A release candidate 0.47.5-rc.1 then reads, to dpkg, as upstream 0.47.5 with
the Debian revision "rc.1", which sorts ABOVE 0.47.5, so the release would
not install over it. Debian's form is 0.47.5~rc.1 (a tilde sorts below
everything, the release included). This changes exactly the control file's
"Version: <from>" line to "Version: <to>" and nothing else: debian-binary
and data.tar.* are copied byte for byte (the md5sums in control.tar cover
the data files only, so they stay right), and every other member of
control.tar keeps its bytes, mode, owner and time.

Refuses (exit 1, a line on stderr) anything it doesn't expect: not an ar
archive, no control.tar.gz or control.tar.xz, no single "Version: <from>"
line, or a <to> that isn't a Debian version. Python's standard library
only (no dpkg-deb needed). Tests: tests/packaging/deb-set-version.sh.
"""
import gzip
import io
import lzma
import os
import re
import sys
import tarfile

AR_MAGIC = b"!<arch>\n"
DEB_VERSION_RE = re.compile(r"^[0-9][A-Za-z0-9.+~-]*$")


def fail(msg):
    sys.stderr.write("deb-set-version: %s\n" % msg)
    sys.exit(1)


def read_ar(data):
    if not data.startswith(AR_MAGIC):
        fail("not a .deb (no ar header)")
    i, members = len(AR_MAGIC), []
    while i < len(data):
        hdr = data[i:i + 60]
        if len(hdr) != 60 or hdr[58:60] != b"`\n":
            fail("a broken ar member header at byte %d" % i)
        name = hdr[0:16].decode("ascii").rstrip(" ")
        size = int(hdr[48:58].decode("ascii").strip())
        body = data[i + 60:i + 60 + size]
        if len(body) != size:
            fail("ar member %s is cut short" % name)
        members.append((hdr, name, body))
        i += 60 + size + (size % 2)
    return members


def ar_header(old_hdr, size):
    return old_hdr[:48] + ("%-10d" % size).encode("ascii") + old_hdr[58:60]


def rewrite_control_tar(raw, compress, old, new):
    src = tarfile.open(fileobj=io.BytesIO(raw), mode="r:")
    out = io.BytesIO()
    dst = tarfile.open(fileobj=out, mode="w:", format=src.format)
    found = 0
    for m in src.getmembers():
        data = src.extractfile(m).read() if m.isfile() else None
        if m.isfile() and m.name.lstrip("./") == "control":
            text = data.decode("utf-8")
            pat = re.compile(r"(?m)^Version: %s$" % re.escape(old))
            if len(pat.findall(text)) != 1:
                fail("the control file has no single 'Version: %s' line" % old)
            data = pat.sub("Version: " + new, text).encode("utf-8")
            m.size = len(data)
            found += 1
        dst.addfile(m, io.BytesIO(data) if data is not None else None)
    dst.close()
    if found != 1:
        fail("control.tar holds %d control files, not one" % found)
    return compress(out.getvalue())


def main(argv):
    if len(argv) != 3:
        fail("usage: deb-set-version.py <file.deb> <from> <to>")
    path, old, new = argv
    if not DEB_VERSION_RE.match(new) or not DEB_VERSION_RE.match(old):
        fail("not a Debian version: %r -> %r" % (old, new))
    with open(path, "rb") as f:
        data = f.read()
    members = read_ar(data)
    out = [AR_MAGIC]
    done = False
    for hdr, name, body in members:
        if name in ("control.tar.gz", "control.tar.gz/"):
            raw = gzip.decompress(body)
            body = rewrite_control_tar(raw, lambda b: gzip.compress(b, 9, mtime=0), old, new)
            done = True
        elif name in ("control.tar.xz", "control.tar.xz/"):
            raw = lzma.decompress(body)
            body = rewrite_control_tar(raw, lambda b: lzma.compress(b, format=lzma.FORMAT_XZ), old, new)
            done = True
        elif name.startswith("control.tar"):
            fail("%s: only control.tar.gz and control.tar.xz are rewritten" % name)
        out.append(ar_header(hdr, len(body)))
        out.append(body)
        if len(body) % 2:
            out.append(b"\n")
    if not done:
        fail("no control.tar member")
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(b"".join(out))
    os.replace(tmp, path)
    print("deb-set-version: %s: Version %s -> %s" % (os.path.basename(path), old, new))


if __name__ == "__main__":
    main(sys.argv[1:])
