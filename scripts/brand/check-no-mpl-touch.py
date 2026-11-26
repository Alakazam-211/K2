#!/usr/bin/env python3
"""The no-MPL-touch check: a brand build never writes or changes a file
covered by the Mozilla Public License 2.0. Changing one would bring that
file's MPL duties to the brand's build; leaving every one as published
keeps them where they are (source at the version we name).

    check-no-mpl-touch.py before --state FILE [--tree DIR] [--list FILE] [--commit SHA]
        Before the brand step: record the tree's commit (it must be SHA
        when given), the list (its rows and sha256), this script's sha256,
        and what the rows' installed npm files hold, in FILE.
    check-no-mpl-touch.py check --state FILE --state-sha256 HEX [--tree DIR]
                                [--target-dir DIR] [--require-built CRATE[,CRATE...]]
        After the brand step: refuse, naming each file, when the step
        wrote, changed or removed a file a row covers. The rows are the
        ones FILE recorded; FILE must still have the sha256 the caller
        took right after `before` and kept in its own shell.
    check-no-mpl-touch.py rows [--tree DIR] [--list FILE]
        The list itself: every row still names something that is there,
        so the list can't rot (tests/garden/no-mpl-touch.sh runs it).

Run before and check from a copy of this script taken before the brand
step, outside the tree: check refuses when the copy, the tree's own
script or the list is not what before recorded.

The list is scripts/brand/mpl-files.tsv (--list names another): one row
per file or group, three fields split by tabs: the path or glob, the
licence, and why it is on the list. A path is one of:

    <path or glob>            a file in the tree (DIR, default this repo).
                              Proof: its bytes, unfiltered, are the blob of
                              the commit `before` recorded, and no file the
                              glob matches is new. HEAD must not have moved.
    cargo:<crate>@<version>   every file of that registry crate.
                              Proof: each copy of it is the crate's archive
                              beside it (registry/cache), whose sha256 is
                              the checksum in DIR's Cargo.lock, and nothing
                              was added. The copies are the ones under
                              $CARGO_HOME/registry/src and, with
                              --target-dir, every one rustc compiled (its
                              dep-info files, deps/*.d and build/*/*.d):
                              a compiled file of the crate that is not in a
                              registry copy (a vendored or patched source)
                              is refused. Every other source rustc compiled
                              must be in the tree (a file the recorded
                              commit holds must have its bytes), in a
                              registry copy Cargo.lock names, in a cargo
                              git checkout, or in an OUT_DIR
                              (<target>/**/build/<pkg>-<hash>/out).
                              --require-built names crates the
                              build must have compiled from a proved copy.
                              A cargo config with [source] or paths (in the
                              tree, its parents or $CARGO_HOME) is refused.
    npm:<package>@<version>/<glob>
                              files of an installed npm package under
                              DIR/node_modules/<package>. Proof: the package
                              is that version, the glob matches a file, and
                              the bytes are the ones `before` recorded, with
                              none new. A package not installed in DIR was
                              not built here.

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
import shlex
import subprocess
import sys
import tarfile
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_TREE = os.path.dirname(os.path.dirname(HERE))
DEFAULT_LIST = os.path.join(HERE, "mpl-files.tsv")
SELF_IN_TREE = "scripts/brand/check-no-mpl-touch.py"
NAME = "check-no-mpl-touch"

CARGO_ROW = re.compile(r"^cargo:([A-Za-z0-9_-]+)@([0-9][0-9A-Za-z.+-]*)$")
NPM_ROW = re.compile(r"^npm:((?:@[^/@]+/)?[^/@]+)@([0-9][0-9A-Za-z.+-]*)/(.+)$")
HASHED = re.compile(r"^(.+)-[0-9a-f]{16}$")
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


def files_under(root, rel, skip_root_git=False):
    """Every entry under root/rel that is not a real folder (files, and
    links, a link to a folder too), as paths relative to root. .git is
    skipped only at root itself, and only when asked."""
    base = os.path.join(root, rel) if rel else root
    if os.path.islink(base) or os.path.isfile(base):
        return [rel]
    found = []
    for dirpath, dirnames, filenames in os.walk(base):
        keep = []
        for d in dirnames:
            full = os.path.join(dirpath, d)
            if os.path.islink(full):
                filenames.append(d)
            elif not (skip_root_git and d == ".git" and os.path.samefile(dirpath, root)):
                keep.append(d)
        dirnames[:] = keep
        for f in filenames:
            found.append(os.path.relpath(os.path.join(dirpath, f), root).replace(os.sep, "/"))
    return found


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def parse_rows(lines, source):
    rows = []
    for n, line in enumerate(lines, 1):
        line = line.rstrip("\n")
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) != 3 or not all(x.strip() for x in fields):
            raise Usage(f"{source}:{n}: a row is three fields split by tabs (path or glob, licence, why): {line}")
        what, licence, why = (x.strip() for x in fields)
        if "MPL-2.0" not in licence:
            raise Usage(f"{source}:{n}: the licence does not name MPL-2.0: {licence}")
        row = {"what": what, "licence": licence, "why": why}
        if what.startswith("cargo:"):
            m = CARGO_ROW.match(what)
            if not m:
                raise Usage(f"{source}:{n}: a cargo row is cargo:<crate>@<version>: {what}")
            row.update(kind="cargo", crate=m[1], version=m[2])
        elif what.startswith("npm:"):
            m = NPM_ROW.match(what)
            if not m:
                raise Usage(f"{source}:{n}: an npm row is npm:<package>@<version>/<glob>: {what}")
            row.update(kind="npm", package=m[1], version=m[2], glob=m[3], re=glob_re(m[3]))
        else:
            if what.startswith("/") or ".." in what.split("/"):
                raise Usage(f"{source}:{n}: a file row is a path inside the tree: {what}")
            row.update(kind="file", glob=what, re=glob_re(what))
        rows.append(row)
    if not rows:
        raise Usage(f"{source} lists no file")
    return rows


def read_list(path):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read().splitlines()
    except FileNotFoundError:
        raise Usage(f"no list at {path}")


# ── the tree's own files, against the recorded commit ─────────────────

def git(tree, *args, stdin=None):
    r = subprocess.run(["git", "-C", tree, *args], input=stdin, capture_output=True)
    if r.returncode != 0:
        raise Usage(f"git {' '.join(args[:2])} in {tree}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout


def head_of(tree):
    return git(tree, "rev-parse", "--verify", "HEAD^{commit}").decode().strip()


def commit_files(tree, commit):
    """{path: (mode, blob id)} for every file of the commit."""
    out = {}
    for rec in git(tree, "ls-tree", "-r", "-z", "--full-tree", commit).split(b"\0"):
        if not rec:
            continue
        meta, path = rec.split(b"\t", 1)
        mode, kind, blob = meta.split(b" ")
        if kind == b"blob":
            out[path.decode()] = (mode.decode(), blob.decode())
    return out


def blobs_unfiltered(tree, paths):
    """The blob id of each file's bytes as they are on disk: no
    .gitattributes filter, eol rule or clean driver applies."""
    if not paths:
        return []
    out = git(tree, "hash-object", "--no-filters", "--stdin-paths",
              stdin="".join(p + "\n" for p in paths).encode())
    return out.decode().split()


def compare_to_commit(tree, paths, files, row, problems):
    """Each path (in files) against its blob: present, same kind, same bytes."""
    plain = []
    for p in paths:
        full = os.path.join(tree, p)
        mode = files[p][0]
        if not os.path.lexists(full):
            problems.append((p, "removed", row))
        elif os.path.islink(full) != (mode == "120000"):
            problems.append((p, "changed (a link where the commit has a file, or the other way round)", row))
        elif mode == "120000":
            if os.readlink(full).encode() != git(tree, "cat-file", "blob", files[p][1]):
                problems.append((p, "changed (not the commit's link)", row))
        elif os.path.isdir(full):
            problems.append((p, "changed (a folder where the commit has a file)", row))
        else:
            plain.append(p)
    for p, h in zip(plain, blobs_unfiltered(tree, plain)):
        if h != files[p][1]:
            problems.append((p, "changed (its bytes are not the recorded commit's)", row))


def check_file_rows(tree, rows, files, problems):
    """Each file row: the commit's files it matches are unchanged on disk,
    and no file on disk it matches is new."""
    for row in rows:
        tracked = sorted(p for p in files if row["re"].match(p))
        if not tracked:
            problems.append((row["what"], "matches no file of the recorded commit (the list is out of date)", row))
            continue
        compare_to_commit(tree, tracked, files, row, problems)
        prefix = static_prefix(row["glob"])
        if os.path.isdir(os.path.join(tree, prefix) if prefix else tree):
            for p in files_under(tree, prefix, skip_root_git=True):
                if row["re"].match(p) and p not in files:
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


def cargo_config_problems(tree, problems):
    """A cargo config that swaps where crates come from: [source]
    (replace-with, a vendored or local registry) or paths overrides."""
    row = {"licence": "MPL-2.0", "why": "a build must compile the registry crates the list names, unchanged"}
    dirs, d = [], os.path.abspath(tree)
    while True:
        dirs.append(os.path.join(d, ".cargo"))
        up = os.path.dirname(d)
        if up == d:
            break
        d = up
    dirs.append(cargo_home())
    seen = set()
    for folder in dirs:
        for name in ("config.toml", "config"):
            f = os.path.join(folder, name)
            if f in seen or not os.path.isfile(f):
                continue
            seen.add(f)
            try:
                with open(f, "rb") as fh:
                    doc = tomllib.load(fh)
            except (tomllib.TOMLDecodeError, UnicodeDecodeError) as e:
                problems.append((f, f"is a cargo config this check can't read ({e})", row))
                continue
            for key in ("source", "paths"):
                if key in doc:
                    problems.append((f, f"sets cargo's {'[source]' if key == 'source' else 'paths'}: crates may not come from the registry", row))
    for k in sorted(os.environ):
        if k.startswith("CARGO_SOURCE_") or k == "CARGO_PATHS":
            problems.append((k, "is set: it swaps where cargo takes crates from", row))


def remaps():
    """rustc's --remap-path-prefix pairs from RUSTFLAGS, (to, from)."""
    flags = shlex.split(os.environ.get("RUSTFLAGS", ""))
    enc = os.environ.get("CARGO_ENCODED_RUSTFLAGS", "")
    if enc:
        flags += enc.split("\x1f")
    pairs, i = [], 0
    while i < len(flags):
        f = flags[i]
        v = None
        if f.startswith("--remap-path-prefix="):
            v = f.split("=", 1)[1]
        elif f == "--remap-path-prefix" and i + 1 < len(flags):
            v = flags[i + 1]
            i += 1
        if v and "=" in v:
            frm, to = v.rsplit("=", 1)
            pairs.append((to, frm))
        i += 1
    return pairs


