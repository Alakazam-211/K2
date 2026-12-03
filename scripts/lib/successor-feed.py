#!/usr/bin/env python3
"""successor-feed.py: the JSON half of scripts/k2-successor.sh (B11).

The successor note ("K5 is ready") is a signed `successor` block in K2's
own update feed (the k2-feed tag's latest.json and daemon-latest.json).
scripts/successor-block.py checks a block and embeds it; this file does the
rest of the JSON work k2-successor.sh needs. Exit 0 ok, 1 refused (one line
on stderr), 2 usage.

  make <out.json> --k5-version V --base URL --why-url URL --min-from V
       [--min-receiver V] [--not-before UNIX] (--platform TARGET=FILE=SIG)...
      Write a block (no k2_signatures) for FILE (its name is the URL's last
      segment, <base>/<name>) with SIG (a raw or base64-wrapped minisig).
  same <release manifest> <feed manifest>
      The two parse to the same JSON once any `successor` key is removed:
      the feed is the release's, plus at most a note.
  extract <manifest> <dir>
      The manifest's successor block: <dir>/k2-successor.json (its canonical
      bytes, what the signature covers) and <dir>/k2-successor.json.sig (the
      raw minisig of the first k2_signatures entry). Prints
      "<key id> <manifest version>". Exit 3 when there is no block.
  strip <in> <out>
      The manifest without its `successor` key (the bytes re-serialised).
  carry <from manifest> <to manifest>
      Copy <from>'s successor block into <to> (in place) when <from> has one
      and both name the same version; prints "carried" or "none".
  summary <manifest>
      One line per field of the block for people (name, version, notBefore,
      minFrom, minReceiver, each platform's URL, the key id); "none" when
      there is no block.
"""

import base64
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
VERSION_RE = re.compile(r"^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$")


class Refused(Exception):
    pass


def load(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError) as e:
        raise Refused("can't read %s: %s" % (path, e))


def raw_minisig(path):
    try:
        b = open(path, "rb").read().strip()
    except OSError as e:
        raise Refused("can't read %s: %s" % (path, e))
    if not b.startswith(b"untrusted comment:"):
        try:
            b = base64.b64decode(b"".join(b.split()), validate=True)
        except ValueError:
            raise Refused("%s is not a minisign signature (raw or base64)" % path)
    if not b.startswith(b"untrusted comment:"):
        raise Refused("%s is not a minisign signature" % path)
    return b.rstrip(b"\n") + b"\n"


def key_id_of(sig):
    lines = sig.decode("latin-1").splitlines()
    if len(lines) < 2:
        raise Refused("a signature without its signature line")
    b = base64.b64decode(lines[1])
    if len(b) < 10:
        raise Refused("a signature line too short to name a key")
    return b[2:10][::-1].hex().upper()


