#!/usr/bin/env python3
"""release-exceptions.py: read scripts/release-exceptions.tsv, the committed
per-version leg exceptions (Kessel Steward, 2026-12-09). Python 3.9.

  release-exceptions.py check [--file F]
      Every line well formed, or exit 1 naming the line.
  release-exceptions.py leg <version> <intel-mac|linux> [--file F]
      Prints build (no row), deferred or done.
  release-exceptions.py shell <version> [--file F]
      For release.sh / release-names.sh: K2RX_INTEL_MAC=<state>,
      K2RX_LINUX=<state>, K2RX_INTEL_MAC_REASON='...', K2RX_LINUX_REASON='...',
      K2RX_DEFERRED='<human list>' ("" when nothing is deferred).
  release-exceptions.py gha <version> [--file F]
      For the tag-push Linux workflows: prints linux=build|deferred|done
      (a $GITHUB_OUTPUT line).

The whole file is checked on every call: a malformed line anywhere stops
every reader (fail closed), never only the reader of that version.

--file is for tests only; every caller in a release passes nothing and so
reads the committed file next to this script. There is no environment
variable: a leg is dropped only by a row in the committed file.
"""
import os
import re
import sys

ITEMS = ("intel-mac", "linux")
STATES = ("deferred", "done")
HUMAN = {"intel-mac": "Intel Mac app", "linux": "Linux builds"}
VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
DEFAULT_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "release-exceptions.tsv")


class Bad(Exception):
    pass


def load(path):
    """{(version, item): (state, reason)}, or Bad naming the first bad line."""
    try:
        raw = open(path, "rb").read()
    except OSError as e:
        raise Bad("can't read %s (%s)" % (path, e.strerror))
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise Bad("%s is not UTF-8" % path)
    if "\r" in text:
        raise Bad("%s has a carriage return (CRLF line ends are refused)" % path)
    rows = {}
    for n, line in enumerate(text.split("\n"), 1):
        if line == "" or line.startswith("#"):
            continue
        f = line.split("\t")
        if len(f) != 4:
            raise Bad("%s line %d: want version, item, state, reason (4 tab-separated fields), got %d" % (path, n, len(f)))
        version, item, state, reason = f
        if not VERSION_RE.match(version):
            raise Bad("%s line %d: version %r is not x.y.z" % (path, n, version))
        if item not in ITEMS:
            raise Bad("%s line %d: item %r is not one of %s" % (path, n, item, ", ".join(ITEMS)))
        if state not in STATES:
            raise Bad("%s line %d: state %r is not one of %s" % (path, n, state, ", ".join(STATES)))
        if len(reason.strip()) < 10 or reason != reason.strip():
            raise Bad("%s line %d: the reason must be words (10 characters or more, no leading or trailing space)" % (path, n))
        if (version, item) in rows:
            raise Bad("%s line %d: %s %s is listed twice" % (path, n, version, item))
        rows[(version, item)] = (state, reason)
    return rows


def leg(rows, version, item):
    r = rows.get((version, item))
    return ("build", "") if r is None else r


def sq(s):
    return "'" + s.replace("'", "'\\''") + "'"


def main(argv):
    path = DEFAULT_FILE
    args = []
    it = iter(argv)
    for a in it:
        if a == "--file":
            path = next(it, None)
            if path is None:
                return usage()
        elif a.startswith("--"):
            return usage()
        else:
            args.append(a)
    if not args:
        return usage()
    try:
        rows = load(path)
    except Bad as e:
        print("release-exceptions: FATAL: %s" % e, file=sys.stderr)
        return 1
    verb = args[0]
    if verb == "check" and len(args) == 1:
        print("release-exceptions: %s: %d row(s), well formed" % (path, len(rows)))
        return 0
    if verb in ("leg", "shell", "gha") and len(args) >= 2:
        version = args[1]
        if not VERSION_RE.match(version):
            print("release-exceptions: FATAL: version %r is not x.y.z" % version, file=sys.stderr)
            return 1
        if verb == "leg":
            if len(args) != 3 or args[2] not in ITEMS:
                return usage()
            print(leg(rows, version, args[2])[0])
            return 0
        if len(args) != 2:
            return usage()
        if verb == "gha":
            print("linux=%s" % leg(rows, version, "linux")[0])
            return 0
        deferred = []
        for item in ITEMS:
            state, reason = leg(rows, version, item)
            var = "K2RX_" + item.upper().replace("-", "_")
            print("%s=%s" % (var, state))
            print("%s_REASON=%s" % (var, sq(reason)))
            if state == "deferred":
                deferred.append(HUMAN[item])
        print("K2RX_DEFERRED=%s" % sq(", ".join(deferred)))
        return 0
    return usage()


def usage():
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
