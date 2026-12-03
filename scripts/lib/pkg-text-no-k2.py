#!/usr/bin/env python3
"""Another brand's package text never says K2.

Usage: pkg-text-no-k2.py <label> <file>...

Reads each file (a deb's control fields, an rpm's summary and description
as rpm-read.py prints them) and refuses any line where K2 appears as a word
(K2, K2's, K2 Connect, K2-daemon). Lowercase k2 (Provides: k2) is a package
name, not text, and K2 inside a longer word (K2SO) isn't the name.
build-linux-app.sh runs it on a K5 or partner build's deb and rpm;
brand k2's packages are never checked (they are K2). Exit 0 with one line,
1 with one FATAL line per hit, 2 for a usage error or an unreadable file.
"""

import re
import sys

K2_WORD = re.compile(r"(?<![A-Za-z0-9_])K2(?![A-Za-z0-9_])")


def main(argv):
    if len(argv) < 3:
        print("usage: pkg-text-no-k2.py <label> <file>...", file=sys.stderr)
        return 2
    label, hits = argv[1], []
    for path in argv[2:]:
        try:
            with open(path, encoding="utf-8", errors="replace") as f:
                lines = f.read().splitlines()
        except OSError as e:
            print(f"FATAL: {label}: cannot read {path} ({e.strerror})", file=sys.stderr)
            return 2
        hits += [f"{path}:{n}: {line.strip()}" for n, line in enumerate(lines, 1) if K2_WORD.search(line)]
    if hits:
        for h in hits:
            print(f"FATAL: {label} names K2: {h}", file=sys.stderr)
        return 1
    print(f"  {label}: no K2 in {len(argv) - 2} file(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
