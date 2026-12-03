#!/usr/bin/env python3
"""Every program in a Mac app is built for the app's one arch.

Usage: mac-app-arch.py <app> <x86_64|arm64>

0.47.0 ships two Mac apps (Rosson 12-03: a separate Intel build, never a
universal app): the Apple silicon app and the Intel app. This reads every
regular file in <app> (symlinks are not followed) and, for each Mach-O
(executables, libraries, nested helper apps), requires a thin 64-bit file of
<arch>. A universal (fat) file is refused, with one exception in the arm64
app: Contents/MacOS/k5-cli, the k5 command's program, universal (arm64 +
x86_64) as it has shipped since 0.46.15. The Intel app has no exception.

scripts/k2sign/k2sign.py runs the same rule on the update bundle it signs
(mach_o_arch_problems there; tests/packaging/mac-app-arch.sh holds the two
equal). Read only, never run. Exit 0 with one summary line, or 1 with one
line per problem.
"""

import os
import struct
import sys

MH_MAGIC_64 = b"\xcf\xfa\xed\xfe"
MH_MAGIC_32 = b"\xce\xfa\xed\xfe"
FAT_MAGIC = b"\xca\xfe\xba\xbe"
FAT_MAGIC_64 = b"\xca\xfe\xba\xbf"
CPU = {"x86_64": 0x01000007, "arm64": 0x0100000C}
NAMES = {v: k for k, v in CPU.items()}
# The one universal file the Apple silicon app may carry.
ARM64_UNIVERSAL_OK = {"Contents/MacOS/k5-cli"}


def kind(head):
    """('thin', cputype) | ('fat', [cputypes]) | ('32', None) | None (not Mach-O)."""
    if head[:4] == MH_MAGIC_64 and len(head) >= 8:
        return ("thin", struct.unpack("<I", head[4:8])[0])
    if head[:4] == MH_MAGIC_32:
        return ("32", None)
    if head[:4] in (FAT_MAGIC, FAT_MAGIC_64) and len(head) >= 8:
        (n,) = struct.unpack(">I", head[4:8])
        # A Java class file shares 0xCAFEBABE; its next word (the class
        # version) is far above any real slice count.
        if 0 < n <= 8:
            step = 20 if head[:4] == FAT_MAGIC else 32
            types = []
            for i in range(n):
                at = 8 + step * i
                if len(head) < at + 4:
                    return ("fat", None)
                types.append(struct.unpack(">I", head[at:at + 4])[0])
            return ("fat", types)
    return None


def problems(app, arch):
    want = CPU[arch]
    out, seen = [], 0
    for root, dirs, files in os.walk(app):
        for f in files:
            path = os.path.join(root, f)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            with open(path, "rb") as fh:
                head = fh.read(8 + 32 * 8)
            k = kind(head)
            if k is None:
                continue
            seen += 1
            rel = os.path.relpath(path, app)
            if k[0] == "thin":
                if k[1] != want:
                    out.append(f"{rel}: a {NAMES.get(k[1], hex(k[1]))} Mach-O in the {arch} app")
            elif k[0] == "32":
                out.append(f"{rel}: a 32-bit Mach-O")
            else:
                types = sorted(k[1] or [])
                if arch == "arm64" and rel in ARM64_UNIVERSAL_OK and types == sorted(CPU.values()):
                    continue
                shown = ", ".join(NAMES.get(t, hex(t)) for t in types) or "unreadable"
                out.append(f"{rel}: a universal file ({shown}); the {arch} app carries thin {arch} files only")
    return out, seen


def main(argv):
    if len(argv) != 3 or argv[2] not in CPU or not os.path.isdir(argv[1]):
        print("usage: mac-app-arch.py <app> <x86_64|arm64>", file=sys.stderr)
        return 2
    found, seen = problems(argv[1], argv[2])
    if seen == 0:
        found.append("no Mach-O at all")
    if found:
        for p in found:
            print(f"FATAL: {argv[1]}: {p}", file=sys.stderr)
        return 1
    print(f"  {os.path.basename(argv[1].rstrip('/'))}: {seen} Mach-O file(s), every one {argv[2]}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
