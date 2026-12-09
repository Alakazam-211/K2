#!/usr/bin/env python3
"""The release's brand check: every binary of a bundle carries one brand's
mark, the brand being released.

    python3 scripts/brand/check-brand-mark.py --brand <id> [--app <X.app>]... [--tree <dir>]... [<binary>...]

Each binary that asks for its brand or keeps its mark carries
`K5_BRAND_MARK=<id>` and a NUL (crates/k2-brand/src/mark.rs, BRAND_MARK;
today the daemon, the k5 binary, ptyd, the node runtime, the App engine,
the root helper and the app's own programs). A release names those files
here. The check reads their bytes and runs nothing:

  - every named file carries a mark, exactly one id;
  - every id is <id>: one brand in the bundle, the one being built.

--tree <dir> (an app bundle, an unpacked package): every program in it
(an ELF or Mach-O file, thin or universal) that carries a mark must carry
<id> alone, and the folder must hold at least one marked program. A
program with no mark at all is allowed there (frpc, the renderers: they
don't link the brand), a program of another brand never is.

--app <X.app> (a Mac app bundle): every program in Contents/MacOS and in
each Contents/Helpers/<Y>.app/Contents/MacOS must carry <id> alone, the
app's own executable (Info.plist CFBundleExecutable) among them, except the
programs named in UNMARKED (they don't link the brand: frpc, k2-export,
k2-deckrender, k2-scenerender), which pass BY NAME when they carry no mark
(and are refused if they carry another brand's). Any other program in the
bundle that carries a mark must carry <id>. So a helper that lost its mark
is refused instead of passing as "unmarked".

So one cargo call that missed K2_BRAND_DIR (a default-brand daemon in a
partner's bundle, a K2-marked Linux build in a K5 release, or the reverse)
stops the release. Like the version check of scripts/lib/check-k5-cli.py,
a mark is matched with its NUL, so `xy` is never read inside `xyz`.

Each refusal names the binary and the mark it found. Exit 0 when the
bundle is one brand, 1 when it is not, 2 for a usage error.
"""
import os
import re
import sys

# An id as crates/k2-brand allows it in the 32-byte mark ([a-z0-9-], up to
# 17 bytes so at least one NUL follows): k5-preview's hyphen too.
MARK = re.compile(rb"K5_BRAND_MARK=([a-z][a-z0-9-]{1,16})\x00")
NAME = re.compile(r"[a-z][a-z0-9-]{1,16}")
# ELF, Mach-O 32/64 (both byte orders), universal (fat) Mach-O.
MAGIC = (b"\x7fELF", b"\xfe\xed\xfa\xce", b"\xce\xfa\xed\xfe", b"\xfe\xed\xfa\xcf", b"\xcf\xfa\xed\xfe",
         b"\xca\xfe\xba\xbe", b"\xbe\xba\xfe\xca")
USAGE = "usage: check-brand-mark.py --brand <id> [--app <X.app>]... [--tree <dir>]... [<binary>...]"
# The app programs that don't link crates/k2-brand, so carry no mark: they
# pass by name (scripts/brand/shipped-bins-linux.txt is the Linux list).
UNMARKED = frozenset({"frpc", "k2-export", "k2-deckrender", "k2-scenerender"})


MARK_LEN = 32  # crates/k2-brand/src/mark.rs MARK_LEN: the whole block


def marks(path):
    """Ids of every whole 32-byte mark block (prefix, id, then ONLY NULs to
    32 bytes), as crates/k2-brand find_mark_in reads them. The prefix
    followed by other text (a string elsewhere in the program's data, such
    as an error message that names the prefix) is not a mark."""
    with open(path, "rb") as f:
        data = f.read()
    found = set()
    for m in MARK.finditer(data):
        end = m.start() + MARK_LEN
        if end <= len(data) and data[m.end() - 1:end].strip(b"\x00") == b"":
            found.add(m.group(1).decode())
    return sorted(found)


def judge(path, found, want):
    """A refusal for one file's marks, or None."""
    shown = ", ".join(f"K5_BRAND_MARK={m}" for m in found)
    if not found:
        return f"{path}: found no brand mark (want K5_BRAND_MARK={want})"
    if len(found) > 1:
        return f"{path}: found {len(found)} brand marks, {shown} (want K5_BRAND_MARK={want} alone)"
    if found[0] != want:
        return f"{path}: found {shown}, a {found[0]} build (want K5_BRAND_MARK={want})"
    return None