def depinfo_sources(target):
    """{crate name with underscores: set of source paths} from the dep-info
    files rustc wrote under the target dir. A deps/ file names the crate
    with underscores, a build/<pkg>-<hash>/ folder with the package's own
    hyphens: both are keyed the same way (cargo's rule: - and _ match)."""
    out = {}
    for dirpath, dirnames, filenames in os.walk(target):
        dirnames[:] = [d for d in dirnames if d not in ("incremental", ".fingerprint", "out")]
        base = os.path.basename(dirpath)
        parent = os.path.basename(os.path.dirname(dirpath))
        for f in filenames:
            if not f.endswith(".d"):
                continue
            if base == "deps":
                m = HASHED.match(f[:-2])
            elif parent == "build":
                m = HASHED.match(base)
            else:
                continue
            if not m:
                continue
            with open(os.path.join(dirpath, f), encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    line = line.rstrip("\n")
                    if not line or line.startswith("#"):
                        continue
                    parts = re.split(r"(?<!\\): ", line, maxsplit=1)
                    if len(parts) != 2:
                        continue
                    for p in re.split(r"(?<!\\) ", parts[1].strip()):
                        if p:
                            out.setdefault(crate_key(m[1]), set()).add(p.replace("\\ ", " "))
    return out


def crate_key(name):
    return name.replace("-", "_")


def out_dir_path(real, troot):
    """True when real is inside an OUT_DIR under the target dir:
    <target>[/<triple>]/<profile>/build/<pkg>-<hash>/out/..."""
    if not real.startswith(troot + os.sep):
        return False
    parts = os.path.relpath(real, troot).split(os.sep)
    return any(parts[i] == "build" and parts[i + 2] == "out" for i in range(len(parts) - 2))


def check_depinfo_sources(tree, sources, troot, pairs, files, pkgs, problems):
    """Every source rustc compiled, any crate: in the tree (a tracked one
    with the recorded commit's bytes), a registry copy Cargo.lock names, a
    cargo git checkout, or an OUT_DIR. Anything else is refused."""
    row = {"licence": "MPL-2.0", "why": "rustc compiled it; it must be the tree's, the registry's or the build's own output"}
    real_tree = os.path.realpath(tree)
    locked = {f"{p.get('name')}-{p.get('version')}" for p in pkgs}
    reg = re.compile(r"/registry/src/[^/]+/([^/]+)/")
    tracked = []
    for p in sorted({p for paths in sources.values() for p in paths}):
        ap = unremap(p if os.path.isabs(p) else os.path.join(tree, p), pairs)
        real = os.path.realpath(ap)
        if out_dir_path(real, troot):
            continue
        if not os.path.exists(real):
            problems.append((ap, "compiled into the build, but not on disk", row))
        elif real.startswith(real_tree + os.sep):
            rel = os.path.relpath(real, real_tree).replace(os.sep, "/")
            if rel in files:
                tracked.append(rel)
        elif (m := reg.search(real)) and m[1] in locked:
            continue
        elif "/git/checkouts/" in real:
            continue
        else:
            problems.append((ap, "compiled into the build from outside the tree, the registry copies and OUT_DIR", row))
    plain = [p for p in tracked if not os.path.islink(os.path.join(real_tree, p))]
    for p, h in zip(plain, blobs_unfiltered(real_tree, plain)):
        if h != files[p][1]:
            problems.append((p, "compiled into the build, but its bytes are not the recorded commit's", row))


def unremap(path, pairs):
    if os.path.exists(path):
        return path
    for to, frm in pairs:
        if path == to or path.startswith(to.rstrip("/") + "/"):
            cand = frm.rstrip("/") + path[len(to.rstrip("/")):]
            if os.path.exists(cand):
                return cand
    return path


def check_cargo_rows(tree, rows, problems, notes, target=None, require=(), files=None):
    cargo_config_problems(tree, problems)
    pkgs = lock_packages(tree)
    reg = os.path.join(cargo_home(), "registry")
    src_root = os.path.join(reg, "src")
    indexes = sorted(os.listdir(src_root)) if os.path.isdir(src_root) else []
    copies = {}  # (crate, version) -> set of unpacked folders to prove
    for row in rows:
        key = (row["crate"], row["version"])
        copies[key] = set()
        for idx in indexes:
            d = os.path.join(src_root, idx, f"{row['crate']}-{row['version']}")
            if os.path.isdir(d):
                copies[key].add(d)
    compiled = set()
    if target:
        if not os.path.isdir(target):
            raise Usage(f"--target-dir {target} is not a folder")
        sources = depinfo_sources(target)
        pairs = remaps()
        troot = os.path.realpath(target)
        check_depinfo_sources(tree, sources, troot, pairs, files or {}, pkgs, problems)
        by_crate = {}
        for row in rows:
            by_crate.setdefault(row["crate"], []).append(row)
        for crate, crows in by_crate.items():
            pat = re.compile(r"^(.*/registry/src/[^/]+)/" + re.escape(crate) + r"-([0-9][^/]*)/")
            for p in sorted(sources.get(crate_key(crate), ())):
                ap = unremap(p if os.path.isabs(p) else os.path.join(tree, p), pairs)
                if out_dir_path(os.path.realpath(ap), troot):
                    continue  # made by the build (OUT_DIR), not the crate's source
                m = pat.match(ap)
                if not m:
                    problems.append((ap, f"compiled into the build as {crate}, but not from a registry copy this check proves (vendored, patched or remapped?)", crows[0]))
                    continue
                ver = m[2]
                hit = [r for r in crows if r["version"] == ver]
                if not hit:
                    problems.append((ap, f"compiled into the build as {crate} {ver}, which no row lists", crows[0]))
                    continue
                if not os.path.exists(ap):
                    problems.append((ap, "compiled into the build, but not on disk", hit[0]))
                    continue
                copies[(crate, ver)].add(os.path.join(m[1], f"{crate}-{ver}"))
                compiled.add(crate)
    elif require:
        raise Usage("--require-built needs --target-dir")
    for crate in require:
        if crate not in {r["crate"] for r in rows}:
            raise Usage(f"--require-built {crate}: no cargo row lists it")
        if crate not in compiled:
            problems.append((f"cargo:{crate}", f"the build must have compiled it, but no dep-info under {target} names a registry copy of it", {"licence": "MPL-2.0", "why": "required built"}))
    for row in rows:
        key = (row["crate"], row["version"])
        lock = [p for p in pkgs if p.get("name") == row["crate"] and p.get("version") == row["version"]]
        if not lock or not lock[0].get("checksum"):
            problems.append((row["what"], "is not in the tree's Cargo.lock with a checksum (the list is out of date)", row))
            continue
        if not copies[key]:
            notes.append(f"{row['what']}: no copy under {src_root}" + (" and none compiled" if target else "") + ": not built here")
            continue
        for d in sorted(copies[key]):
            idx = os.path.basename(os.path.dirname(d))
            archive = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(d))), "cache", idx, os.path.basename(d) + ".crate")
            if not os.path.isfile(archive):
                problems.append((d, f"can't be proved unchanged: no archive {archive}", row))
            elif sha256_file(archive) != lock[0]["checksum"]:
                problems.append((archive, "is not the archive Cargo.lock names (sha256 differs)", row))
            else:
                compare_crate(d, archive, os.path.basename(d), row, problems)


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
        elif os.path.islink(path) or not os.path.isfile(path):
            problems.append((path, "changed (not a plain file, as the archive has it)", row))
        else:
            with open(path, "rb") as f:
                if f.read() != want:
                    problems.append((path, "changed (its bytes are not the crate archive's)", row))
    for rel in sorted(on_disk - set(members)):
        problems.append((os.path.join(src, rel), "written (a file the crate archive does not hold)", row))


