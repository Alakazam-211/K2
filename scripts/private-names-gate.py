#!/usr/bin/env python3
"""The private-names gate: no private name in what the CLI prints.

    python3 scripts/private-names-gate.py [--require-list] [--list FILE] [PATH...]

The repo is public. A private list of names (people, machines, boxes,
workspaces) is kept OUTSIDE the tree: --list FILE, else
$K2_PRIVATE_NAMES_FILE, else ~/.k2-release/private-names.salted. Its names
are never written into the repo, and this gate never prints one: a hit
names the file, the line and the list's row number.

The list comes in two forms, told apart by its first line:
  plain   one name per line, `#` for comments.
  salted  made by scripts/garden/private-names-salt.py from a plain list:
          a header `# k2 private names: sha256, salt <hex>` and one hash
          per line, sha256 of the salt's hex then the lowercased name. A
          machine that holds this form holds no name.

Text is read as tokens: lowercased runs of letters, digits, `-` and `_`
(so a machine name like `node7-vin` stays one token). Each token, and
every run of up to three of its `-` parts, is a candidate, so a name
inside a longer hyphenated word still matches. A candidate that is a
listed name (or, in the salted form, whose hash is listed) is a hit.

The default paths are the CLI's text and everything copied from it:
cli/text, the k5 CLI's help tables (crates/k5-cli/src/help_captured.txt,
help_native.txt) and the CLI explorer's catalog
(src/shared/cli-catalog.generated.json), and WHATS_NEW.md, which the app
shows in What's new. PATH arguments (files or
folders, such as a brand's collected corpus) replace them.

A listed name that is also a public term the CLI must print (a wire
value, a public endpoint's label) is allowed by
scripts/private-names-allow.txt: <sha256 of the lowercased name><TAB>
<reason>. The row is a plain hash only of a word that is public anyway; the
allow file names no word. With the default paths, a row no line uses
fails (stale).

With no list (public CI has none), the gate prints
`private-names-gate: private name list not present; skipped` and exits 0:
that line is not a pass. With --require-list or K2_PRIVATE_NAMES_REQUIRED=1
(the release sets them), a missing or empty list fails.
"""
import hashlib
import os
import re
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
DEFAULT_LIST = "~/.k2-release/private-names.salted"
DEFAULT_PATHS = ("cli/text", "crates/k5-cli/src/help_captured.txt", "crates/k5-cli/src/help_native.txt",
                 "src/shared/cli-catalog.generated.json", "WHATS_NEW.md")
ALLOW = os.path.join(ROOT, "scripts", "private-names-allow.txt")
SKIP_DIRS = {".git", "node_modules", "target"}
SALTED_HEADER = re.compile(r"# k2 private names: sha256, salt ([0-9a-f]{32,})$")
TOKEN = re.compile(r"[a-z0-9_-]+")
NAME = re.compile(r"[a-z0-9_]+(?:-[a-z0-9_]+)*")
MAX_PARTS = 3


def salted(salt, name):
    return hashlib.sha256((salt + name.lower()).encode("utf-8")).hexdigest()


def read_list(path):
    """(form, {key: list row}) where a key is a name (plain) or a hash (salted)."""
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    m = SALTED_HEADER.match(lines[0].strip()) if lines else None
    keys = {}
    for n, line in enumerate(lines, 1):
        w = line.strip()
        if not w or w.startswith("#"):
            continue
        if m:
            if not re.fullmatch(r"[0-9a-f]{64}", w):
                sys.exit(f"private-names-gate: {path}:{n}: not a sha256 hash")
            keys.setdefault(w, n)
        else:
            w = w.lower()
            if not NAME.fullmatch(w):
                sys.exit(f"private-names-gate: {path}:{n}: not a name the gate reads as a token "
                         "(letters, digits, - and _)")
            keys.setdefault(w, n)
    return ("salted", m.group(1)) if m else ("plain", None), keys


def candidates(line):
    for tok in TOKEN.findall(line.lower()):
        parts = [p for p in tok.split("-")]
        yield tok
        for i in range(len(parts)):
            for j in range(i + 1, min(len(parts), i + MAX_PARTS) + 1):
                run = "-".join(parts[i:j])
                if run and run != tok:
                    yield run


def read_allow(path):
    rows = {}
    if not os.path.isfile(path):
        return rows
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f.read().split("\n"), 1):
            if not line.strip() or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) != 2 or not re.fullmatch(r"[0-9a-f]{64}", cols[0]) or not cols[1].strip():
                sys.exit(f"private-names-gate: {path}:{n}: not <sha256 of a name><TAB><reason>")
            rows[cols[0]] = n
    return rows


def files_under(paths):
    out = []
    for p in paths:
        full = p if os.path.isabs(p) else os.path.join(ROOT, p)
        if os.path.isfile(full):
            out.append(full)
        elif os.path.isdir(full):
            for dirpath, dirnames, filenames in os.walk(full):
                dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
                out.extend(os.path.join(dirpath, f) for f in sorted(filenames))
        else:
            sys.exit(f"private-names-gate: no {p}")
    return out


def main(argv):
    require = os.environ.get("K2_PRIVATE_NAMES_REQUIRED", "") == "1"
    list_path = None
    paths = []
    args = list(argv)
    while args:
        a = args.pop(0)
        if a == "--require-list":
            require = True
        elif a == "--list" and args:
            list_path = args.pop(0)
        elif a.startswith("-"):
            sys.exit("usage: private-names-gate.py [--require-list] [--list FILE] [PATH...]")
        else:
            paths.append(a)
    if list_path is None:
        list_path = os.environ.get("K2_PRIVATE_NAMES_FILE") or os.path.expanduser(DEFAULT_LIST)
    (form, salt), keys = read_list(list_path) if os.path.isfile(list_path) else (("none", None), {})
    if not keys:
        if require:
            print("private-names-gate: FAILED: the private name list is required (--require-list or "
                  "K2_PRIVATE_NAMES_REQUIRED=1) and is missing or empty; set K2_PRIVATE_NAMES_FILE", file=sys.stderr)
            return 1
        print("private-names-gate: private name list not present; skipped")
        return 0
    key_of = (lambda c: salted(salt, c)) if form == "salted" else (lambda c: c)
    allow = read_allow(ALLOW)
    seen = set()
    files = files_under(paths or DEFAULT_PATHS)
    hits = 0
    for path in files:
        rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
        with open(path, encoding="utf-8", errors="replace") as f:
            lines = f.read().split("\n")
        for ln, line in enumerate(lines, 1):
            rows = set()
            for c in set(candidates(line)):
                k = key_of(c)
                if k not in keys:
                    continue
                plain = hashlib.sha256(c.encode("utf-8")).hexdigest()
                if plain in allow:
                    seen.add(plain)
                else:
                    rows.add(keys[k])
            if rows:
                hits += 1
                print(f"  {rel}:{ln}: a private name (list rows {', '.join(map(str, sorted(rows)))})", file=sys.stderr)
    stale = [] if paths else [k for k in allow if k not in seen]
    for k in stale:
        print(f"  stale allow row ({os.path.relpath(ALLOW, ROOT)}:{allow[k]}): no line uses it", file=sys.stderr)
    if hits or stale:
        print(f"private-names-gate: FAILED: {hits} lines hold a private name, {len(stale)} stale allow rows "
              f"({len(keys)} names, {form} list, {len(files)} files)", file=sys.stderr)
        return 1
    print(f"private-names-gate: ok ({len(keys)} names, {form} list, {len(files)} files, {len(seen)} allowed public terms)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
