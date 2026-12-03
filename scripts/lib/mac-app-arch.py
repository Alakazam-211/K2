#!/usr/bin/env python3
"""Every program in a Mac app is built for the app's one arch.

Usage: mac-app-arch.py <app> <x86_64|arm64>

0.47.0 ships two Mac apps (Rosson 12-03: a separate Intel build, never a
universal app): the Apple silicon app and the Intel app. This reads every
regular file in <app> (symlinks are not followed) and, for each Mach-O
(executables, libraries, nested helper apps), requires a thin 64-bit file of
<arch>, with that CPU's one subtype (arm64, never arm64e; x86_64, never
x86_64h). A universal (fat) file is refused (every 0xCAFEBABE/0xCAFEBABF
file, whatever its slice count), with one exception in the arm64 app:
Contents/MacOS/k5-cli, the k5 command's program, universal (exactly arm64 +
x86_64) as it has shipped since 0.46.15. The Intel app has no exception. A
big-endian Mach-O (0xFEEDFACF / 0xFEEDFACE) is refused. An unreadable
directory or file refuses (one FATAL line).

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
MH_CIGAM = (b"\xfe\xed\xfa\xcf", b"\xfe\xed\xfa\xce")  # big-endian 64 / 32
FAT_MAGIC = b"\xca\xfe\xba\xbe"
FAT_MAGIC_64 = b"\xca\xfe\xba\xbf"
CPU = {"x86_64": 0x01000007, "arm64": 0x0100000C}
NAMES = {v: k for k, v in CPU.items()}
# The one subtype each CPU may carry: arm64 ALL (not arm64e) and x86_64 ALL
# (not x86_64h, Haswell and later only, which an older Intel Mac can't run).
# The top byte holds capability bits (LIB64 on x86_64 executables): masked.
SUBTYPE = {0x0100000C: 0, 0x01000007: 3}
SUBTYPE_MASK = 0x00FFFFFF
# The one universal file the Apple silicon app may carry, with exactly these
# two slices (cputype, subtype). A code constant, never a setting.
ARM64_UNIVERSAL_OK = {"Contents/MacOS/k5-cli"}
ARM64_UNIVERSAL_SLICES = [(0x01000007, 3), (0x0100000C, 0)]


def name(cpu, sub):
    n = NAMES.get(cpu, hex(cpu))
    if cpu in SUBTYPE and sub & SUBTYPE_MASK != SUBTYPE[cpu]:
        n += f" subtype {sub & SUBTYPE_MASK}"
    return n


def kind(head):
    """('thin', (cputype, subtype)) | ('fat', magic, n, [(cputype, subtype)])
    | ('32',) | ('big',) | ('short',) | None (not Mach-O). Every 0xCAFEBABE /
    0xCAFEBABF file is a universal file, whatever its slice count: no app of
    ours ships a Java class file (which shares the magic)."""
    if head[:4] in MH_CIGAM:
        return ("big",)
    if head[:4] == MH_MAGIC_64:
        if len(head) < 12:
            return ("short",)
        return ("thin", struct.unpack("<II", head[4:12]))
    if head[:4] == MH_MAGIC_32:
        return ("32",)
    if head[:4] in (FAT_MAGIC, FAT_MAGIC_64):
        (n,) = struct.unpack(">I", head[4:8]) if len(head) >= 8 else (0,)
        step = 20 if head[:4] == FAT_MAGIC else 32
        slices = [struct.unpack(">II", head[8 + step * i:16 + step * i]) for i in range(min(n, 8))
                  if len(head) >= 16 + step * i]
        return ("fat", head[:4], n, slices)
    return None


class Unreadable(Exception):
    pass


def problems(app, arch):
    want = CPU[arch]
    out, seen = [], 0

    def unreadable(e):
        raise Unreadable(f"cannot read {e.filename} ({e.strerror})")

    for root, dirs, files in os.walk(app, onerror=unreadable):
        for f in files:
            path = os.path.join(root, f)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            try:
                with open(path, "rb") as fh:
                    head = fh.read(8 + 32 * 8)
            except OSError as e:
                raise Unreadable(f"cannot read {os.path.relpath(path, app)} ({e.strerror})")
            k = kind(head)
            if k is None:
                continue
            seen += 1
            rel = os.path.relpath(path, app)
            if k[0] == "thin":
                cpu, sub = k[1]
                if cpu != want or sub & SUBTYPE_MASK != SUBTYPE[want]:
                    out.append(f"{rel}: a {name(cpu, sub)} Mach-O in the {arch} app")
            elif k[0] == "short":
                out.append(f"{rel}: a truncated Mach-O")
            elif k[0] == "32":
                out.append(f"{rel}: a 32-bit Mach-O")
            elif k[0] == "big":
                out.append(f"{rel}: a big-endian Mach-O")
            else:
                _, magic, n, slices = k
                if (arch == "arm64" and rel in ARM64_UNIVERSAL_OK and magic == FAT_MAGIC and n == 2
                        and sorted((c, s & SUBTYPE_MASK) for c, s in slices) == ARM64_UNIVERSAL_SLICES):
                    continue
                shown = ", ".join(name(c, s) for c, s in slices) if 0 < n <= 8 else f"{n} slices"
                out.append(f"{rel}: a universal file ({shown}); the {arch} app carries thin {arch} files only")
    return out, seen


def main(argv):
    if len(argv) != 3 or argv[2] not in CPU or not os.path.isdir(argv[1]):
        print("usage: mac-app-arch.py <app> <x86_64|arm64>", file=sys.stderr)
        return 2
    try:
        found, seen = problems(argv[1], argv[2])
    except Unreadable as e:
        print(f"FATAL: {argv[1]}: {e}", file=sys.stderr)
        return 1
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
