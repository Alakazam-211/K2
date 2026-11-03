"""mkpe.py: write a small, valid, unsigned PE for the Authenticode tests.

  mkpe.py <out> x64|x86 [--marker TEXT]... [--version X] [--pv-noise] [--nsis] [--salt TEXT] [--unaligned]
          [--cert-file F]

--marker puts raw text in the file (K2_DAEMON_BUILD markers), --version a
ProductVersion resource string, --nsis the NSIS first header on a 512-byte
boundary (what pe_evidence looks for). --salt changes the bytes, --unaligned ends
the file on an odd length (signers pad before the certificate table). --cert-file adds
a certificate table holding that file's bytes, for hand-made hostile signatures.
"""
import struct
import sys

args = sys.argv[1:]
out, machine = args[0], args[1]
markers, version, nsis, salt, unaligned = [], None, False, "", False
markers_raw = b""
cert_file = None
i = 2
while i < len(args):
    a = args[i]
    if a == "--marker":
        markers.append(args[i + 1]); i += 2
    elif a == "--version":
        version = args[i + 1]; i += 2
    elif a == "--salt":
        salt = args[i + 1]; i += 2
    elif a == "--pv-noise":
        # What a real k2.exe has elsewhere: the key, then bytes that aren't a version.
        markers_raw = "ProductVersion".encode("utf-16-le") + b"\0\0" + "㥌ຢ雦".encode("utf-16-le") + b"\0\0"
        i += 1
    elif a == "--cert-file":
        cert_file = args[i + 1]; i += 2
    elif a == "--nsis":
        nsis = True; i += 1
    elif a == "--unaligned":
        unaligned = True; i += 1
    else:
        sys.exit("mkpe: unknown option %s" % a)

x64 = machine == "x64"
opt_size = 240 if x64 else 224
dos = bytearray(64)
dos[0:2] = b"MZ"
struct.pack_into("<I", dos, 0x3C, 64)
coff = b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664 if x64 else 0x14C, 1, 0, 0, 0, opt_size, 0x0022 if x64 else 0x0102)
opt = bytearray(opt_size)
struct.pack_into("<H", opt, 0, 0x20B if x64 else 0x10B)
struct.pack_into("<I", opt, 16, 0x1000)
struct.pack_into("<I", opt, 20, 0x1000)
if x64:
    struct.pack_into("<Q", opt, 24, 0x140000000)
else:
    struct.pack_into("<I", opt, 24, 0x1000)
    struct.pack_into("<I", opt, 28, 0x400000)
struct.pack_into("<II", opt, 32, 0x1000, 0x200)
struct.pack_into("<HH", opt, 48, 6, 0)
struct.pack_into("<II", opt, 56, 0x3000, 0x200)
struct.pack_into("<H", opt, 68, 3)
struct.pack_into("<I", opt, 108 if x64 else 92, 16)
sect = bytearray(40)
sect[0:5] = b".text"
struct.pack_into("<IIII", sect, 8, 0x1000, 0x1000, 0x400, 0x200)
struct.pack_into("<I", sect, 36, 0x60000020)
head = bytes(dos) + coff + bytes(opt) + bytes(sect)
body = bytearray(b"\xc3" + b"\0" * 0x3FF)
blob = markers_raw
for m in markers:
    blob += b"\0" + m.encode() + b"\0"
if version is not None:
    blob += b"\0\0" + "ProductVersion".encode("utf-16-le") + b"\0\0" + version.encode("utf-16-le") + b"\0\0"
if salt:
    blob += b"\0" + salt.encode() + b"\0"
assert len(blob) < 0x300
body[0x10:0x10 + len(blob)] = blob
data = head + b"\0" * (0x200 - len(head)) + bytes(body)
if nsis:
    data += b"\0\0\0\0" + b"\xef\xbe\xad\xdeNullsoftInst" + b"\0" * (0x200 - 20)
if unaligned:
    data += b"\x01\x02\x03"
if cert_file:
    blob = open(cert_file, "rb").read()
    length = 8 + len(blob)
    table = struct.pack("<IHH", length, 0x200, 2) + blob
    table += b"\0" * (-len(table) % 8)
    sec = 64 + 24 + (112 if x64 else 96) + 4 * 8
    data = bytearray(data)
    struct.pack_into("<II", data, sec, len(data), len(table))
    data = bytes(data) + table
open(out, "wb").write(data)