# ── npm packages, against what `before` recorded ──────────────────────

def npm_installed(tree, row):
    """(version, matching files) of the installed package, or None."""
    base = f"node_modules/{row['package']}"
    pj = os.path.join(tree, base, "package.json")
    if not os.path.isdir(os.path.join(tree, base)):
        return None
    version = None
    if os.path.isfile(pj):
        with open(pj, encoding="utf-8") as f:
            version = json.load(f).get("version")
    under = files_under(tree, base)
    return version, sorted(p for p in under if row["re"].match(p[len(base) + 1:]))


def npm_snapshot(tree, rows):
    snap = {}
    for row in rows:
        got = npm_installed(tree, row)
        snap[row["what"]] = None if got is None else {
            "version": got[0], "files": {p: sha256_file(os.path.join(tree, p)) for p in got[1]}}
    return snap


def check_npm_rows(tree, rows, before, problems, notes):
    for row in rows:
        if row["what"] not in before:
            problems.append((row["what"], "was not recorded before the brand step", row))
            continue
        was = before[row["what"]]
        got = npm_installed(tree, row)
        if was is None and got is None:
            notes.append(f"{row['what']}: not installed in this tree: not built here")
            continue
        was_files = (was or {}).get("files", {})
        version, now = got if got else (None, [])
        if got is not None and version != row["version"]:
            problems.append((f"node_modules/{row['package']}/package.json",
                             f"says version {version}, not the row's {row['version']}", row))
        if got is not None and not now:
            problems.append((row["what"], "matches no file of the installed package", row))
        for p in sorted(set(was_files) - set(now)):
            problems.append((p, "removed", row))
        for p in now:
            if p not in was_files:
                problems.append((p, "written (a new file the row covers)", row))
            elif sha256_file(os.path.join(tree, p)) != was_files[p]:
                problems.append((p, "changed (its bytes are not the ones recorded before the brand step)", row))