def programs(root):
    """Every regular ELF or Mach-O file under root (links not followed)."""
    for dirpath, dirs, files in os.walk(root):
        dirs.sort()
        for n in sorted(files):
            p = os.path.join(dirpath, n)
            if os.path.islink(p) or not os.path.isfile(p):
                continue
            try:
                with open(p, "rb") as f:
                    head = f.read(4)
            except OSError:
                continue
            if head in MAGIC:
                yield p


def check_tree(root, want, bad):
    """Returns the line for a tree that passed, else appends to bad."""
    if not os.path.isdir(root):
        bad.append(f"{root}: not a folder")
        return None
    marked = plain = 0
    for p in programs(root):
        try:
            found = marks(p)
        except OSError as e:
            bad.append(f"{p}: can't read it ({e.strerror})")
            continue
        if not found:
            plain += 1
            continue
        marked += 1
        why = judge(p, found, want)
        if why:
            bad.append(why)
    if marked == 0:
        bad.append(f"{root}: found no marked program (want K5_BRAND_MARK={want} in its programs)")
        return None
    return f"{root}: {marked} marked programs, all {want} ({plain} without a mark)"


def check_app(app, want, bad):
    """--app: the named programs carry <want>; see the module text."""
    import plistlib
    contents = os.path.join(app, "Contents")
    try:
        with open(os.path.join(contents, "Info.plist"), "rb") as f:
            main_exe = plistlib.load(f).get("CFBundleExecutable")
    except (OSError, ValueError) as e:
        bad.append(f"{app}: can't read Contents/Info.plist ({e})")
        return None
    if not main_exe:
        bad.append(f"{app}: Info.plist names no CFBundleExecutable")
        return None
    exe_dirs = [os.path.join(contents, "MacOS")]
    helpers = os.path.join(contents, "Helpers")
    if os.path.isdir(helpers):
        exe_dirs += [os.path.join(helpers, h, "Contents", "MacOS") for h in sorted(os.listdir(helpers)) if h.endswith(".app")]
    named = set()
    for d in exe_dirs:
        for p in programs(d) if os.path.isdir(d) else ():
            if os.path.dirname(p) == d:
                named.add(p)
    main_path = os.path.join(contents, "MacOS", main_exe)
    if main_path not in named:
        bad.append(f"{main_path}: the app's executable ({main_exe}) is missing or not a program")
    marked, by_name = [], []
    for p in sorted(programs(app)):
        try:
            found = marks(p)
        except OSError as e:
            bad.append(f"{p}: can't read it ({e.strerror})")
            continue
        name = os.path.basename(p)
        if p in named and name not in UNMARKED:
            why = judge(p, found, want)
            if why:
                bad.append(why + " (a program the app ships must carry its brand's mark)")
            else:
                marked.append(name)
        elif found:
            why = judge(p, found, want)
            if why:
                bad.append(why)
            elif p in named:
                marked.append(name)
        elif p in named:
            by_name.append(name)
    return (f"{app}: {len(marked)} programs carry {want} ({', '.join(sorted(marked))}); "
            f"unmarked by name: {', '.join(sorted(by_name)) or 'none'}")


def main(argv):
    if len(argv) < 3 or argv[0] != "--brand" or not NAME.fullmatch(argv[1]):
        print(USAGE, file=sys.stderr)
        return 2
    want, rest = argv[1], argv[2:]
    files, trees, apps = [], [], []
    i = 0
    while i < len(rest):
        if rest[i] in ("--tree", "--app"):
            if i + 1 >= len(rest):
                print(USAGE, file=sys.stderr)
                return 2
            (trees if rest[i] == "--tree" else apps).append(rest[i + 1])
            i += 2
            continue
        if rest[i].startswith("--"):
            print(USAGE, file=sys.stderr)
            return 2
        files.append(rest[i])
        i += 1
    if not files and not trees and not apps:
        print(USAGE, file=sys.stderr)
        return 2
    bad, said = [], []
    for path in files:
        try:
            found = marks(path)
        except OSError as e:
            bad.append(f"{path}: can't read it ({e.strerror})")
            continue
        why = judge(path, found, want)
        if why:
            bad.append(why)
    for root in trees:
        line = check_tree(root, want, bad)
        if line:
            said.append(line)
    for app in apps:
        line = check_app(app, want, bad)
        if line:
            said.append(line)
    if bad:
        for b in bad:
            print(f"check-brand-mark: {b}", file=sys.stderr)
        print(f"check-brand-mark: REFUSED: the bundle is not all {want}", file=sys.stderr)
        return 1
    if files:
        print(f"check-brand-mark: {len(files)} binaries, all {want}")
    for line in said:
        print(f"check-brand-mark: {line}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
