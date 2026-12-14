#!/usr/bin/env python3
"""The private-names gate: no private name in the source tree.

    python3 scripts/private-names-gate.py [--require-list] [--list FILE] [PATH...]
    python3 scripts/private-names-gate.py --line-row FILE:LINE

For tests: --root DIR reads another tree and --allow FILE another allow file.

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
(so a machine name like `node7-vin` stays one token); a `\n`, `\r` or `\t`
escape ends one. Each token, and
every run of up to three of its `-` parts, is a candidate, so a name
inside a longer hyphenated word still matches. A candidate that is a
listed name (or, in the salted form, whose hash is listed) is a hit.

With no PATH, the gate reads the whole source tree: every text file under
the repo root, read from the checkout (not `git ls-files`: a K2 Compute
node's checkout belongs to another user and git refuses it). It skips what
.gitignore keeps out of the repo (`.git`, `node_modules`, `target`, `dist`
but `sdk/server/dist`, `out`, `.k2` but its two tracked files, the agent
harness files) and two folders other teams own: `vendor/` and
`third_party/`. A file with a NUL byte in its first 8 KiB is binary and
skipped. PATH arguments (files or folders, such as a brand's collected
corpus) replace the tree.

Two kinds of allow rows, in scripts/private-names-allow.txt:
  <sha256 of the lowercased word><TAB><reason>
      a listed name that is also a public term the CLI must print (a wire
      value, a public endpoint's label). The row is a plain hash only of a
      word that is public anyway.
  <path><TAB><sha256 of the exact line><TAB><reason>
      one line, in one file, kept word for word (a licence credit, config a
      program reads). The line is allowed in that file only, and only while
      it is unchanged: the same words anywhere else, or that line edited,
      are hits. The row holds a hash, not the line, so it names no word.
Neither kind names a word, and the allow file is itself in the tree the
gate reads. With no PATH, a row no line uses fails (stale).
`--line-row FILE:LINE` prints the second kind's first two columns for a
line, to add with a reason.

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
ALLOW_REL = "scripts/private-names-allow.txt"
# Skipped anywhere in the tree: what .gitignore keeps out of every folder.
SKIP_DIRS = {".git", "node_modules", "target", "dist", "__pycache__", ".claude", "test-results"}
SKIP_FILES = {".git", "AGENTS.md", "AGENT.md", "CLAUDE.md", "GEMINI.md", "SKILL.md", ".goosehints", ".DS_Store", ".mcp.json"}
SKIP_FILE_RE = re.compile(r"(^\.env(\..*)?$|\.key$|\.key\.pub$|\.db(-journal|-wal)?$)")
# Skipped by path from the root: ignored build folders, and the folders other teams own.
SKIP_PATHS = {"vendor", "third_party", "out", ".worktrees", ".k2so", ".bmr-wt", "dist-windows", "src-tauri/binaries", "src-tauri/gen",
              "crates/k2-daemon/canonical-ws", "crates/k2-daemon/k2so-ws",
              # K2's own generated agent files for other harnesses (.gitignore).
              ".cursor/rules/k2so.mdc", ".github/copilot-instructions.md"}
SKIP_PATH_RE = re.compile(r"^\.opencode/agent/k2so[^/]*\.md$")
KEEP_DIST = {"sdk/server/dist"}
# Under .k2/ only these are in the repo.
K2_DIR_FILES = {".k2/ci.toml", ".k2/signer.toml"}
SALTED_HEADER = re.compile(r"# k2 private names: sha256, salt ([0-9a-f]{32,})$")
TOKEN = re.compile(r"[a-z0-9_-]+")
NAME = re.compile(r"[a-z0-9_]+(?:-[a-z0-9_]+)*")
HEX64 = re.compile(r"[0-9a-f]{64}")
ESCAPE = re.compile(r"\\[nrt]")
MAX_PARTS = 3


def sha(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def salted(salt, name):
    return sha(salt + name.lower())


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
            if not HEX64.fullmatch(w):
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
    # A `\n`, `\r` or `\t` escape in source text ends a word, so a name
    # just after one (a test string's second line) is still a token.
    for tok in TOKEN.findall(ESCAPE.sub(" ", line.lower())):
        parts = [p for p in tok.split("-")]
        yield tok
        for i in range(len(parts)):
            for j in range(i + 1, min(len(parts), i + MAX_PARTS) + 1):
                run = "-".join(parts[i:j])
                if run and run != tok:
                    yield run


def read_allow(path):
    """({word hash: row}, {(path, line hash): row}). A missing file allows nothing."""
    words, lines = {}, {}
    if not os.path.isfile(path):
        return words, lines
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f.read().split("\n"), 1):
            if not line.strip() or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) == 2 and HEX64.fullmatch(cols[0]) and cols[1].strip():
                words[cols[0]] = n
            elif (len(cols) == 3 and cols[0].strip() == cols[0] and cols[0] and not os.path.isabs(cols[0])
                  and HEX64.fullmatch(cols[1]) and cols[2].strip()):
                lines[(cols[0], cols[1])] = n
            else:
                sys.exit(f"private-names-gate: {path}:{n}: not <sha256 of a name><TAB><reason> "
                         "or <path><TAB><sha256 of a line><TAB><reason>")
    return words, lines


def skipped(rel, is_dir):
    name = rel.rsplit("/", 1)[-1]
    if rel in SKIP_PATHS or rel.startswith("target-") or SKIP_PATH_RE.match(rel):
        return True
    if is_dir:
        if rel == ".k2":
            return False
        if name == "dist":
            return rel not in KEEP_DIST
        return name in SKIP_DIRS
    if rel.startswith(".k2/"):
        return rel not in K2_DIR_FILES
    return name in SKIP_FILES or bool(SKIP_FILE_RE.search(name))


def tree_files(root):
    """Every file of the source tree under root, by the skip rules above."""
    out = []
    for dirpath, dirnames, filenames in os.walk(root):
        reld = os.path.relpath(dirpath, root).replace(os.sep, "/")
        reld = "" if reld == "." else reld + "/"
        dirnames[:] = sorted(d for d in dirnames if not skipped(reld + d, True))
        out.extend(os.path.join(dirpath, f) for f in sorted(filenames) if not skipped(reld + f, False))
    return out


def files_under(root, paths):
    out = []
    for p in paths:
        full = p if os.path.isabs(p) else os.path.join(root, p)
        if os.path.isfile(full):
            out.append(full)
        elif os.path.isdir(full):
            for dirpath, dirnames, filenames in os.walk(full):
                dirnames[:] = sorted(d for d in dirnames if d not in {".git", "node_modules", "target"})
                out.extend(os.path.join(dirpath, f) for f in sorted(filenames))
        else:
            sys.exit(f"private-names-gate: no {p}")
    return out


def text_lines(path):
    """The file's lines, or None for a binary file (a NUL in its first 8 KiB)."""
    with open(path, "rb") as f:
        data = f.read()
    if b"\0" in data[:8192]:
        return None
    return data.decode("utf-8", errors="replace").split("\n")


