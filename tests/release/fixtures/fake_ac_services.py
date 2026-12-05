"""fake_ac_services.py: Entra's token endpoint and a timestamp server, on 127.0.0.1.

  fake_ac_services.py <dir> <tenant> <client> <file holding the token>

<dir> holds tsa.pem, tsa.key, chain.pem and receives port, requests.log; azure.crt
and any azure-<name>.crt in it are the app registration's certificate credentials
(one per release Mac, as Entra holds several): an assertion must name one of them by
its x5t#S256 and verify against that one.

POST /<tenant>/oauth2/v2.0/token checks the request the way Entra does: grant type,
scope, client id and, with an assertion, its header, claims and PS256 signature. It
answers {"access_token": <token>}, or a 400 with error_description saying what's
wrong. Set <dir>/secret to accept a client secret instead.
POST /tsa answers an RFC 3161 request. The token is built here, because LibreSSL's
`openssl ts -reply` can only sign with SHA-1, which the signer rightly refuses.
"""
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs

D, TENANT, CLIENT = sys.argv[1:4]
TOKEN = open(sys.argv[4]).read().strip()
OPENSSL = "/usr/bin/openssl"
SCOPE = "https://codesigning.azure.net/.default"
ASSERTION_TYPE = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"


def unb64(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


class Wrong(Exception):
    pass


def check_token_request(path, form, port):
    if path != "/%s/oauth2/v2.0/token" % TENANT:
        raise Wrong("wrong tenant path %s" % path)
    one = lambda k: (form.get(k) or [""])[0]
    if one("grant_type") != "client_credentials":
        raise Wrong("grant_type is %r" % one("grant_type"))
    if one("scope") != SCOPE:
        raise Wrong("scope is %r" % one("scope"))
    if one("client_id") != CLIENT:
        raise Wrong("client_id is %r" % one("client_id"))
    if one("client_secret"):
        want = open(os.path.join(D, "secret")).read().strip() if os.path.exists(os.path.join(D, "secret")) else ""
        if not want or one("client_secret") != want:
            raise Wrong("AADSTS7000215: invalid client secret")
        return
    if one("client_assertion_type") != ASSERTION_TYPE:
        raise Wrong("client_assertion_type is %r" % one("client_assertion_type"))
    parts = one("client_assertion").split(".")
    if len(parts) != 3:
        raise Wrong("the assertion is not a JWT")
    head, claims = json.loads(unb64(parts[0])), json.loads(unb64(parts[1]))
    if head.get("alg") != "PS256" or head.get("typ") != "JWT":
        raise Wrong("assertion header %r" % head)
    uploaded = {}
    for n in sorted(os.listdir(D)):
        if n == "azure.crt" or (n.startswith("azure-") and n.endswith(".crt")):
            pem = open(os.path.join(D, n)).read()
            der = base64.b64decode("".join(re.search(r"-----BEGIN CERTIFICATE-----(.*?)-----END", pem, re.S).group(1).split()))
            uploaded[base64.urlsafe_b64encode(hashlib.sha256(der).digest()).decode().rstrip("=")] = os.path.join(D, n)
    crt = uploaded.get(head.get("x5t#S256"))
    if crt is None:
        raise Wrong("x5t#S256 %r is not one of the uploaded certificates (%s)" % (head.get("x5t#S256"), ", ".join(sorted(uploaded)) or "none"))
    url = "http://127.0.0.1:%d%s" % (port, path)
    now = time.time()
    if claims.get("aud") != url or claims.get("iss") != CLIENT or claims.get("sub") != CLIENT or not claims.get("jti"):
        raise Wrong("assertion claims %r" % claims)
    if not (claims.get("nbf", now + 1000) <= now + 5 and now < claims.get("exp", 0) <= now + 600):
        raise Wrong("assertion times %r at %d" % (claims, now))
    with tempfile.TemporaryDirectory() as t:
        pub = os.path.join(t, "pub.pem")
        p = subprocess.run([OPENSSL, "x509", "-in", crt, "-noout", "-pubkey"], stdout=subprocess.PIPE, check=True)
        open(pub, "wb").write(p.stdout)
        sig = os.path.join(t, "sig")
        open(sig, "wb").write(unb64(parts[2]))
        data = os.path.join(t, "data")
        open(data, "w").write(parts[0] + "." + parts[1])
        r = subprocess.run([OPENSSL, "dgst", "-sha256", "-verify", pub, "-sigopt", "rsa_padding_mode:pss",
                            "-sigopt", "rsa_pss_saltlen:-1", "-signature", sig, data],
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if r.returncode != 0:
            raise Wrong("AADSTS700027: the assertion's PS256 signature does not verify")


# ── a small RFC 3161 server ─────────────────────────────────────────────────

def tlv(tag, value):
    n = len(value)
    if n < 0x80:
        return bytes([tag, n]) + value
    b = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([tag, 0x80 | len(b)]) + b + value


def oid(dotted):
    parts = [int(x) for x in dotted.split(".")]
    out = bytes([parts[0] * 40 + parts[1]])
    for v in parts[2:]:
        chunk = [v & 0x7F]
        v >>= 7
        while v:
            chunk.insert(0, 0x80 | (v & 0x7F))
            v >>= 7
        out += bytes(chunk)
    return tlv(0x06, out)


def seq(*items):
    return tlv(0x30, b"".join(items))


def der_int(v):
    n = (v.bit_length() // 8) + 1
    return tlv(0x02, v.to_bytes(n, "big"))


def read_tlv(b, off):
    tag, n = b[off], b[off + 1]
    p = off + 2
    if n & 0x80:
        k = n & 0x7F
        n = int.from_bytes(b[p:p + k], "big")
        p += k
    return tag, p, p + n


def kids(value):
    out, off = [], 0
    while off < len(value):
        tag, p, end = read_tlv(value, off)
        out.append((tag, value[off:end], value[p:end]))
        off = end
    return out


def pem_der(path):
    text = open(path).read()
    return base64.b64decode("".join(re.search(r"-----BEGIN CERTIFICATE-----(.*?)-----END", text, re.S).group(1).split()))


SHA256_ALG = seq(oid("2.16.840.1.101.3.4.2.1"))


def timestamp_reply(request):
    req = kids(kids(request)[0][2])  # version, messageImprint, [policy], [nonce], [certReq]
    imprint = req[1][1]
    nonce = next((raw for tag, raw, _ in req[2:] if tag == 0x02), b"")
    now = time.strftime("%Y%m%d%H%M%SZ", time.gmtime()).encode()
    serial = int.from_bytes(os.urandom(8), "big")
    tst = seq(der_int(1), oid("1.2.3.4"), imprint, der_int(serial), tlv(0x18, now), nonce)
    cert = pem_der(os.path.join(D, "tsa.pem"))
    cert_seq = kids(cert)[0][2]
    tbs = kids(kids(cert_seq)[0][2])
    t_serial, t_issuer = tbs[1][1], tbs[3][1]
    ess = seq(seq(seq(tlv(0x04, hashlib.sha256(cert).digest()))))
    attrs = [
        seq(oid("1.2.840.113549.1.9.3"), tlv(0x31, oid("1.2.840.113549.1.9.16.1.4"))),
        seq(oid("1.2.840.113549.1.9.4"), tlv(0x31, tlv(0x04, hashlib.sha256(tst).digest()))),
        seq(oid("1.2.840.113549.1.9.16.2.47"), tlv(0x31, ess)),
    ]
    attrs_value = b"".join(sorted(attrs))
    with tempfile.TemporaryDirectory() as t:
        data = os.path.join(t, "attrs")
        open(data, "wb").write(tlv(0x31, attrs_value))
        p = subprocess.run([OPENSSL, "dgst", "-sha256", "-sign", os.path.join(D, "tsa.key"), data],
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    signer = seq(der_int(1), seq(t_issuer, t_serial), SHA256_ALG, tlv(0xA0, attrs_value),
                 seq(oid("1.2.840.113549.1.1.1"), tlv(0x05, b"")), tlv(0x04, p.stdout))
    signed_data = seq(der_int(3), tlv(0x31, SHA256_ALG),
                      seq(oid("1.2.840.113549.1.9.16.1.4"), tlv(0xA0, tlv(0x04, tst))),
                      tlv(0xA0, cert), tlv(0x31, signer))
    token = seq(oid("1.2.840.113549.1.7.2"), tlv(0xA0, signed_data))
    return seq(seq(der_int(0)), token)


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def answer(self, code, ctype, body):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        with open(os.path.join(D, "requests.log"), "a") as f:
            f.write("%s %d\n" % (self.path, len(body)))
        if self.path == "/tsa":
            # <dir>/tsa-hang: a timestamp server that never answers.
            while os.path.exists(os.path.join(D, "tsa-hang")):
                time.sleep(0.2)
            try:
                reply = timestamp_reply(body)
            except Exception as e:
                with open(os.path.join(D, "requests.log"), "a") as f:
                    f.write("TSA FAILED: %r\n" % e)
                self.answer(500, "text/plain", repr(e).encode())
                return
            self.answer(200, "application/timestamp-reply", reply)
            return
        try:
            check_token_request(self.path, parse_qs(body.decode()), self.server.server_port)
        except Wrong as e:
            with open(os.path.join(D, "requests.log"), "a") as f:
                f.write("TOKEN REFUSED: %s\n" % e)
            self.answer(400, "application/json", json.dumps({"error": "invalid_client", "error_description": str(e)}).encode())
            return
        self.answer(200, "application/json", json.dumps({"access_token": TOKEN, "token_type": "Bearer", "expires_in": 3600}).encode())


s = ThreadingHTTPServer(("127.0.0.1", 0), H)
open(os.path.join(D, "port.tmp"), "w").write(str(s.server_port))
os.rename(os.path.join(D, "port.tmp"), os.path.join(D, "port"))
s.serve_forever()