# ── the list and this script, against what `before` recorded ──────────

def check_self(tree, state, files, problems):
    row = {"licence": "MPL-2.0", "why": "the check and its list must be the recorded commit's"}
    me = os.path.abspath(__file__)
    if sha256_file(me) != state["script_sha256"]:
        problems.append((me, "is not the check `before` ran (its sha256 differs)", row))
    if SELF_IN_TREE in files:
        if blobs_unfiltered(tree, [me])[0] != files[SELF_IN_TREE][1]:
            problems.append((me, f"is not the recorded commit's {SELF_IN_TREE}", row))
        compare_to_commit(tree, [SELF_IN_TREE], files, row, problems)
    lst = state["list"]
    if not os.path.isfile(lst) or sha256_file(lst) != state["list_sha256"]:
        problems.append((lst, "changed or removed since `before` read it", row))
    rel = os.path.relpath(lst, tree).replace(os.sep, "/")
    if rel in files:
        compare_to_commit(tree, [rel], files, row, problems)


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
    files = commit_files(tree, head_of(tree))
    for row in (r for r in rows if r["kind"] == "file"):
        if not any(row["re"].match(p) for p in files):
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
            got = npm_installed(tree, row)
            if got is None:
                problems.append(f"{row['what']}: {row['package']} is not installed in {tree}/node_modules (run bun install --frozen-lockfile first)")
                continue
            if got[0] != row["version"]:
                problems.append(f"{row['what']}: node_modules holds {row['package']} {got[0]}")
            if not got[1]:
                problems.append(f"{row['what']}: matches no file of the installed {row['package']}")
    return problems


