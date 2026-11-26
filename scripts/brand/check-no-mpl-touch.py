#!/usr/bin/env python3
"""The no-MPL-touch check: a brand build never writes or changes a file
covered by the Mozilla Public License 2.0. Changing one would bring that
file's MPL duties to the brand's build; leaving every one as published
keeps them where they are (source at the version we name).

    check-no-mpl-touch.py before --state FILE [--tree DIR] [--list FILE]
        Before the brand step: record what the rows' installed npm files
        hold now, in FILE.
    check-no-mpl-touch.py check --state FILE [--tree DIR] [--list FILE]
        After the brand step: refuse, naming each file, when the step
        wrote, changed or removed a file a row covers.
    check-no-mpl-touch.py rows [--tree DIR] [--list FILE]
        The list itself: every row still names something that is there,
        so the list can't rot (tests/garden/no-mpl-touch.sh runs it).

The list is scripts/brand/mpl-files.tsv (--list names another): one row
per file or group, three fields split by tabs: the path or glob, the
licence, and why it is on the list. A path is one of:

    <path or glob>            a file in the tree (DIR, default this repo).
                              Proof: its bytes are the tree's HEAD commit's
                              (git), and no file the glob matches is new.
    cargo:<crate>@<version>   every file of that registry crate as cargo
                              unpacked it under $CARGO_HOME/registry/src.
                              Proof: each file is the one in the crate's
                              archive in $CARGO_HOME/registry/cache, whose
                              sha256 is the checksum in DIR's Cargo.lock,
                              and nothing was added. A crate this host
                              never unpacked was not built here.
    npm:<package>@<version>/<glob>
                              files of an installed npm package under
                              DIR/node_modules/<package>. Proof: their
                              bytes are the ones `before` recorded, and
                              none is new. A package not installed in DIR
                              was not built here.

In a glob, ** matches across folders, * and ? within one name.

`rows` is strict: a file row must match a file the HEAD commit holds; a
cargo row must be in Cargo.lock at that version, from crates.io, with a
checksum, and every crate deny.toml lets in under MPL-2.0 must have a row
for each version Cargo.lock holds, and the other way round; an npm row's
package must be in bun.lock at that version and installed there (run
`bun install --frozen-lockfile` first), with the glob matching a file.

Exit 0 when the check passes, 1 when it refuses, 2 for a usage error.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tarfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_TREE = os.path.dirname(os.path.dirname(HERE))
DEFAULT_LIST = os.path.join(HERE, "mpl-files.tsv")
NAME = "check-no-mpl-touch"

CARGO_ROW = re.compile(r"^cargo:([A-Za-z0-9_-]+)@([0-9][0-9A-Za-z.+-]*)$")
NPM_ROW = re.compile(r"^npm:((?:@[^/@]+/)?[^/@]+)@([0-9][0-9A-Za-z.+-]*)/(.+)$")
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


class Usage(Exception):
    pass


def glob_re(glob):
    """A glob as a regex over '/'-separated relative paths."""
    out, i = [], 0
    while i < len(glob):
        c = glob[i]
        if glob.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif glob.startswith("**", i):
            out.append(".*")
            i += 2
        elif c == "*":
            out.append("[^/]*")
            i += 1
        elif c == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(c))
            i += 1
    return re.compile("^" + "".join(out) + "$")


def static_prefix(glob):
    """The folder part of a glob before its first wildcard."""
    parts = []
    for p in glob.split("/")[:-1]:
        if any(ch in p for ch in "*?"):
            break
        parts.append(p)
    return "/".join(parts)


def files_under(root, rel):
    """Every file (or link) under root/rel, as paths relative to root."""
    base = os.path.join(root, rel) if rel else root
    if os.path.isfile(base) or os.path.islink(base):
        return [rel]
    found = []
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = [d for d in dirnames if d != ".git"]
        for f in filenames:
            found.append(os.path.relpath(os.path.join(dirpath, f), root).replace(os.sep, "/"))
    return found


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def read_rows(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            fields = line.split("\t")
            if len(fields) != 3 or not all(x.strip() for x in fields):
                raise Usage(f"{path}:{n}: a row is three fields split by tabs (path or glob, licence, why): {line}")
            what, licence, why = (x.strip() for x in fields)
            if "MPL-2.0" not in licence:
                raise Usage(f"{path}:{n}: the licence does not name MPL-2.0: {licence}")
            if what.startswith("cargo:"):
                m = CARGO_ROW.match(what)
                if not m:
                    raise Usage(f"{path}:{n}: a cargo row is cargo:<crate>@<version>: {what}")
                rows.append({"kind": "cargo", "what": what, "crate": m[1], "version": m[2], "licence": licence, "why": why})
            elif what.startswith("npm:"):
                m = NPM_ROW.match(what)
                if not m:
                    raise Usage(f"{path}:{n}: an npm row is npm:<package>@<version>/<glob>: {what}")
                rows.append({"kind": "npm", "what": what, "package": m[1], "version": m[2], "glob": m[3],
                             "re": glob_re(m[3]), "licence": licence, "why": why})
            else:
                if what.startswith("/") or ".." in what.split("/"):
                    raise Usage(f"{path}:{n}: a file row is a path inside the tree: {what}")
                rows.append({"kind": "file", "what": what, "glob": what, "re": glob_re(what),
                             "licence": licence, "why": why})
    if not rows:
        raise Usage(f"{path} lists no file")
    return rows


# ── the tree's own files, against its HEAD commit ─────────────────────

def git(tree, *args, stdin=None):
    r = subprocess.run(["git", "-C", tree, *args], input=stdin, capture_output=True)
    if r.returncode != 0:
        raise Usage(f"git {' '.join(args[:2])} in {tree}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout


def head_files(tree):
    """{path: blob id} for every file of the tree's HEAD commit."""
    out = {}
    for rec in git(tree, "ls-tree", "-r", "-z", "--full-tree", "HEAD").split(b"\0"):
        if not rec:
            continue
        meta, path = rec.split(b"\t", 1)
        mode, kind, blob = meta.split(b" ")
        if kind == b"blob":
            out[path.decode()] = blob.decode()
    return out