def canonical(block):
    return json.dumps(block, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def cmd_make(argv):
    if not argv:
        raise Usage()
    out = argv[0]
    opts, plats = {}, []
    i = 1
    while i < len(argv):
        a = argv[i]
        if a in ("--k5-version", "--base", "--why-url", "--min-from", "--min-receiver", "--not-before"):
            if i + 1 >= len(argv):
                raise Usage()
            opts[a] = argv[i + 1]
            i += 2
        elif a == "--platform":
            if i + 1 >= len(argv):
                raise Usage()
            plats.append(argv[i + 1])
            i += 2
        else:
            raise Usage()
    for need in ("--k5-version", "--base", "--why-url", "--min-from"):
        if need not in opts:
            raise Refused("make needs %s" % need)
    if not plats:
        raise Refused("make needs at least one --platform TARGET=FILE=SIG")
    v = opts["--k5-version"]
    if not VERSION_RE.match(v):
        raise Refused("--k5-version %r is not x.y.z" % v)
    base = opts["--base"].rstrip("/")
    block = {
        "name": "K5",
        "version": v,
        "bundleId": "dev.k5.app",
        "whyUrl": opts["--why-url"],
        "minFrom": opts["--min-from"],
        "platforms": {},
    }
    if "--min-receiver" in opts:
        block["minReceiver"] = opts["--min-receiver"]
    if "--not-before" in opts:
        nb = opts["--not-before"]
        if not re.match(r"^[0-9]{1,12}$", nb):
            raise Refused("--not-before %r is not unix seconds" % nb)
        block["notBefore"] = int(nb)
    for p in plats:
        parts = p.split("=")
        if len(parts) != 3 or not all(parts):
            raise Refused("--platform %r is not TARGET=FILE=SIG" % p)
        target, f, sig = parts
        if target in block["platforms"]:
            raise Refused("--platform %s given twice" % target)
        name = os.path.basename(f)
        block["platforms"][target] = {
            "url": "%s/%s" % (base, name),
            "signature": base64.b64encode(raw_minisig(sig)).decode(),
        }
    tmp = out + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(block, fh, indent=2, sort_keys=True)
        fh.write("\n")
    os.replace(tmp, out)
    return 0


def without_successor(m):
    if not isinstance(m, dict):
        raise Refused("a manifest that is not a JSON object")
    m = dict(m)
    m.pop("successor", None)
    return m


def cmd_same(argv):
    if len(argv) != 2:
        raise Usage()
    a, b = load(argv[0]), load(argv[1])
    if without_successor(a) != without_successor(b):
        raise Refused("%s and %s differ beyond the successor block" % (os.path.basename(argv[0]), os.path.basename(argv[1])))
    return 0


def cmd_extract(argv):
    if len(argv) != 2:
        raise Usage()
    m = load(argv[0])
    block = m.get("successor") if isinstance(m, dict) else None
    if block is None:
        return 3
    if not isinstance(block, dict):
        raise Refused("the successor block is not an object")
    sigs = block.get("k2_signatures")
    if not isinstance(sigs, dict) or len(sigs) != 1:
        raise Refused("the successor block must carry exactly one k2_signatures entry")
    (kid, sig_b64), = sigs.items()
    if not isinstance(sig_b64, str):
        raise Refused("k2_signatures[%s] is not text" % kid)
    try:
        sig = base64.b64decode("".join(sig_b64.split()), validate=True)
    except ValueError:
        raise Refused("k2_signatures[%s] is not base64" % kid)
    if not sig.startswith(b"untrusted comment:"):
        raise Refused("k2_signatures[%s] is not a minisign signature" % kid)
    if key_id_of(sig) != kid:
        raise Refused("k2_signatures names key %s but the signature is by %s" % (kid, key_id_of(sig)))
    signed = dict(block)
    del signed["k2_signatures"]
    version = m.get("version")
    if not isinstance(version, str) or not version:
        raise Refused("the manifest has no version")
    d = argv[1]
    with open(os.path.join(d, "k2-successor.json"), "w", encoding="ascii") as fh:
        fh.write(canonical(signed))
    with open(os.path.join(d, "k2-successor.json.sig"), "wb") as fh:
        fh.write(sig if sig.endswith(b"\n") else sig + b"\n")
    with open(os.path.join(d, "successor.json"), "w", encoding="utf-8") as fh:
        json.dump(signed, fh, indent=2, sort_keys=True)
        fh.write("\n")
    print("%s %s" % (kid, version))
    return 0


def cmd_strip(argv):
    if len(argv) != 2:
        raise Usage()
    m = without_successor(load(argv[0]))
    with open(argv[1], "w", encoding="utf-8") as fh:
        json.dump(m, fh, indent=2, ensure_ascii=False)
        fh.write("\n")
    return 0


def cmd_carry(argv):
    if len(argv) != 2:
        raise Usage()
    src, dst = load(argv[0]), load(argv[1])
    if not isinstance(src, dict) or "successor" not in src:
        print("none")
        return 0
    if src.get("version") != dst.get("version"):
        print("none")
        return 0
    dst["successor"] = src["successor"]
    tmp = argv[1] + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(dst, fh, indent=2, ensure_ascii=False)
        fh.write("\n")
    os.replace(tmp, argv[1])
    print("carried")
    return 0


def cmd_summary(argv):
    if len(argv) != 1:
        raise Usage()
    m = load(argv[0])
    b = m.get("successor") if isinstance(m, dict) else None
    if not isinstance(b, dict):
        print("none")
        return 0
    for k in ("name", "version", "bundleId", "whyUrl", "minFrom", "minReceiver", "notBefore"):
        if k in b:
            print("%s: %s" % (k, b[k]))
    for t, e in sorted((b.get("platforms") or {}).items()):
        print("platform %s: %s" % (t, (e or {}).get("url")))
    print("signed by: %s" % ", ".join(sorted((b.get("k2_signatures") or {}).keys())))
    return 0


class Usage(Exception):
    pass


CMDS = {"make": cmd_make, "same": cmd_same, "extract": cmd_extract, "strip": cmd_strip,
        "carry": cmd_carry, "summary": cmd_summary}


def main(argv):
    if not argv or argv[0] not in CMDS:
        raise Usage()
    return CMDS[argv[0]](argv[1:])


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Usage:
        sys.stderr.write(__doc__.split("\n\n", 2)[2])
        sys.exit(2)
    except Refused as e:
        sys.stderr.write("successor-feed: %s\n" % e)
        sys.exit(1)
