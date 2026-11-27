#!/usr/bin/env python3
"""The renderer's brand module for brand k2 at the head, against the base
(scripts/brand/k2-same.sh step 2, `renderer --print`).

    python3 -I scripts/brand/renderer-appended.py <base renderer.ts> <head renderer.ts>

It holds when the head is the base byte for byte, or the base's bytes
followed by NEW exports only: each appended line is an `export const NAME`
line whose name the base does not export, its `/** ... */` doc comment, or
a blank line, and at least one export is appended. A base line changed or
taken out, anything else appended, or an export the base already has, and
it does not hold.

The first line printed is the verdict: `same`, `same (+N lines appended:
NAME, ...)` or `differs`. Each line after it is `appended: <export line>`
(every appended export, as written) or `why: <reason>` (for `differs`).
Exit 0 when it holds, 1 when not, 2 for a usage error.
"""
import re
import sys

ALLOWED = re.compile(r"|/\*\*.*| \*.*|export const [A-Z][A-Z0-9_]*(: [^=]+)? = .+")
EXPORT = re.compile(r"export const ([A-Z][A-Z0-9_]*)\b")


def verdict(base, head):
    """(holds, verdict, detail lines)."""
    if head == base:
        return True, "same", []
    if not head.startswith(base) or (base and not base.endswith(b"\n")):
        return False, "differs", ["why: a line of the base was changed or taken out"]
    try:
        added = head[len(base):].decode("utf-8")
        base_text = base.decode("utf-8")
    except UnicodeDecodeError:
        return False, "differs", ["why: the module is not UTF-8"]
    if not added.endswith("\n"):
        return False, "differs", ["why: the appended text does not end with a newline"]
    lines = added[:-1].split("\n")
    for line in lines:
        if not ALLOWED.fullmatch(line):
            return False, "differs", [f"why: an appended line is not a new export, its doc comment or a blank line: {line!r}"]
    exports = [line for line in lines if line.startswith("export const ")]
    if not exports:
        return False, "differs", ["why: lines were appended but no export"]
    names = [EXPORT.match(line).group(1) for line in exports]
    for name in names:
        if re.search(rf"^export const {name}\b", base_text, re.M):
            return False, "differs", [f"why: {name} is exported by the base already"]
    return True, f"same (+{len(lines)} lines appended: {', '.join(names)})", [f"appended: {e}" for e in exports]


def main(argv):
    if len(argv) != 3:
        print("usage: renderer-appended.py <base renderer.ts> <head renderer.ts>", file=sys.stderr)
        return 2
    with open(argv[1], "rb") as f:
        base = f.read()
    with open(argv[2], "rb") as f:
        head = f.read()
    holds, word, detail = verdict(base, head)
    print(word)
    for line in detail:
        print(line)
    return 0 if holds else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
