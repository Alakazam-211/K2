#!/usr/bin/env python3
"""No shipped code fetches a provenance id.

    python3 scripts/garden/provenance-no-fetch.py              check; exit 1 on a failure
    python3 scripts/garden/provenance-no-fetch.py --list-files print the files it reads
    ... --root DIR                                             another tree (for tests)

A job's provenance names its build type and its builder with ids under
https://k2.dev/compute/ (BUILD_TYPE, BUILDER_ID_OWNER and
BUILDER_ID_OWNER_SERVER in crates/k2-node-proto/src/provenance.rs and
crates/kessel-attest/src/statement.rs). They are names, never addresses:
a partner build prints them and must never dial k2.dev for them.

First the check reads those constants from both files. A file with none,
or an id not under https://k2.dev/compute/, fails the run: the scan can't
pass by looking for nothing.

Then it reads the shipped code (crates/, src-tauri/, src/renderer/, cli/;
test folders and test files left out, as are other teams' libraries
(vendor/, zen-lib/, *.min.js), and a Rust file's inline
`#[cfg(test)] mod name {` to the brace that closes it, by the CLI-name
flip's test_mod_lines) for every call that fetches, dials or
builds a URL: HTTP clients (reqwest, ureq, .get/.post and the like,
post_json, fetch, axios), URL and URI builders (Url::parse, new URL,
.uri), sockets (connect_async, TcpStream::connect, WebSocket), links
opened for a person (openExternal, .open) and curl, wget or urlopen in the
shell CLI. A call fails the check when its argument holds an id: the
literal prefix k2.dev/compute/, a constant's name, a provenance field
(builder_id, builderId, build_type, buildType, builder.id), or a name the
same file set from one of those (`let url = format!("{BUILDER_ID_OWNER}..")`).
Comment lines are not read.
"""
import importlib.util
import os
import re
import sys

# Test modules, by the CLI-name flip's own reader of strings and comments
# (loaded by path: its file name has hyphens). No bytecode is written.
sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location(
    "cli_name_flip", os.path.join(os.path.dirname(os.path.abspath(__file__)), "cli-name-flip.py"))
flip = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(flip)

SOURCES = ("crates/k2-node-proto/src/provenance.rs", "crates/kessel-attest/src/statement.rs")
PREFIX = "https://k2.dev/compute/"
SCAN_DIRS = ("crates", "src-tauri", "src/renderer", "cli")
EXTS = (".rs", ".ts", ".tsx", ".js", ".mjs", ".cjs", ".sh", ".py")
SKIP_DIRS = {"target", "node_modules", ".git", "tests", "benches", "fuzz", "fixtures", "__tests__", "dist", "testdata", "vendor", "zen-lib"}
TEST_FILE = re.compile(r"(^tests\.rs$|_tests?\.rs$|^test_.*\.rs$|\.test\.[cm]?[jt]sx?$|\.spec\.[jt]sx?$|\.wktest\.ts$|-fixture\.ts$|\.d\.ts$|\.min\.js$)")
CONST = re.compile(r'^\s*pub const ([A-Z][A-Z0-9_]*): &str = "([^"]*)";', re.M)
COMMENT = re.compile(r"^\s*(//|/\*|\*|#(?![\[!]))")

# A call that fetches, dials, builds a URL or opens a link, each up to the
# call's opening parenthesis. Each starts with a literal, so a pass over a
# file is quick; a match right after a word character is not a call of it
# (prefetch( is not fetch().
CALL_NAMES = ("post_json", "get_json", "http_get", "http_post", "http_request", "fetch_json", "fetch_text", "fetch",
              "fetchJson", "openExternal", "openUrl", "open_url", "connect_async", "urlopen")
