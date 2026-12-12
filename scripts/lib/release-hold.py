#!/usr/bin/env python3
"""release-hold.py: the held release's record (K2_RELEASE_HOLD=1, 0.47.5).

release.sh (scripts/lib/release-hold.sh) writes the record at the end of a
held run; scripts/release-promote.sh reads it and checks the release
against it before it makes anything visible. Python 3.9 (the Macs' own),
standard library only; run with `python3 -I`.

  snapshot --repo R --tag T --out F
      The GitHub release T as it is now: draft, prerelease, and each asset's
      name, size and sha256 (GitHub's own asset digest; an asset GitHub
      gives no digest for is downloaded with gh and hashed).
  local-snapshot --tag T --out F FILE...
      The same shape from local files (a dry run, which publishes nothing).
  compare HELD NOW [--arch-asset NAME --sums-held DIR --sums-now DIR]
      Exit 0: the same assets, byte for byte (release-complete.json, which
      promote itself writes, is left out on both sides). Exit 3: the same,
      except the Arch package (NAME) arrived after the hold and
      SHA256SUMS-linux-x86_64.txt only gained its line (every held line is
      still there, and the new line's sha256 is GitHub's digest of NAME).
      Exit 1: anything else; every difference is printed.
  tree-digest DIR
      sha256 over every file under DIR (its path and its sha256, sorted).
  write OUT [KEY=VALUE | KEY:=JSON]...
      Writes (or updates) a JSON file; KEY may be dotted (a.b).
  get FILE KEY
      Prints a value: a string as is, true/false, a list space-joined,
      an object as JSON; nothing for a missing key.
  newer --version V
      Reads release tags (one per line) on stdin; prints each published
      vX.Y.Z newer than V of the same product (both below 0.47.0, K2, or
      both at or above it, K5).
"""
import hashlib
import json
import os
import subprocess
import sys
import tempfile

ARCH_SUMS = "SHA256SUMS-linux-x86_64.txt"
# Written by promote itself (k5-feed.sh complete), so never part of the hold.
PROMOTE_OWN = {"release-complete.json"}
OTHER_PRODUCT_FROM = (0, 47, 0)