def check_file_rows(tree, rows, head, problems):
    """Each file row: the HEAD files it matches are unchanged on disk, and
    no file on disk it matches is new."""
    for row in rows:
        tracked = sorted(p for p in head if row["re"].match(p))
        if not tracked:
            problems.append((row["what"], "matches no file of the tree's HEAD commit (the list is out of date)", row))
            continue
        present = [p for p in tracked if os.path.lexists(os.path.join(tree, p))]
        for p in tracked:
            if p not in present:
                problems.append((p, "removed", row))
        if present:
            hashes = git(tree, "hash-object", "--stdin-paths", stdin="".join(p + "\n" for p in present).encode())
            for p, h in zip(present, hashes.decode().split()):
                if h != head[p]:
                    problems.append((p, "changed (its bytes are not the HEAD commit's)", row))
        prefix = static_prefix(row["glob"])
        if os.path.isdir(os.path.join(tree, prefix) if prefix else tree):
            for p in files_under(tree, prefix):
                if row["re"].match(p) and p not in head:
                    problems.append((p, "written (a new file the row covers)", row))


# ── registry crates, against their archives ───────────────────────────

def lock_packages(tree):
    path = os.path.join(tree, "Cargo.lock")
    try:
        with open(path, "rb") as f:
            lock = tomllib.load(f)
    except FileNotFoundError:
        raise Usage(f"no Cargo.lock in {tree}")
    return lock.get("package", [])


def cargo_home():
    return os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")


def check_cargo_rows(tree, rows, problems, notes):
    pkgs = lock_packages(tree)
    reg = os.path.join(cargo_home(), "registry")
    indexes = sorted(os.listdir(os.path.join(reg, "src"))) if os.path.isdir(os.path.join(reg, "src")) else []
    for row in rows:
        name = f"{row['crate']}-{row['version']}"
        lock = [p for p in pkgs if p.get("name") == row["crate"] and p.get("version") == row["version"]]
        if not lock or not lock[0].get("checksum"):
            problems.append((row["what"], "is not in the tree's Cargo.lock with a checksum (the list is out of date)", row))
            continue
        want = lock[0]["checksum"]
        found = 0
        for idx in indexes:
            src = os.path.join(reg, "src", idx, name)
            if not os.path.isdir(src):
                continue
            found += 1
            archive = os.path.join(reg, "cache", idx, name + ".crate")
            if not os.path.isfile(archive):
                problems.append((src, f"can't be proved unchanged: no archive {archive}", row))
                continue
            if sha256_file(archive) != want:
                problems.append((archive, "is not the archive Cargo.lock names (sha256 differs)", row))
                continue
            compare_crate(src, archive, name, row, problems)
        if not found:
            notes.append(f"{row['what']}: not unpacked under {reg}/src: not built here")


