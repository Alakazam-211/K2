#!/usr/bin/env python3
"""release-exceptions.py: read scripts/release-exceptions.tsv, the committed
per-version leg exceptions (Kessel Steward, 2026-12-09). Python 3.9.

  release-exceptions.py check [--file F]
      Every line well formed, or exit 1 naming the line.
  release-exceptions.py committed [--file F]
      The file is tracked, carries no assume-unchanged / skip-worktree bit,
      and equals HEAD's copy (staged or not), or exit 1 saying why. Every
      reader that moves a feed, signs or releases runs it first.
  release-exceptions.py leg <version> <intel-mac|linux> [--file F]
      Prints build (no row), deferred, adding or done.
  release-exceptions.py shell <version> [--file F]
      For release.sh / release-names.sh: K2RX_INTEL_MAC=<state>,
      K2RX_LINUX=<state>, K2RX_INTEL_MAC_REASON='...', K2RX_LINUX_REASON='...',
      K2RX_DEFERRED='<human list>' ("" when nothing is deferred).
  release-exceptions.py gha <version> [--file F]
      For the tag-push Linux workflows: prints linux=build|deferred|done
      (a $GITHUB_OUTPUT line; also linux=adding).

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
STATES = ("deferred", "adding", "done")
# Still not shipped: the checks accept the leg's files missing, no feed moves.
NOT_SHIPPED = ("deferred", "adding")
HUMAN = {"intel-mac": "Intel Mac app", "linux": "Linux builds"}
# x.y.z, or a release candidate x.y.z-rc.N (scripts/lib/rc-version.sh).
VERSION_RE = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-rc\.[1-9][0-9]*)?")  # fullmatch only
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
        if not VERSION_RE.fullmatch(version):
            raise Bad("%s line %d: version %r is not x.y.z (or x.y.z-rc.N)" % (path, n, version))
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


def committed(path):
    """None when `path` is tracked, has no assume-unchanged or skip-worktree
    bit, and equals HEAD's copy; else why not. A leg is deferred only by a
    reviewed, committed row: an edit in the working tree (or one git was
    told to ignore) must never drop a leg, move a feed or skip a signature."""
    import subprocess
    d, name = os.path.split(os.path.abspath(path))
    def git(*a):
        return subprocess.run(["git", "-C", d] + list(a), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    r = git("ls-files", "-v", "--", name)
    out = r.stdout.decode(errors="replace")
    if r.returncode != 0:
        return "%s is not in a git checkout (%s)" % (path, r.stderr.decode(errors="replace").strip()[:200])
    if not out.strip():
        return "%s is not committed (untracked)" % path
    tag = out[:1]
    if tag != "H":
        what = {"h": "assume-unchanged", "S": "skip-worktree", "s": "assume-unchanged and skip-worktree"}.get(tag, "tag %r" % tag)
        return "%s is marked %s in the index: git would hide an edit to it (git update-index --no-%s)" % (
            path, what, "skip-worktree" if "skip" in what else "assume-unchanged")
    r = git("diff", "--quiet", "HEAD", "--", name)
    if r.returncode != 0:
        return "%s differs from HEAD (an uncommitted change)" % path
    r = git("diff", "--cached", "--quiet", "HEAD", "--", name)
    if r.returncode != 0:
        return "%s has a staged, uncommitted change" % path
    return None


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
    if verb == "committed" and len(args) == 1:
        why = committed(path)
        if why:
            print("release-exceptions: FATAL: %s: a leg is deferred only by a reviewed, committed row" % why, file=sys.stderr)
            return 1
        print("release-exceptions: %s is as committed (HEAD)" % path)
        return 0
    if verb == "check" and len(args) == 1:
        print("release-exceptions: %s: %d row(s), well formed" % (path, len(rows)))
        return 0
    if verb in ("leg", "shell", "gha") and len(args) >= 2:
        version = args[1]
        if not VERSION_RE.fullmatch(version):
            print("release-exceptions: FATAL: version %r is not x.y.z (or x.y.z-rc.N)" % version, file=sys.stderr)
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
            if state in NOT_SHIPPED:
                deferred.append(HUMAN[item])
        print("K2RX_DEFERRED=%s" % sq(", ".join(deferred)))
        return 0
    return usage()


def usage():
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