def die(msg, code=1):
    print("release-hold: " + msg, file=sys.stderr)
    sys.exit(code)


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def gh(*args):
    r = subprocess.run(["gh"] + list(args), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if r.returncode != 0:
        die("gh %s failed: %s" % (" ".join(args), r.stderr.decode(errors="replace").strip()))
    return r.stdout


def cmd_snapshot(argv):
    opts = parse_opts(argv, ("--repo", "--tag", "--out"))
    repo, tag, out = opts["--repo"], opts["--tag"], opts["--out"]
    rel = json.loads(gh("api", "repos/%s/releases/tags/%s" % (repo, tag)).decode())
    assets = []
    for a in rel.get("assets") or []:
        digest = a.get("digest") or ""
        source = "github"
        if not digest.startswith("sha256:"):
            # GitHub gave no digest for this asset: download it and hash it.
            with tempfile.TemporaryDirectory() as d:
                gh("release", "download", tag, "-R", repo, "-p", a["name"], "-D", d, "--clobber")
                digest = "sha256:" + sha256_file(os.path.join(d, a["name"]))
            source = "download"
        assets.append({"name": a["name"], "size": a.get("size"), "digest": digest, "source": source})
    assets.sort(key=lambda x: x["name"])
    doc = {
        "tag": rel.get("tag_name"),
        "draft": bool(rel.get("draft")),
        "prerelease": bool(rel.get("prerelease")),
        "assets": assets,
    }
    if doc["tag"] != tag:
        die("GitHub answered for %r, not %s" % (doc["tag"], tag))
    write_json(out, doc)


def cmd_local_snapshot(argv):
    if len(argv) < 4 or argv[0] != "--tag" or argv[2] != "--out":
        die("usage: local-snapshot --tag T --out F FILE...", 2)
    tag, out, files = argv[1], argv[3], argv[4:]
    assets = {}
    for p in files:
        if not os.path.isfile(p):
            continue
        name = os.path.basename(p.split("#", 1)[0])
        assets[name] = {"name": name, "size": os.path.getsize(p), "digest": "sha256:" + sha256_file(p), "source": "local"}
    doc = {"tag": tag, "draft": False, "prerelease": False, "dry": True,
           "assets": [assets[k] for k in sorted(assets)]}
    write_json(out, doc)


def sums_lines(path):
    if not os.path.isfile(path):
        return []
    with open(path) as f:
        return [ln.rstrip("\n") for ln in f if ln.strip()]


def cmd_compare(argv):
    if len(argv) < 2:
        die("usage: compare HELD NOW [--arch-asset NAME --sums-held DIR --sums-now DIR]", 2)
    held_doc, now_doc = read_json(argv[0]), read_json(argv[1])
    opts = parse_opts(argv[2:], ("--arch-asset", "--sums-held", "--sums-now"), optional=True)
    held = {a["name"]: a for a in held_doc["assets"] if a["name"] not in PROMOTE_OWN}
    now = {a["name"]: a for a in now_doc["assets"] if a["name"] not in PROMOTE_OWN}
    problems = []
    if now_doc.get("draft"):
        problems.append("the release is a draft now (it was published when held)")
    if bool(now_doc.get("prerelease")) != bool(held_doc.get("prerelease")):
        problems.append("prerelease is %s now, %s when held" % (now_doc.get("prerelease"), held_doc.get("prerelease")))
    removed = sorted(set(held) - set(now))
    added = sorted(set(now) - set(held))
    changed = sorted(n for n in set(held) & set(now)
                     if held[n]["digest"] != now[n]["digest"] or held[n].get("size") != now[n].get("size"))
    for n in removed:
        problems.append("gone since the hold: %s" % n)
    arch = opts.get("--arch-asset")
    late_arch = False
    if arch and added == [arch] and set(changed) <= {ARCH_SUMS} and ARCH_SUMS in now:
        # The Arch package came after the hold (arch-package.yml is not
        # waited for): accept it only when the SUMS file kept every held line
        # and its one new line is GitHub's digest of the package.
        old = sums_lines(os.path.join(opts.get("--sums-held", ""), ARCH_SUMS))
        new = sums_lines(os.path.join(opts.get("--sums-now", ""), ARCH_SUMS))
        extra = [ln for ln in new if ln not in old]
        want = now[arch]["digest"].split(":", 1)[-1]
        if ARCH_SUMS in changed and not old:
            problems.append("%s changed, and the held copy is missing" % ARCH_SUMS)
        elif ARCH_SUMS in changed and now[ARCH_SUMS]["digest"].split(":", 1)[-1] != sha256_file(os.path.join(opts["--sums-now"], ARCH_SUMS)):
            problems.append("the downloaded %s is not the release's" % ARCH_SUMS)
        elif [ln for ln in old if ln not in new]:
            problems.append("%s lost lines since the hold" % ARCH_SUMS)
        elif len(extra) != 1 or extra[0].split() != [want, arch]:
            problems.append("%s gained %r, not one line for %s with GitHub's digest %s" % (ARCH_SUMS, extra, arch, want))
        else:
            late_arch = True
    else:
        for n in added:
            problems.append("new since the hold: %s" % n)
        for n in changed:
            problems.append("changed since the hold: %s (held %s, %s bytes; now %s, %s bytes)" % (
                n, held[n]["digest"], held[n].get("size"), now[n]["digest"], now[n].get("size")))
    if problems:
        for p in problems:
            print("  ✗ " + p, file=sys.stderr)
        sys.exit(1)
    if late_arch:
        print("  ✓ the held assets are unchanged; %s arrived after the hold and its %s line matches GitHub's digest" % (arch, ARCH_SUMS))
        sys.exit(3)
    print("  ✓ the release's %d assets are the held ones, byte for byte (GitHub's sha256 digests)" % len(held))


def cmd_tree_digest(argv):
    if len(argv) != 1 or not os.path.isdir(argv[0]):
        die("usage: tree-digest DIR (a folder)", 2)
    root = argv[0]
    lines = []
    for d, dirs, files in os.walk(root):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(d, f)
            lines.append("%s %s" % (os.path.relpath(p, root), sha256_file(p)))
    lines.sort()
    print(hashlib.sha256("\n".join(lines).encode()).hexdigest())


def cmd_write(argv):
    if not argv:
        die("usage: write OUT [KEY=VALUE | KEY:=JSON]...", 2)
    out = argv[0]
    doc = read_json(out) if os.path.isfile(out) else {}
    for kv in argv[1:]:
        i = kv.find("=")
        if i <= 0:
            die("not KEY=VALUE: %r" % kv, 2)
        if kv[i - 1] == ":":
            k, v = kv[:i - 1], json.loads(kv[i + 1:])
        else:
            k, v = kv[:i], kv[i + 1:]
        cur = doc
        parts = k.split(".")
        for p in parts[:-1]:
            cur = cur.setdefault(p, {})
        cur[parts[-1]] = v
    write_json(out, doc)


def cmd_get(argv):
    if len(argv) != 2:
        die("usage: get FILE KEY", 2)
    cur = read_json(argv[0])
    for p in argv[1].split("."):
        if not isinstance(cur, dict) or p not in cur:
            return
        cur = cur[p]
    if isinstance(cur, bool):
        print("true" if cur else "false")
    elif isinstance(cur, list):
        print(" ".join(str(x) for x in cur))
    elif isinstance(cur, dict):
        print(json.dumps(cur, sort_keys=True))
    elif cur is not None:
        print(cur)


def vtuple(s):
    s = s[1:] if s.startswith("v") else s
    parts = s.split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        return None
    return tuple(int(p) for p in parts)


def cmd_newer(argv):
    opts = parse_opts(argv, ("--version",))
    v = vtuple(opts["--version"])
    if v is None:
        die("not a version: %r" % opts["--version"], 2)
    k5 = v >= OTHER_PRODUCT_FROM
    for line in sys.stdin:
        t = vtuple(line.strip())
        if t is not None and t > v and (t >= OTHER_PRODUCT_FROM) == k5:
            print(line.strip())


def parse_opts(argv, names, optional=False):
    opts = {}
    i = 0
    while i < len(argv):
        if argv[i] in names and i + 1 < len(argv):
            opts[argv[i]] = argv[i + 1]
            i += 2
        else:
            die("unexpected argument %r" % argv[i], 2)
    if not optional:
        for n in names:
            if n not in opts:
                die("%s is required" % n, 2)
    return opts


def read_json(path):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError) as e:
        die("can't read %s: %s" % (path, e))


def write_json(path, doc):
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(doc, f, indent=2, sort_keys=True)
        f.write("\n")
    os.replace(tmp, path)


def main():
    cmds = {
        "snapshot": cmd_snapshot, "local-snapshot": cmd_local_snapshot, "compare": cmd_compare,
        "tree-digest": cmd_tree_digest, "write": cmd_write, "get": cmd_get, "newer": cmd_newer,
    }
    if len(sys.argv) < 2 or sys.argv[1] not in cmds:
        die("usage: release-hold.py %s ..." % "|".join(sorted(cmds)), 2)
    cmds[sys.argv[1]](sys.argv[2:])


if __name__ == "__main__":
    main()