def compare_crate(src, archive, name, row, problems):
    members = {}
    with tarfile.open(archive, "r:gz") as tar:
        for m in tar.getmembers():
            if not m.name.startswith(name + "/"):
                continue
            rel = m.name[len(name) + 1:]
            if m.isfile():
                members[rel] = ("file", tar.extractfile(m).read())
            elif m.issym():
                members[rel] = ("link", m.linkname)
    on_disk = set(p for p in files_under(src, "") if p != ".cargo-ok")
    for rel, (kind, want) in sorted(members.items()):
        path = os.path.join(src, rel)
        if not os.path.lexists(path):
            problems.append((path, "removed", row))
        elif kind == "link":
            if not os.path.islink(path) or os.readlink(path) != want:
                problems.append((path, "changed (not the archive's link)", row))
        else:
            with open(path, "rb") as f:
                if f.read() != want:
                    problems.append((path, "changed (its bytes are not the crate archive's)", row))
    for rel in sorted(on_disk - set(members)):
        problems.append((os.path.join(src, rel), "written (a file the crate archive does not hold)", row))


# ── npm packages, against what `before` recorded ──────────────────────

def npm_files(tree, row):
    """The installed package's files the row matches, as tree-relative
    paths, or None when the package is not installed in the tree."""
    base = f"node_modules/{row['package']}"
    if not os.path.isdir(os.path.join(tree, base)):
        return None
    under = files_under(tree, base)
    return sorted(p for p in under if row["re"].match(p[len(base) + 1:]))


def npm_snapshot(tree, rows):
    snap = {}
    for row in rows:
        files = npm_files(tree, row)
        snap[row["what"]] = None if files is None else {p: sha256_file(os.path.join(tree, p)) for p in files}
    return snap


def check_npm_rows(tree, rows, before, problems, notes):
    for row in rows:
        if row["what"] not in before:
            problems.append((row["what"], "was not recorded before the brand step (run `before` with this list)", row))
            continue
        was = before[row["what"]]
        now = npm_files(tree, row)
        if was is None and now is None:
            notes.append(f"{row['what']}: not installed in this tree: not built here")
            continue
        was = was or {}
        now = now or []
        for p in sorted(set(was) - set(now)):
            problems.append((p, "removed", row))
        for p in now:
            if p not in was:
                problems.append((p, "written (a new file the row covers)", row))
            elif sha256_file(os.path.join(tree, p)) != was[p]:
                problems.append((p, "changed (its bytes are not the ones recorded before the brand step)", row))


# ── rows: the list is current ─────────────────────────────────────────

def deny_mpl_crates(tree):
    path = os.path.join(tree, "deny.toml")
    try:
        with open(path, "rb") as f:
            deny = tomllib.load(f)
    except FileNotFoundError:
        raise Usage(f"no deny.toml in {tree}")
    return sorted({e["crate"] for e in deny.get("licenses", {}).get("exceptions", []) if "MPL-2.0" in e.get("allow", [])})