PAREN_CALLS = [re.compile(x) for x in (
    r"reqwest::(?:blocking::)?(?:get|Client::new\(\)\s*\.\s*\w+)\s*\(",
    r"ureq::(?:get|post|put|patch|delete|head|request)\s*\(",
    r"\.\s*(?:get|post|put|patch|delete|head|request|request_url|uri|open|send_request)\s*\(",
    r"Url::(?:parse|join|options)\s*\(",
    r"Uri::(?:from_str|try_from|from_static)\s*\(",
    r"\.parse::<\s*(?:Url|Uri|http::Uri)\s*>\s*\(",
    r"TcpStream::connect\s*\(",
    r"new\s+(?:URL|WebSocket|EventSource|Request)\s*\(",
    r"axios(?:\.\w+)?\s*\(",
    r"urllib\.request\.Request\s*\(",
    r"HTTPS?Connection\s*\(",
    r"requests\.(?:get|post|put|delete|head)\s*\(",
)] + [re.compile(re.escape(n) + r"\s*\(") for n in CALL_NAMES]
WORD_CALLS = [re.compile(r"curl(?![\w-])"), re.compile(r"wget(?![\w-])")]
FIELDS = ("builder_id", "builderId", "build_type", "buildType")
ASSIGN = re.compile(
    r"(?:\b(?:let(?:\s+mut)?|const|static|var)\s+([A-Za-z_]\w*)\s*(?::[^=;\n]*)?=(?![=>])"
    r"|^\s*(?:local\s+|export\s+)?([A-Za-z_]\w*)=)",
    re.M,
)


def read_ids(root):
    """The provenance constants: [(file, name, value)]; exits on a problem."""
    ids = []
    for rel in SOURCES:
        path = os.path.join(root, rel)
        if not os.path.isfile(path):
            sys.exit(f"provenance-no-fetch: FAILED: no {rel}; the ids moved, so the scan must move with them")
        with open(path, encoding="utf-8") as f:
            found = [(rel, n, v) for n, v in CONST.findall(f.read()) if "k2.dev/" in v.lower()]
        if not found:
            sys.exit(f"provenance-no-fetch: FAILED: found no provenance ids in {rel} (pub const NAME: &str = \"https://k2.dev/...\")")
        for _, n, v in found:
            if not v.startswith(PREFIX):
                sys.exit(f"provenance-no-fetch: FAILED: {rel}: {n} = {v!r} is not under {PREFIX}; update the scan")
        ids.extend(found)
    return ids


def shipped_files(root):
    out = []
    for top in SCAN_DIRS:
        base = os.path.join(root, top)
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            for name in sorted(filenames):
                if TEST_FILE.search(name):
                    continue
                p = os.path.join(dirpath, name)
                rel = os.path.relpath(p, root).replace(os.sep, "/")
                if name.endswith(EXTS):
                    out.append(rel)
                elif top == "cli" and "." not in name and not os.path.islink(p):
                    with open(p, "rb") as f:
                        if f.read(2) == b"#!":
                            out.append(rel)
    return out


def code_lines(path, rel):
    """The file's lines, comment lines and a Rust file's inline test
    modules blanked (so line numbers stay the file's own)."""
    with open(path, encoding="utf-8", errors="replace") as f:
        text = f.read()
    lines = text.split("\n")
    skip = set()
    if rel.endswith(".rs"):
        skip, open_at = flip.test_mod_lines(text)
        if skip is None:
            sys.exit(f"provenance-no-fetch: FAILED: {rel}:{open_at}: no closing '}}' for this test module")
    return ["" if i in skip or COMMENT.match(x) else x for i, x in enumerate(lines)]


def argument(text, start):
    """The text of a call's argument: from just after `(` at start to its
    matching `)` (at most 4000 characters)."""
    depth, i = 1, start
    end = min(len(text), start + 4000)
    while i < end and depth:
        c = text[i]
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
        i += 1
    return text[start:i - 1 if depth == 0 else i]


def word_argument(text, start):
    """A shell command's words: to the end of its line, with \\ continuations."""
    out = []
    i = start
    while True:
        j = text.find("\n", i)
        j = len(text) if j < 0 else j
        line = text[i:j]
        out.append(line)
        if not line.rstrip().endswith("\\") or j >= len(text):
            break
        i = j + 1
    return "\n".join(out)


def has_ref(text, refs):
    return any(r.search(text) for r in refs)