def line_row(root, spec):
    path, _, n = spec.rpartition(":")
    if not path or not n.isdigit():
        sys.exit("usage: private-names-gate.py --line-row FILE:LINE")
    full = path if os.path.isabs(path) else os.path.join(root, path)
    rel = os.path.relpath(full, root).replace(os.sep, "/")
    lines = text_lines(full) or []
    if not 1 <= int(n) <= len(lines):
        sys.exit(f"private-names-gate: {rel} has no line {n}")
    print(f"{rel}\t{sha(lines[int(n) - 1])}\t")
    return 0


def main(argv):
    require = os.environ.get("K2_PRIVATE_NAMES_REQUIRED", "") == "1"
    list_path = None
    root = ROOT
    allow_path = None
    paths = []
    args = list(argv)
    usage = ("usage: private-names-gate.py [--require-list] [--list FILE] [--root DIR] [--allow FILE] [PATH...]\n"
             "       private-names-gate.py --line-row FILE:LINE")
    while args:
        a = args.pop(0)
        if a == "--require-list":
            require = True
        elif a in ("--list", "--root", "--allow", "--line-row") and args:
            v = args.pop(0)
            if a == "--list":
                list_path = v
            elif a == "--root":
                root = os.path.abspath(v)
            elif a == "--allow":
                allow_path = v
            else:
                return line_row(root, v)
        elif a.startswith("-"):
            sys.exit(usage)
        else:
            paths.append(a)
    if allow_path is None:
        allow_path = os.path.join(root, ALLOW_REL)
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
    memo = {}

    def key_of(c):
        if form != "salted":
            return c
        if c not in memo:
            memo[c] = salted(salt, c)
        return memo[c]

    allow_words, allow_lines = read_allow(allow_path)
    seen_words, seen_lines = set(), set()
    files = files_under(root, paths) if paths else tree_files(root)
    hits = 0
    read = 0
    for path in files:
        rel = os.path.relpath(path, root).replace(os.sep, "/")
        lines = text_lines(path)
        if lines is None:
            continue
        read += 1
        for ln, line in enumerate(lines, 1):
            rows = set()
            for c in set(candidates(line)):
                k = key_of(c)
                if k not in keys:
                    continue
                plain = sha(c)
                if plain in allow_words:
                    seen_words.add(plain)
                else:
                    rows.add(keys[k])
            if rows:
                at = (rel, sha(line))
                if at in allow_lines:
                    seen_lines.add(at)
                    continue
                hits += 1
                print(f"  {rel}:{ln}: a private name (list rows {', '.join(map(str, sorted(rows)))})", file=sys.stderr)
    allow_rel = os.path.relpath(allow_path, root).replace(os.sep, "/")
    stale = [] if paths else sorted([allow_words[k] for k in allow_words if k not in seen_words]
                                    + [allow_lines[k] for k in allow_lines if k not in seen_lines])
    for n in stale:
        print(f"  stale allow row ({allow_rel}:{n}): no line uses it", file=sys.stderr)
    if hits or stale:
        print(f"private-names-gate: FAILED: {hits} lines hold a private name, {len(stale)} stale allow rows "
              f"({len(keys)} names, {form} list, {read} files)", file=sys.stderr)
        return 1
    print(f"private-names-gate: ok ({len(keys)} names, {form} list, {read} files, {len(seen_words)} allowed public terms, "
          f"{len(seen_lines)} allowed lines)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