def rows_problems(tree, rows):
    problems = []
    head = head_files(tree)
    for row in (r for r in rows if r["kind"] == "file"):
        if not any(row["re"].match(p) for p in head):
            problems.append(f"{row['what']}: matches no file of the tree's HEAD commit")
    pkgs = lock_packages(tree)
    cargo = [r for r in rows if r["kind"] == "cargo"]
    for row in cargo:
        hit = [p for p in pkgs if p.get("name") == row["crate"] and p.get("version") == row["version"]]
        if not hit:
            problems.append(f"{row['what']}: Cargo.lock holds no {row['crate']} {row['version']}")
        elif hit[0].get("source") != CRATES_IO or not hit[0].get("checksum"):
            problems.append(f"{row['what']}: in Cargo.lock, but not from crates.io with a checksum")
    deny = deny_mpl_crates(tree)
    listed = {(r["crate"], r["version"]) for r in cargo}
    for crate in deny:
        for p in pkgs:
            if p.get("name") == crate and (crate, p.get("version")) not in listed:
                problems.append(f"cargo:{crate}@{p.get('version')}: deny.toml lets {crate} in under MPL-2.0 and Cargo.lock holds it, but no row lists it")
    for crate in sorted({c for c, _ in listed} - set(deny)):
        problems.append(f"cargo:{crate}: listed here, but deny.toml has no MPL-2.0 exception for it")
    npm = [r for r in rows if r["kind"] == "npm"]
    if npm:
        try:
            with open(os.path.join(tree, "bun.lock"), encoding="utf-8") as f:
                bun = f.read()
        except FileNotFoundError:
            raise Usage(f"no bun.lock in {tree}")
        for row in npm:
            if f'"{row["package"]}": ["{row["package"]}@{row["version"]}"' not in bun:
                problems.append(f"{row['what']}: bun.lock holds no {row['package']} {row['version']}")
            pj = os.path.join(tree, "node_modules", row["package"], "package.json")
            if not os.path.isfile(pj):
                problems.append(f"{row['what']}: {row['package']} is not installed in {tree}/node_modules (run bun install --frozen-lockfile first)")
                continue
            with open(pj, encoding="utf-8") as f:
                have = json.load(f).get("version")
            if have != row["version"]:
                problems.append(f"{row['what']}: node_modules holds {row['package']} {have}")
            if not npm_files(tree, row):
                problems.append(f"{row['what']}: matches no file of the installed {row['package']}")
    return problems


def main(argv):
    ap = argparse.ArgumentParser(prog=NAME, add_help=True)
    ap.add_argument("mode", choices=["before", "check", "rows"])
    ap.add_argument("--tree", default=DEFAULT_TREE)
    ap.add_argument("--list", default=DEFAULT_LIST)
    ap.add_argument("--state")
    try:
        a = ap.parse_args(argv)
    except SystemExit as e:
        return 2 if e.code else 0
    tree = os.path.abspath(a.tree)
    try:
        if a.mode in ("before", "check") and not a.state:
            raise Usage(f"{a.mode} needs --state FILE")
        rows = read_rows(a.list)
        by = lambda k: [r for r in rows if r["kind"] == k]
        if a.mode == "rows":
            problems = rows_problems(tree, rows)
            for p in problems:
                print(f"{NAME}: OUT OF DATE: {p}", file=sys.stderr)
            if problems:
                print(f"{NAME}: {a.list}: {len(problems)} row problem(s); fix the list", file=sys.stderr)
                return 1
            print(f"{NAME}: {len(rows)} rows, each names what is there")
            return 0
        if a.mode == "before":
            snap = npm_snapshot(tree, by("npm"))
            with open(a.state, "w", encoding="utf-8") as f:
                json.dump({"tree": tree, "npm": snap}, f, indent=1, sort_keys=True)
            n = sum(len(v) for v in snap.values() if v)
            print(f"{NAME}: recorded {n} installed npm file(s) the list covers, in {a.state}")
            return 0
        with open(a.state, encoding="utf-8") as f:
            state = json.load(f)
        if state.get("tree") != tree:
            raise Usage(f"{a.state} was recorded for {state.get('tree')}, not {tree}")
        problems, notes = [], []
        check_file_rows(tree, by("file"), head_files(tree), problems)
        check_cargo_rows(tree, by("cargo"), problems, notes)
        check_npm_rows(tree, by("npm"), state.get("npm", {}), problems, notes)
    except Usage as e:
        print(f"{NAME}: {e}", file=sys.stderr)
        return 2
    for n in notes:
        print(f"{NAME}: {n}")
    if problems:
        for path, what, row in problems:
            print(f"{NAME}: {path}: {what} [{row['licence']}: {row['why']}]", file=sys.stderr)
        print(f"{NAME}: REFUSED: the brand step wrote or changed {len(problems)} MPL-covered file(s) (above); "
              "a brand build leaves every one as published", file=sys.stderr)
        return 1
    print(f"{NAME}: no MPL-covered file was written or changed ({len(rows)} rows)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