def calls_in(text):
    """Every call in the text: (start, end, the call, a shell command?)."""
    for rx in PAREN_CALLS:
        for m in rx.finditer(text):
            if m.start() and (text[m.start() - 1].isalnum() or text[m.start() - 1] == "_") and not m.group(0).startswith("."):
                continue
            yield m.start(), m.end(), m.group(0), False
    for rx in WORD_CALLS:
        for m in rx.finditer(text):
            if m.start() and (text[m.start() - 1].isalnum() or text[m.start() - 1] in "_-"):
                continue
            yield m.start(), m.end(), m.group(0), True


def scan(root, ids):
    names = sorted({n for _, n, _ in ids})
    base_refs = [re.compile(r"(?<![A-Za-z0-9.-])k2\.dev/compute/", re.I)]
    base_refs += [re.compile(r"(?<![A-Za-z0-9_])" + re.escape(n) + r"(?![A-Za-z0-9_])") for n in names + list(FIELDS)]
    base_refs.append(re.compile(r"\bbuilder\s*\.\s*id\b"))
    # Words that must be in a file for any ref to match in it (a quick
    # test before the patterns).
    tokens = ("k2.dev/compute/",) + tuple(names) + FIELDS + ("builder",)
    files = shipped_files(root)
    calls, carried, id_files, hits = 0, 0, 0, []
    for rel in files:
        lines = code_lines(os.path.join(root, rel), rel)
        text = "\n".join(lines)
        found = list(calls_in(text))
        calls += len(found)
        low = text.lower()
        if not any(t.lower() in low for t in tokens) or not has_ref(text, base_refs):
            # No id anywhere in the file, so no call's argument holds one.
            continue
        id_files += 1
        refs = list(base_refs)
        # Names this file sets from an id, to a fixed point.
        tainted = set()
        for _ in range(5):
            grew = False
            for m in ASSIGN.finditer(text):
                name = m.group(1) or m.group(2)
                if name in tainted:
                    continue
                rhs_end = text.find(";", m.end())
                nl = text.find("\n", m.end())
                if rhs_end < 0 or rhs_end - m.end() > 600:
                    rhs_end = nl if nl >= 0 else len(text)
                if has_ref(text[m.end():rhs_end], refs):
                    tainted.add(name)
                    refs.append(re.compile(r"(?<![A-Za-z0-9_$])\$?\{?" + re.escape(name) + r"(?![A-Za-z0-9_])"))
                    grew = True
            if not grew:
                break
        carried += len(tainted)
        for start, end, call, shell in found:
            if shell:
                arg = word_argument(text, end)
            else:
                arg = argument(text, end)
                if "parse::" in call:
                    # A URL parsed from a value: the value is the receiver.
                    arg = text[text.rfind("\n", 0, start) + 1:start] + arg
            if has_ref(arg, refs):
                ln = text.count("\n", 0, start) + 1
                hits.append(f"{rel}:{ln}: {call.strip()} ... {' '.join(arg.split())[:160]}")
    return files, calls, carried, id_files, hits


def main(argv):
    root = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    list_files = False
    args = list(argv)
    while args:
        a = args.pop(0)
        if a == "--root" and args:
            root = args.pop(0)
        elif a == "--list-files":
            list_files = True
        else:
            sys.exit("usage: provenance-no-fetch.py [--root DIR] [--list-files]")
    if list_files:
        print("\n".join(shipped_files(root)))
        return 0
    ids = read_ids(root)
    for rel, n, v in ids:
        print(f"provenance id: {rel}: {n} = {v}")
    files, calls, carried, id_files, hits = scan(root, ids)
    if not files or not calls:
        print(f"provenance-no-fetch: FAILED: read {len(files)} files and {calls} calls; the scan found nothing to read", file=sys.stderr)
        return 1
    summary = (f"{len(ids)} ids from {len(SOURCES)} files, {len(files)} shipped files, {calls} fetch, dial or URL calls read, "
               f"{id_files} files name an id, {carried} names set from one")
    if hits:
        for h in hits:
            print(f"  {h}", file=sys.stderr)
        print(f"provenance-no-fetch: FAILED: {len(hits)} calls fetch a provenance id ({summary})", file=sys.stderr)
        return 1
    print(f"provenance-no-fetch: no call fetches a provenance id ({summary})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
