#!/usr/bin/env python3
"""The zone gate: no new hard-coded `k2.dev` in Rust or renderer code.

    python3 scripts/garden/zone-gate.py             check; exit 1 on a failure
    python3 scripts/garden/zone-gate.py --tighten   lower each ceiling to today's
                                                    count and drop rows at zero
    python3 scripts/garden/zone-gate.py --list      print every counted line
    ... --area renderer                             the same for src/ (TypeScript);
                                                    the default area is rust
    ... --area builders                             Rust code that builds a box's
                                                    name from its label
    ... --area k5                                   Rust code that spells out
                                                    k5.dev (our second zone)

The zone lives in crates/k2-client/src/hosts.rs (`k2_core::hosts`). Code
that builds a box's name or asks whether a host is ours calls that module.
This gate counts the lines of Rust code that still spell the zone out, per
file, and holds each file to its ceiling in scripts/garden/zone-ceilings.txt
(`<lines> <path>`). Two rules:
  1. A listed file may not have more such lines than its ceiling.
  2. A file that is not listed may have none.
So the count can only fall. When this fails, call `hosts::box_host`,
`hosts::in_zone`, `hosts::ZONE` or `hosts::ZONE_SUFFIX`, or put a new
service address beside the others and say why in the commit.

What is counted: a line under crates/ or src-tauri/src/ in a .rs file that
has `k2.dev` outside a `//` comment. Not counted: the hosts and brand modules
and the brand file reader's host rules (crates/k2-brand/src/brand_file_hosts.rs, which refuse
our zones in a partner's brand file),
test files (a path part named tests, benches, fuzz or fixtures, or a file
named *_tests.rs, *_test.rs, tests.rs or test_*.rs), and each inline
`#[cfg(test)]` (or `#[cfg(all(test, ...))]`) `mod name {` to the brace that
closes it (the CLI-name flip's test_mod_lines; the code after the module is
counted again). A `#[cfg(test)] mod name;` only declares a test file, so the
code after it is still counted. Tests keep the literal on purpose: they
pin what the zone is.

The renderer area (--area renderer) is the same idea for src/: .ts and
.tsx lines with `k2.dev` outside a comment, test files (*.test.ts, *.test.tsx,
*.wktest.ts, fixtures) left out, the modules being src/renderer/lib/hosts.ts and brand.ts, and
the ceilings scripts/garden/zone-ceilings-renderer.txt. Much of what is left
there is copy shown to people ("your k2.dev account"): it stays listed until
the copy itself is decided.

The builders area (--area builders, multi-zone step A2) counts Rust lines
that build a box's name from its label, or take the build's zone for the
box's own, instead of asking the box's held names (the names seam,
crates/k2-core/src/tunnel/names.rs: `primary_host`, `hosts`, `box_zone`;
and crates/k2-core/src/tunnel/own_names.rs: `OwnNames::of`, every name the
box is served under). A K5 server that kept `<label>.k2.dev` serves k2.dev,
so a name built under the build's zone (k5.dev) is not its own. Counted,
outside a comment: `box_host(`, `SUBDOMAIN_HOST`, `ZONE_SUFFIX`, the
build's zone by itself (`hosts::ZONE`, `PRIMARY_ZONE`, `PLATFORM_ZONE`,
`APP_ZONE`, `WEB_APP_HOST_SUFFIX`, `box_zone!()`), the name builders
`app_host(`, `voice_host(` and `turn_host(` (by path or imported bare), and
a one-line `use ...hosts::{...}` importing any of them. Same files, same
test rules as the rust area; the modules are hosts.rs, brand.rs, the seam
and own_names.rs; the ceilings are scripts/garden/zone-ceilings-builders.txt.

The k5 area (--area k5) is the same rule for our second zone: Rust lines
that spell out `k5.dev` outside a comment. Brand k5 names its boxes under
k5.dev from its brand file (`zones.label`, read through k2_core::hosts), so
a new hard-coded k5.dev is as wrong as a new k2.dev. Same files and test
rules as the rust area; the modules are the same three plus brand_text.rs
(the hosts module keeps k5.dev among our zones and holds its control
twins, the brand file's reader refuses it to a partner, brand_text.rs
writes the shell copy's zone pairs and holds no host logic); the ceilings are
scripts/garden/zone-ceilings-k5.txt.

For tests: --root DIR and --ceilings FILE point it at another tree.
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

SKIP_DIRS = {"target", "node_modules", ".git", "binaries", "tests", "benches", "fuzz", "fixtures", "__tests__", "dist"}
K2_DEV = re.compile(r"k2\.dev")
K5_DEV = re.compile(r"k5\.dev")
BUILDER = re.compile(
    r"(?<![A-Za-z0-9_])(box_host\(|SUBDOMAIN_HOST(?![A-Za-z0-9_])|ZONE_SUFFIX(?![A-Za-z0-9_])"
    # The build's zone by itself, or the brand's sign-in edge zone.
    r"|hosts::(?:ZONE|PRIMARY_ZONE|PLATFORM_ZONE|APP_ZONE|WEB_APP_HOST_SUFFIX)(?![A-Za-z0-9_])"
    r"|box_zone!\s*\("
    # The hosts module's name builders, by path or imported bare.
    r"|hosts::(?:app|voice|turn)_host\(|(?<![A-Za-z0-9_:.])(?<!fn )(?:app|voice|turn)_host\()"
    # A one-line `use ...hosts::{...}` import of any of them.
    r"|hosts::\{[^}]*(?<![A-Za-z0-9_])(?:ZONE|PRIMARY_ZONE|PLATFORM_ZONE|APP_ZONE|WEB_APP_HOST_SUFFIX|ZONE_SUFFIX"
    r"|box_host|app_host|voice_host|turn_host)(?![A-Za-z0-9_])")
COMMENT_TAIL = re.compile(r"\s//.*$")

# Per area: where to look, which files, which are tests, the module that may
# spell the zone out, the ceilings file, and what the failure tells you to use.
AREA_RULES = {
    "rust": {
        "dirs": ("crates", "src-tauri/src"),
        "ext": (".rs",),
        "test_file": re.compile(r"(^tests\.rs$|_tests?\.rs$|^test_.*\.rs$)"),
        # The brand file's reader names our zones to keep a partner brand off them;
        # the CLI's page rename (k5-cli's brand_text.rs) names them as the
        # sources spell them, to put the brand's own in their place.
        "modules": ("crates/k2-client/src/hosts.rs", "crates/k2-client/src/brand.rs",
                    "crates/k2-brand/src/brand_file_hosts.rs", "crates/k2-brand/src/brand_text.rs"),
        "ceilings": "zone-ceilings.txt",
        "use": "k2_core::hosts",
        "comment": ("//",),
        "skip_test_mods": True,
        "pattern": K2_DEV,
        "what": "k2.dev",
    },
    "renderer": {
        "dirs": ("src",),
        "ext": (".ts", ".tsx"),
        "test_file": re.compile(r"(\.test\.tsx?$|\.wktest\.ts$|\.spec\.tsx?$|-fixture\.ts$|\.d\.ts$|\.generated\.ts$)"),
        "modules": ("src/renderer/lib/hosts.ts", "src/renderer/lib/brand.ts"),
        "ceilings": "zone-ceilings-renderer.txt",
        "use": "@/lib/hosts",
        "comment": ("//", "*", "/*", "{/*"),
        "skip_test_mods": False,
        "pattern": K2_DEV,
        "what": "k2.dev",
    },
    "builders": {
        "dirs": ("crates", "src-tauri/src"),
        "ext": (".rs",),
        "test_file": re.compile(r"(^tests\.rs$|_tests?\.rs$|^test_.*\.rs$)"),
        "modules": ("crates/k2-client/src/hosts.rs", "crates/k2-client/src/brand.rs",
                    "crates/k2-core/src/tunnel/names.rs", "crates/k2-core/src/tunnel/own_names.rs"),
        "ceilings": "zone-ceilings-builders.txt",
        "use": "the box's held names (k2_core::tunnel::own_names::OwnNames::of, or names::primary_host / box_zone)",
        "comment": ("//",),
        "skip_test_mods": True,
        "pattern": BUILDER,
        "what": "a box name builder (box_host, SUBDOMAIN_HOST, ZONE_SUFFIX, the build's zone, app_host/voice_host/turn_host)",
    },
    "k5": {
        "dirs": ("crates", "src-tauri/src"),
        "ext": (".rs",),
        "test_file": re.compile(r"(^tests\.rs$|_tests?\.rs$|^test_.*\.rs$)"),
        "modules": ("crates/k2-client/src/hosts.rs", "crates/k2-client/src/brand.rs",
                    "crates/k2-brand/src/brand_file_hosts.rs", "crates/k2-brand/src/brand_text.rs"),
        "ceilings": "zone-ceilings-k5.txt",
        "use": "k2_core::hosts (the brand file's zones)",
        "comment": ("//",),
        "skip_test_mods": True,
        "pattern": K5_DEV,
        "what": "k5.dev",
    },
}


def counted_lines(path, rules):
    """(line number, text) for each counted line of one file."""
    with open(path, encoding="utf-8", errors="replace") as f:
        text = f.read()
    if not rules["pattern"].search(text):
        return []
    lines = text.split("\n")
    skip = set()
    if rules["skip_test_mods"]:
        skip, open_at = flip.test_mod_lines(text)
        if skip is None:
            sys.exit(f"zone-gate: {path}:{open_at}: no closing '}}' for this test module")
    out = []
    for i, line in enumerate(lines):
        s = line.strip()
        if i in skip or not rules["pattern"].search(line) or s.startswith(rules["comment"]):
            continue
        if rules["pattern"].search(COMMENT_TAIL.sub("", line)):
            out.append((i + 1, s))
    return out


def scan(root, rules=None):
    """{relative path: [(line number, text)]} for files with a counted line."""
    rules = rules or AREA_RULES["rust"]
    found = {}
    for area in rules["dirs"]:
        for dirpath, dirnames, filenames in os.walk(os.path.join(root, area)):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            for name in sorted(filenames):
                if not name.endswith(rules["ext"]) or rules["test_file"].search(name):
                    continue
                full = os.path.join(dirpath, name)
                rel = os.path.relpath(full, root).replace(os.sep, "/")
                if rel in rules["modules"]:
                    continue
                hits = counted_lines(full, rules)
                if hits:
                    found[rel] = hits
    return found


def read_ceilings(path):
    head, rows = [], {}
    with open(path, encoding="utf-8") as f:
        for n, raw in enumerate(f.read().split("\n"), 1):
            if raw.startswith("#") or (not raw.strip() and not rows):
                head.append(raw)
                continue
            if not raw.strip():
                continue
            parts = raw.split(" ", 1)
            if len(parts) != 2 or not parts[0].isdigit() or int(parts[0]) < 1:
                sys.exit(f"zone-gate: {path} line {n}: want '<lines> <path>' with lines above 0, got '{raw}'")
            if parts[1] in rows:
                sys.exit(f"zone-gate: {path} line {n}: {parts[1]} is listed twice")
            rows[parts[1]] = int(parts[0])
    return head, rows


def main(argv):
    root = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ceilings = None
    mode = "check"
    area = "rust"
    args = list(argv)
    while args:
        a = args.pop(0)
        if a == "--tighten":
            mode = "tighten"
        elif a == "--list":
            mode = "list"
        elif a == "--root" and args:
            root = args.pop(0)
        elif a == "--area" and args and args[0] in AREA_RULES:
            area = args.pop(0)
        elif a == "--ceilings" and args:
            ceilings = args.pop(0)
        else:
            sys.exit(f"zone-gate: unknown argument: {a}")
    rules = AREA_RULES[area]
    use = rules["use"]
    what = rules["what"]
    lines_with = f"lines with {what}" if what in ("k2.dev", "k5.dev") else "builder lines"
    if ceilings is None:
        ceilings = os.path.join(root, "scripts", "garden", rules["ceilings"])

    found = scan(root, rules)
    if mode == "list":
        for rel in sorted(found):
            for n, text in found[rel]:
                print(f"{rel}:{n}: {text}")
        return 0

    head, rows = read_ceilings(ceilings)
    if mode == "tighten":
        over = [p for p in sorted(found) if len(found[p]) > rows.get(p, 0)]
        if over:
            for p in over:
                print(f"zone-gate: FAIL {p} has {len(found[p])} {lines_with}, its ceiling is {rows.get(p, 0)}; --tighten never raises one")
            return 1
        kept = sorted(((len(found[p]), p) for p in found), key=lambda r: (-r[0], r[1]))
        with open(ceilings, "w", encoding="utf-8") as f:
            f.write("\n".join(head + [f"{n} {p}" for n, p in kept]) + "\n")
        print(f"zone-gate: ceilings tightened: {sum(n for n, _ in kept)} lines in {len(kept)} files.")
        return 0

    failed = False
    for p in sorted(found):
        have, cap = len(found[p]), rows.get(p)
        if cap is None:
            failed = True
            for n, text in found[p]:
                print(f"zone-gate: FAIL {p}:{n} spells out {what} and the file is not listed: use {use}. {text[:120]}")
        elif have > cap:
            failed = True
            print(f"zone-gate: FAIL {p} has {have} {lines_with}, its ceiling is {cap}: use {use} for the new one.")
    if failed:
        return 1
    slack = [p for p in rows if len(found.get(p, [])) < rows[p]]
    if slack:
        print(f"zone-gate: {len(slack)} file(s) are below their ceiling; run scripts/garden/zone-gate.py --tighten to lock that in.")
    total = sum(len(v) for v in found.values())
    print(f"zone-gate: ok ({total} lines in {len(found)} files still spell out {what}).")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
