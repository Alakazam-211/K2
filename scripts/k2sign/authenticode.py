"""authenticode.py: read and check the Authenticode signature of a Windows PE file.

Standard library plus one tool, the OpenSSL or LibreSSL `openssl` named with
--openssl (default /usr/bin/openssl). The release signer runs it as _k2sign, so it
must not need anything a normal user can change: that's why this isn't
osslsigncode, whose macOS build links Homebrew's OpenSSL. The release Mac's gate
(scripts/lib/windows-authenticode-gate.sh) runs the same file.

  authenticode.py facts <file> [--roots <pem>] [--openssl <path>] [--tmp <dir>]
      One JSON object on stdout, exit 0, for any readable PE:
        machine        "x64" or "x86"
        signed         whether the file has a signature
        problems       why the signature can't be trusted; empty means it holds:
                       the PE hash, the signed attributes, the signature, and, with
                       --roots, the chains to those roots
        subject_o      the signing certificate's Organization, exact, unescaped
        subject_cn     its Common Name
        issuer_cn      its issuer's Common Name
        code_signing   the certificate allows code signing
        timestamp      null, or {"time": <epoch>, "tsa_cn": ...}: an RFC 3161
                       countersignature whose imprint and signature checked out
      Exit 2 on bad usage, 3 when the file is not a PE.

  authenticode.py header <file>
      {"machine": ..., "signed": ...} from the PE headers alone. No DER is parsed and
      nothing is run, so a hostile file gets no further than this. Exit 3 when the file
      is not a PE.

  authenticode.py same-but-signature <input> <signed>
      Exit 0 when <signed> is <input> plus a signature: the same bytes apart from
      the checksum, the security directory entry, padding up to 8 bytes, and the
      certificate table. Exit 1 otherwise, saying why.

Python 3.9 (the Command Line Tools'). No secrets pass through here.
"""

import base64
import calendar
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time

OID_SIGNED_DATA = "1.2.840.113549.1.7.2"
OID_SPC_INDIRECT = "1.3.6.1.4.1.311.2.1.4"
OID_MESSAGE_DIGEST = "1.2.840.113549.1.9.4"
OID_RFC3161_ATTR = "1.3.6.1.4.1.311.3.3.1"
OID_TST_INFO = "1.2.840.113549.1.9.16.1.4"
OID_NESTED_SIG = "1.3.6.1.4.1.311.2.4.1"
OID_O = "2.5.4.10"
OID_CN = "2.5.4.3"
OID_EKU = "2.5.29.37"
OID_CODE_SIGNING = "1.3.6.1.5.5.7.3.3"
OID_RSASSA_PSS = "1.2.840.113549.1.1.10"
DIGESTS = {
    "2.16.840.1.101.3.4.2.1": "sha256",
    "2.16.840.1.101.3.4.2.2": "sha384",
    "2.16.840.1.101.3.4.2.3": "sha512",
}
# The weak ones get a name in the message, never a pass.
WEAK_DIGESTS = {"1.3.14.3.2.26": "sha1", "1.2.840.113549.2.5": "md5"}
MACHINES = {0x014C: "x86", 0x8664: "x64"}
# Limits on what a file can make this reader do. A real signature, chain and timestamp
# come to about 30 KB; a real OID to about 12 bytes.
MAX_CERT_TABLE = 1 << 20
MAX_OID_BYTES = 64
OPENSSL_TIMEOUT = 60


class Bad(Exception):
    """The signature, or the file, doesn't hold up. The text says why."""


class NotPE(Exception):
    pass


# ── DER ────────────────────────────────────────────────────────────────────

class Der:
    """One TLV. .raw is all of it, .value its content."""

    def __init__(self, buf, off, end):
        if off + 2 > end:
            raise Bad("truncated DER")
        self.tag = buf[off]
        if self.tag & 0x1F == 0x1F:
            raise Bad("multi-byte DER tag")
        n = buf[off + 1]
        p = off + 2
        if n & 0x80:
            k = n & 0x7F
            if k == 0 or k > 4 or p + k > end:
                raise Bad("bad DER length")
            n = int.from_bytes(buf[p:p + k], "big")
            p += k
        if p + n > end:
            raise Bad("DER runs past its parent")
        self.raw = buf[off:p + n]
        self.value = buf[p:p + n]
        self.next = p + n

    def kids(self):
        if not self.tag & 0x20:
            raise Bad("expected a constructed DER value (tag 0x%02x)" % self.tag)
        out, p = [], 0
        while p < len(self.value):
            d = Der(self.value, p, len(self.value))
            out.append(d)
            p = d.next
        return out