def main(argv):
    ap = argparse.ArgumentParser(prog=NAME, add_help=True)
    ap.add_argument("mode", choices=["before", "check", "rows"])
    ap.add_argument("--tree", default=DEFAULT_TREE)
    ap.add_argument("--list", default=DEFAULT_LIST)
    ap.add_argument("--state")
    ap.add_argument("--state-sha256")
    ap.add_argument("--commit")
    ap.add_argument("--target-dir")
    ap.add_argument("--require-built", default="")
    try:
        a = ap.parse_args(argv)
    except SystemExit as e:
        return 2 if e.code else 0
    tree = os.path.abspath(a.tree)
    try:
        if a.mode in ("before", "check") and not a.state:
            raise Usage(f"{a.mode} needs --state FILE")
        if a.mode == "rows":
            rows = parse_rows(read_list(a.list), a.list)
            problems = rows_problems(tree, rows)
            for p in problems:
                print(f"{NAME}: OUT OF DATE: {p}", file=sys.stderr)
            if problems:
                print(f"{NAME}: {a.list}: {len(problems)} row problem(s); fix the list", file=sys.stderr)
                return 1
            print(f"{NAME}: {len(rows)} rows, each names what is there")
            return 0
        if a.mode == "before":
            lines = read_list(a.list)
            rows = parse_rows(lines, a.list)
            head = head_of(tree)
            if a.commit and a.commit != head:
                raise Usage(f"{tree} is at {head}, not {a.commit}")
            snap = npm_snapshot(tree, [r for r in rows if r["kind"] == "npm"])
            lst = os.path.abspath(a.list)
            state = {"tree": tree, "head": head, "list": lst, "list_sha256": sha256_file(lst), "rows": lines,
                     "script_sha256": sha256_file(os.path.abspath(__file__)), "npm": snap}
            with open(a.state, "w", encoding="utf-8") as f:
                json.dump(state, f, indent=1, sort_keys=True)
            n = sum(len(v["files"]) for v in snap.values() if v)
            print(f"{NAME}: recorded commit {head}, {len(rows)} rows and {n} installed npm file(s), in {a.state}")
            return 0
        if not a.state_sha256:
            raise Usage("check needs --state-sha256 HEX (the state's sha256, taken right after before)")
        if sha256_file(a.state) != a.state_sha256:
            print(f"{NAME}: {a.state}: is not the state `before` wrote (its sha256 is not {a.state_sha256})", file=sys.stderr)
            print(f"{NAME}: REFUSED: the record changed during the brand step", file=sys.stderr)
            return 1
        with open(a.state, encoding="utf-8") as f:
            state = json.load(f)
        if state.get("tree") != tree:
            raise Usage(f"{a.state} was recorded for {state.get('tree')}, not {tree}")
        rows = parse_rows(state["rows"], f"{a.state} (the recorded list)")
        require = [c for c in a.require_built.split(",") if c]
        problems, notes = [], []
        head = head_of(tree)
        if head != state["head"]:
            problems.append(("HEAD", f"moved from {state['head']} to {head} during the brand step",
                             {"licence": "MPL-2.0", "why": "the files are proved against the recorded commit"}))
        files = commit_files(tree, state["head"])
        check_self(tree, state, files, problems)
        check_file_rows(tree, [r for r in rows if r["kind"] == "file"], files, problems)
        check_cargo_rows(tree, [r for r in rows if r["kind"] == "cargo"], problems, notes,
                         target=os.path.abspath(a.target_dir) if a.target_dir else None, require=require,
                         files=files)
        check_npm_rows(tree, [r for r in rows if r["kind"] == "npm"], state.get("npm", {}), problems, notes)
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