def der(b, padding=0):
    """One DER value that is all of <b>, apart from up to <padding> zero bytes after it."""
    d = Der(b, 0, len(b))
    rest = b[d.next:]
    if len(rest) > padding or rest.strip(b"\0"):
        raise Bad("%d unexpected bytes after the signature data" % len(rest))
    return d


def oid_str(d):
    if d.tag != 0x06 or not d.value:
        raise Bad("expected an OID")
    if len(d.value) > MAX_OID_BYTES:
        raise Bad("an OID of %d bytes" % len(d.value))
    v = d.value
    first = v[0]
    parts = [min(first // 40, 2), first - 40 * min(first // 40, 2)]
    n = 0
    for c in v[1:]:
        n = (n << 7) | (c & 0x7F)
        if not c & 0x80:
            parts.append(n)
            n = 0
    return ".".join(str(x) for x in parts)


def der_text(d):
    if d.tag == 0x1E:  # BMPString
        return d.value.decode("utf-16-be", "replace")
    if d.tag == 0x14:  # T61: treat as latin-1, as most readers do
        return d.value.decode("latin-1")
    return d.value.decode("utf-8", "replace")


def tagged(kids, tag):
    for k in kids:
        if k.tag == tag:
            return k
    return None


# ── PE ─────────────────────────────────────────────────────────────────────

class Pe:
    def __init__(self, path):
        self.path = path
        self.size = os.path.getsize(path)
        with open(path, "rb") as f:
            head = f.read(4096)
            if len(head) < 64 or head[:2] != b"MZ":
                raise NotPE("not a Windows executable (no MZ)")
            pe = struct.unpack_from("<I", head, 0x3C)[0]
            f.seek(pe)
            coff = f.read(24 + 2)
            if len(coff) < 26 or coff[:4] != b"PE\0\0":
                raise NotPE("not a Windows executable (no PE header)")
            m = struct.unpack_from("<H", coff, 4)[0]
            if m not in MACHINES:
                raise NotPE("a PE for machine 0x%04x" % m)
            self.machine = MACHINES[m]
            magic = struct.unpack_from("<H", coff, 24)[0]
            opt = pe + 24
            if magic == 0x10B:
                dirs = opt + 96
            elif magic == 0x20B:
                dirs = opt + 112
            else:
                raise NotPE("unknown optional header 0x%04x" % magic)
            self.checksum_off = opt + 64
            self.secdir_off = dirs + 4 * 8
            f.seek(self.secdir_off)
            sd = f.read(8)
            if len(sd) < 8:
                raise NotPE("truncated PE headers")
            self.cert_off, self.cert_size = struct.unpack("<II", sd)

    def signed(self):
        return self.cert_off != 0 and self.cert_size != 0

    def certificate(self):
        """The one PKCS#7 blob of the certificate table. Windows requires the
        table to end the file, and we refuse anything fancier."""
        end = self.cert_off + self.cert_size
        if self.cert_off < self.secdir_off + 8 or end > self.size:
            raise Bad("the security directory points outside the file")
        if end != self.size:
            raise Bad("data follows the certificate table")
        if self.cert_size > MAX_CERT_TABLE:
            raise Bad("the certificate table is %d bytes, over the %d limit" % (self.cert_size, MAX_CERT_TABLE))
        with open(self.path, "rb") as f:
            f.seek(self.cert_off)
            t = f.read(self.cert_size)
        if len(t) < 8:
            raise Bad("certificate table too short")
        length, rev, ctype = struct.unpack_from("<IHH", t, 0)
        if ctype != 2 or rev != 0x200:
            raise Bad("not a PKCS#7 Authenticode certificate (type %d, revision 0x%x)" % (ctype, rev))
        if length < 8 or length > len(t):
            raise Bad("bad certificate entry length")
        padded = (length + 7) & ~7
        if padded != len(t) and length != len(t):
            raise Bad("more than one entry in the certificate table")
        if t[length:].strip(b"\0"):
            raise Bad("non-zero bytes in the certificate table's padding")
        return t[8:length]

    def digest(self, name):
        """The Authenticode hash: the file minus checksum, security directory
        entry and certificate table."""
        h = hashlib.new(name)
        stop = self.cert_off if self.signed() else self.size
        with open(self.path, "rb") as f:
            def take(a, b):
                f.seek(a)
                left = b - a
                while left > 0:
                    c = f.read(min(left, 1 << 20))
                    if not c:
                        raise Bad("short read")
                    h.update(c)
                    left -= len(c)
            take(0, self.checksum_off)
            take(self.checksum_off + 4, self.secdir_off)
            take(self.secdir_off + 8, stop)
        return h.digest()


# ── certificates ───────────────────────────────────────────────────────────

class Cert:
    def __init__(self, d):
        self.raw = d.raw
        tbs = d.kids()[0].kids()
        i = 0
        if tbs[0].tag == 0xA0:
            i = 1
        self.serial = tbs[i].raw
        self.issuer_raw = tbs[i + 2].raw
        self.issuer = name_fields(tbs[i + 2])
        self.subject_raw = tbs[i + 4].raw
        self.subject = name_fields(tbs[i + 4])
        self.eku = []
        ext = tagged(tbs[i + 6:], 0xA3)
        if ext is not None:
            for e in ext.kids()[0].kids():
                kids = e.kids()
                if oid_str(kids[0]) == OID_EKU:
                    self.eku = [oid_str(x) for x in der(kids[-1].value).kids()]


def name_fields(name):
    out = []
    for rdn in name.kids():
        for atv in rdn.kids():
            k = atv.kids()
            out.append((oid_str(k[0]), der_text(k[1])))
    return out


def field(fields, oid):
    return [v for o, v in fields if o == oid]


def pem_of(raw):
    b = base64.b64encode(raw).decode()
    return "-----BEGIN CERTIFICATE-----\n%s\n-----END CERTIFICATE-----\n" % "\n".join(b[i:i + 64] for i in range(0, len(b), 64))


# ── PKCS#7 SignedData ──────────────────────────────────────────────────────

class SignedData:
    def __init__(self, blob):
        # Some signers count their padding in the entry's length.
        ci = der(blob, padding=7).kids()
        if oid_str(ci[0]) != OID_SIGNED_DATA or ci[1].tag != 0xA0:
            raise Bad("not PKCS#7 SignedData")
        kids = ci[1].kids()[0].kids()
        # version, digestAlgorithms, encapContentInfo, [0] certs, [1] crls, signerInfos
        self.encap = kids[2].kids()
        self.econtent_type = oid_str(self.encap[0])
        self.econtent = self.encap[1].kids()[0] if len(self.encap) > 1 else None
        self.certs = []
        certs = tagged(kids[3:], 0xA0)
        if certs is not None:
            for c in certs.kids():
                if c.tag == 0x30:
                    self.certs.append(Cert(c))
        signers = kids[-1]
        if signers.tag != 0x31:
            raise Bad("no signerInfos")
        si = signers.kids()
        if len(si) != 1:
            raise Bad("expected exactly one signer, found %d" % len(si))
        self.signer = SignerInfo(si[0], self.certs)


class SignerInfo:
    def __init__(self, d, certs):
        k = d.kids()
        sid = k[1]
        self.cert = None
        if sid.tag == 0x30:
            ias = sid.kids()
            for c in certs:
                if c.issuer_raw == ias[0].raw and c.serial == ias[1].raw:
                    self.cert = c
        if self.cert is None:
            raise Bad("the signing certificate is not in the signature")
        self.digest_oid = oid_str(k[2].kids()[0])
        i = 3
        self.signed_attrs = None
        if k[i].tag == 0xA0:
            self.signed_attrs = k[i]
            i += 1
        self.sig_alg = oid_str(k[i].kids()[0])
        self.signature = k[i + 1].value
        self.unsigned = {}
        if len(k) > i + 2 and k[i + 2].tag == 0xA1:
            for a in k[i + 2].kids():
                ak = a.kids()
                self.unsigned[oid_str(ak[0])] = ak[1]

    def digest_name(self):
        if self.digest_oid in WEAK_DIGESTS:
            raise Bad("the signature uses %s" % WEAK_DIGESTS[self.digest_oid])
        if self.digest_oid not in DIGESTS:
            raise Bad("unknown digest %s" % self.digest_oid)
        return DIGESTS[self.digest_oid]

    def message_digest(self):
        if self.signed_attrs is None:
            raise Bad("the signature has no signed attributes")
        found = []
        for a in self.signed_attrs.kids():
            ak = a.kids()
            if oid_str(ak[0]) == OID_MESSAGE_DIGEST:
                found.append(ak[1].kids()[0].value)
        if len(found) != 1:
            raise Bad("expected one messageDigest attribute, found %d" % len(found))
        return found[0]

    def signed_bytes(self):
        """The signed attributes as signed: a SET, not their [0] IMPLICIT tag."""
        return b"\x31" + self.signed_attrs.raw[1:]


# ── openssl ────────────────────────────────────────────────────────────────

class Tool:
    def __init__(self, openssl, tmp):
        self.openssl = openssl
        self.tmp = tmp
        self.n = 0

    def path(self, name):
        self.n += 1
        return os.path.join(self.tmp, "%d-%s" % (self.n, name))

    def write(self, name, data):
        p = self.path(name)
        fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(data if isinstance(data, bytes) else data.encode())
        return p

    def run(self, *args):
        try:
            p = subprocess.run([self.openssl] + list(args), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               env={"PATH": "/usr/bin:/bin", "LANG": "C"}, cwd="/", timeout=OPENSSL_TIMEOUT)
        except subprocess.TimeoutExpired:
            raise Bad("openssl %s took longer than %d s" % (args[0], OPENSSL_TIMEOUT))
        return p.returncode, p.stdout, p.stderr

    def check_signature(self, cert, signer, data, what):
        pem = self.write("cert.pem", pem_of(cert.raw))
        rc, out, err = self.run("x509", "-in", pem, "-noout", "-pubkey")
        if rc != 0:
            raise Bad("%s: can't read the certificate's public key" % what)
        pub = self.write("pub.pem", out)
        sig = self.write("sig", signer.signature)
        dat = self.write("data", data)
        args = ["dgst", "-" + signer.digest_name(), "-verify", pub, "-signature", sig]
        if signer.sig_alg == OID_RSASSA_PSS:
            args += ["-sigopt", "rsa_padding_mode:pss", "-sigopt", "rsa_pss_saltlen:-1"]
        rc, out, err = self.run(*(args + [dat]))
        if rc != 0 or out.strip() != b"Verified OK":
            raise Bad("%s: the signature does not verify" % what)

    def check_chain(self, leaf, certs, roots, attime, what):
        rootsf = roots
        leaff = self.write("leaf.pem", pem_of(leaf.raw))
        others = [c for c in certs if c.raw != leaf.raw]
        args = ["verify", "-CAfile", rootsf]
        if others:
            args += ["-untrusted", self.write("chain.pem", "".join(pem_of(c.raw) for c in others))]
        if attime:
            args += ["-attime", str(attime)]
        rc, out, err = self.run(*(args + [leaff]))
        if rc != 0 or not out.strip().endswith(b": OK"):
            msg = (out + err).decode(errors="replace").strip().replace(leaff, "the certificate").splitlines()
            raise Bad("%s: the certificate does not chain to the pinned roots (%s)" % (what, msg[-1] if msg else "openssl failed"))


# ── the timestamp ──────────────────────────────────────────────────────────

def gen_time(s):
    m = re.match(r"^(\d{14})(\.\d+)?Z$", s)
    if not m:
        raise Bad("bad timestamp time %r" % s)
    return calendar.timegm(time.strptime(m.group(1), "%Y%m%d%H%M%S"))


def check_timestamp(signer, tool, roots):
    attr = signer.unsigned.get(OID_RFC3161_ATTR)
    if attr is None:
        return None
    token = SignedData(attr.kids()[0].raw)
    if token.econtent_type != OID_TST_INFO or token.econtent is None:
        raise Bad("the timestamp is not an RFC 3161 token")
    tst = token.econtent.value
    want = hashlib.new(token.signer.digest_name(), tst).digest()
    if token.signer.message_digest() != want:
        raise Bad("the timestamp's message digest does not match its contents")
    tool.check_signature(token.signer.cert, token.signer, token.signer.signed_bytes(), "timestamp")
    info = der(tst).kids()
    imprint = info[2].kids()
    oid = oid_str(imprint[0].kids()[0])
    if oid in WEAK_DIGESTS or oid not in DIGESTS:
        raise Bad("the timestamp's imprint uses digest %s" % WEAK_DIGESTS.get(oid, oid))
    if hashlib.new(DIGESTS[oid], signer.signature).digest() != imprint[1].value:
        raise Bad("the timestamp is for a different signature")
    t = None
    for k in info[3:]:
        if k.tag == 0x18:
            t = gen_time(k.value.decode())
    if t is None:
        raise Bad("the timestamp has no time")
    if roots:
        tool.check_chain(token.signer.cert, token.certs, roots, t, "timestamp")
    cn = field(token.signer.cert.subject, OID_CN)
    return {"time": t, "tsa_cn": cn[0] if cn else None}


# ── commands ───────────────────────────────────────────────────────────────

def facts(path, roots, openssl, tmp):
    pe = Pe(path)
    out = {"machine": pe.machine, "signed": pe.signed(), "problems": [], "subject_o": None, "subject_cn": None,
           "issuer_cn": None, "code_signing": False, "timestamp": None}
    if not pe.signed():
        return out
    tool = Tool(openssl, tmp)
    try:
        sd = SignedData(pe.certificate())
        s = sd.signer
        c = s.cert
        os_ = field(c.subject, OID_O)
        if len(os_) != 1:
            raise Bad("the signing certificate has %d Organization values" % len(os_))
        out["subject_o"] = os_[0]
        cn = field(c.subject, OID_CN)
        out["subject_cn"] = cn[0] if cn else None
        icn = field(c.issuer, OID_CN)
        out["issuer_cn"] = icn[0] if icn else None
        out["code_signing"] = OID_CODE_SIGNING in c.eku
        if OID_NESTED_SIG in s.unsigned:
            raise Bad("the file carries a nested second signature")
        if sd.econtent_type != OID_SPC_INDIRECT or sd.econtent is None:
            raise Bad("the signature is not over an Authenticode indirect-data block")
        # What is hashed is the block's contents, without its own tag and length.
        name = s.digest_name()
        if hashlib.new(name, sd.econtent.value).digest() != s.message_digest():
            raise Bad("the signature's message digest does not match its indirect-data block")
        spc = sd.econtent.kids()
        info = spc[1].kids()
        oid = oid_str(info[0].kids()[0])
        if oid in WEAK_DIGESTS or oid not in DIGESTS:
            raise Bad("the PE hash uses digest %s" % WEAK_DIGESTS.get(oid, oid))
        if pe.digest(DIGESTS[oid]) != info[1].value:
            raise Bad("the file's bytes do not match the signature (hash mismatch)")
        tool.check_signature(c, s, s.signed_bytes(), "file")
        ts = check_timestamp(s, tool, roots)
        out["timestamp"] = ts
        if roots:
            tool.check_chain(c, sd.certs, roots, ts["time"] if ts else None, "file")
    except (Bad, IndexError, ValueError, struct.error, UnicodeError, OSError) as e:
        out["problems"].append(str(e) or type(e).__name__)
    return out


def header(path):
    pe = Pe(path)
    return {"machine": pe.machine, "signed": pe.signed()}


def same_but_signature(inp, signed):
    a, b = Pe(inp), Pe(signed)
    if a.signed():
        raise Bad("the input already has a signature")
    if not b.signed():
        raise Bad("the output has no signature")
    if a.size > b.cert_off or b.cert_off - a.size > 7:
        raise Bad("the output's body is %d bytes, the input is %d" % (b.cert_off, a.size))
    with open(inp, "rb") as f:
        ai = f.read()
    with open(signed, "rb") as f:
        bi = f.read(b.cert_off)
    if bi[a.size:] != b"\0" * (b.cert_off - a.size):
        raise Bad("the output adds more than zero padding before the signature")
    bi = bi[:a.size]
    for off, n in ((a.checksum_off, 4), (a.secdir_off, 8)):
        ai = ai[:off] + b"\0" * n + ai[off + n:]
        bi = bi[:off] + b"\0" * n + bi[off + n:]
    if ai != bi:
        raise Bad("removing the signature does not give back the input")


def main(argv):
    if len(argv) >= 2 and argv[1] == "facts":
        args = argv[2:]
        opts = {"--roots": None, "--openssl": "/usr/bin/openssl", "--tmp": None}
        files = []
        i = 0
        while i < len(args):
            if args[i] in opts:
                if i + 1 >= len(args):
                    print("usage: %s needs a value" % args[i], file=sys.stderr)
                    return 2
                opts[args[i]] = args[i + 1]
                i += 2
            else:
                files.append(args[i])
                i += 1
        if len(files) != 1:
            print("usage: authenticode.py facts <file> [--roots <pem>] [--openssl <path>] [--tmp <dir>]", file=sys.stderr)
            return 2
        tmp = tempfile.mkdtemp(prefix="authenticode.", dir=opts["--tmp"])
        try:
            print(json.dumps(facts(files[0], opts["--roots"], opts["--openssl"], tmp), sort_keys=True))
        except NotPE as e:
            print("%s: %s" % (os.path.basename(files[0]), e), file=sys.stderr)
            return 3
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        return 0
    if len(argv) == 3 and argv[1] == "header":
        try:
            print(json.dumps(header(argv[2]), sort_keys=True))
        except NotPE as e:
            print("%s: %s" % (os.path.basename(argv[2]), e), file=sys.stderr)
            return 3
        return 0
    if len(argv) == 4 and argv[1] == "same-but-signature":
        try:
            same_but_signature(argv[2], argv[3])
        except (Bad, NotPE) as e:
            print(str(e), file=sys.stderr)
            return 1
        return 0
    print("usage: authenticode.py facts <file> [--roots <pem>] [--openssl <path>] [--tmp <dir>]\n"
          "       authenticode.py header <file>\n"
          "       authenticode.py same-but-signature <input> <signed>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
