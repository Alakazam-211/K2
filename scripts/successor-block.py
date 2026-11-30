#!/usr/bin/env python3
"""successor-block.py: the release side of the successor signal.

K5 ships as a new app, not an in-place update of K2 (Rosson 2026-11-17). A
K2 release can say so with an optional, signed `successor` block in
latest.json and daemon-latest.json (K2 Onboarding's shape). The format and
what verifiers check: crates/k2-release-keys/src/successor.rs.

The input file is the block without k2_signatures:

  {"name": "K5", "version": "0.47.0", "bundleId": "dev.k5.app",
   "whyUrl": "https://k5.dev/k2-to-k5",
   "notBefore": 1795000000,            (optional, unix seconds)
   "minFrom": "0.46.20",               (required: at least the bridge)
   "minReceiver": "0.47.0",            (optional: the lowest K5 handover
                                        helper this K2 serves, SemVer)
   "platforms": {"darwin-aarch64": {"url": "https://github.com/Alakazam-211/...",
                                    "signature": "<base64 of the U2 minisig of that file>"}}}

minFrom is required and at least the bridge (brand/k2-bridge-version.txt,
0.46.20): no K2 below it can hand over (handover v2 4.1). minReceiver, when
present, raises the floor a K2 daemon keeps for K5's handover helper; a
daemon never lowers it.

The platforms' signatures come from the new app's own release (the same
scheme as an app update: file:<the URL's file name>, version:<its version>).

  successor-block.py canonical <successor.json>
      Check the block and print the exact bytes the update key signs:
      json.dumps(sort_keys, compact, ensure_ascii). release.sh writes them to
      k2-successor.json and signs that file (U2, file:k2-successor.json,
      version:<the K2 release>).
  successor-block.py embed <manifest.json> <successor.json> <key id> <minisig>
      Put the block, with k2_signatures {<key id>: base64(minisig)}, into the
      manifest (in place). The rest of the manifest is kept.

Default: no block. release.sh adds one only when K2_SUCCESSOR_JSON names a
file. Exit 0 ok, 1 refused (one line on stderr), 2 usage.
"""

import base64
import json
import os
import re
import sys

# Keep equal to SUCCESSOR_URL_ALLOW in crates/k2-release-keys (a test reads
# both): exact hosts, or host/path-prefix.
SUCCESSOR_URL_ALLOW = ("github.com/Alakazam-211/", "k2.dev", "k5.dev")
MAX_NAME, MAX_URL, MAX_SIG, MAX_PLATFORMS, MAX_BLOCK = 64, 2048, 4096, 16, 32 * 1024
VERSION_RE = re.compile(r"^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$")
# SemVer 2.0 as crates/k2-release-keys (is_semver) and k2-client's
# k5_bridge::version read it: no leading zeros, optional -pre and +build.
_NUM = r"(?:0|[1-9][0-9]{0,8})"
_PRE = r"(?:0|[1-9][0-9]{0,8}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
SEMVER_RE = re.compile(r"^%s\.%s\.%s(?:-%s(?:\.%s)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$" % (_NUM, _NUM, _NUM, _PRE, _PRE))
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def bridge_version():
    """brand/k2-bridge-version.txt: the one x.y.z line."""
    path = os.path.join(ROOT, "brand", "k2-bridge-version.txt")
    try:
        with open(path, encoding="utf-8") as f:
            lines = [l.strip() for l in f if l.strip() and not l.lstrip().startswith("#")]
    except OSError as e:
        raise Refused("can't read %s: %s" % (path, e))
    if len(lines) != 1 or not VERSION_RE.match(lines[0]):
        raise Refused("%s must hold one x.y.z line" % path)
    return lines[0]


def vtuple(v):
    return tuple(int(x) for x in v.split("."))


class Refused(Exception):
    pass


def check_no_floats(v, where="successor"):
    if isinstance(v, bool) or v is None or isinstance(v, (int, str)):
        return
    if isinstance(v, float):
        raise Refused("%s holds a non-integer number (%r); only integers are signed" % (where, v))
    if isinstance(v, list):
        for i, x in enumerate(v):
            check_no_floats(x, "%s[%d]" % (where, i))
        return
    if isinstance(v, dict):
        for k, x in v.items():
            check_no_floats(x, "%s.%s" % (where, k))
        return
    raise Refused("%s holds an unsupported value" % where)


def url_allowed(url):
    if not url.startswith("https://"):
        raise Refused("successor URL %r is not https" % url)
    if any(c.isspace() or ord(c) < 0x20 or 0x7F <= ord(c) <= 0x9F or c == "\\" for c in url):
        raise Refused("successor URL %r holds whitespace, control characters or a backslash" % url)
    rest = url[len("https://"):]
    end = min([i for i in (rest.find("/"), rest.find("?"), rest.find("#")) if i >= 0] or [len(rest)])
    host, path = rest[:end], rest[end:]
    if not host or not all(("a" <= c <= "z") or ("0" <= c <= "9") or c in ".-" for c in host):
        raise Refused("successor URL %r: the host is empty or not a plain lowercase name" % url)
    path_only = path.split("?")[0].split("#")[0]
    low = path_only.lower()
    if "%2e" in low or "%2f" in low or "%5c" in low:
        raise Refused("successor URL %r: encoded dots or slashes in the path" % url)
    if any(seg in (".", "..") for seg in path_only.split("/")):
        raise Refused("successor URL %r: dot segments in the path" % url)
    for entry in SUCCESSOR_URL_ALLOW:
        h, _, p = entry.partition("/")
        prefix = "/" + p if p else ""
        if host == h and path_only.startswith(prefix):
            return
    raise Refused("successor URL %r is not on an allow-listed host (%s)" % (url, ", ".join(SUCCESSOR_URL_ALLOW)))


def text(obj, name, limit, required, where="successor"):
    v = obj.get(name)
    if v is None:
        if required:
            raise Refused("%s has no %s" % (where, name))
        return None
    if not isinstance(v, str):
        raise Refused("%s %s is not a string" % (where, name))
    t = v.strip()
    if not t:
        if required:
            raise Refused("%s %s is empty" % (where, name))
        return None
    if len(t) > limit:
        raise Refused("%s %s is longer than %d characters" % (where, name, limit))
    return t


def check_block(block):
    if not isinstance(block, dict):
        raise Refused("the successor file must hold one JSON object")
    if "k2_signatures" in block:
        raise Refused("the successor file must not hold k2_signatures (release.sh signs it)")
    check_no_floats(block)
    text(block, "name", MAX_NAME, True)
    v = text(block, "version", MAX_NAME, True)
    if not VERSION_RE.match(v):
        raise Refused("successor version %r is not x.y.z" % v)
    b = text(block, "bundleId", MAX_NAME * 2, True)
    if "." not in b or not all(c.isascii() and (c.isalnum() or c in ".-") for c in b):
        raise Refused("successor bundleId %r is not a reverse-DNS id" % b)
    url_allowed(text(block, "whyUrl", MAX_URL, True))
    m = text(block, "minFrom", MAX_NAME, False)
    if m is None:
        raise Refused("successor has no minFrom (at least the bridge, %s)" % bridge_version())
    if not VERSION_RE.match(m):
        raise Refused("successor minFrom %r is not x.y.z" % m)
    if vtuple(m) < vtuple(bridge_version()):
        raise Refused("successor minFrom %s is below the bridge %s: no K2 below it can hand over" % (m, bridge_version()))
    r = block.get("minReceiver")
    if r is not None and (not isinstance(r, str) or not SEMVER_RE.match(r)):
        raise Refused("successor minReceiver %r is not a version (x.y.z, an optional -pre-release, an optional +build)" % (r,))
    nb = block.get("notBefore")
    if nb is not None and (isinstance(nb, bool) or not isinstance(nb, int) or nb < 0):
        raise Refused("successor notBefore is not unix seconds")
    plats = block.get("platforms")
    if not isinstance(plats, dict):
        raise Refused("successor has no platforms object")
    if len(plats) > MAX_PLATFORMS:
        raise Refused("successor lists more than %d platforms" % MAX_PLATFORMS)
    for target, entry in plats.items():
        if not target or not all(("a" <= c <= "z") or ("0" <= c <= "9") or c in "-_" for c in target):
            raise Refused("successor platform %r is not a target name" % target)
        if not isinstance(entry, dict):
            raise Refused("successor platforms.%s is not an object" % target)
        where = "platforms.%s" % target
        url = text(entry, "url", MAX_URL, True, where)
        url_allowed(url)
        if not url.split("?")[0].split("#")[0].rsplit("/", 1)[-1]:
            raise Refused("%s: the url names no file" % where)
        sig = text(entry, "signature", MAX_SIG, True, where)
        try:
            raw = base64.b64decode("".join(sig.split()), validate=True)
        except ValueError:
            raise Refused("%s: signature is not base64" % where)
        if not raw.startswith(b"untrusted comment:"):
            raise Refused("%s: signature is not a base64-wrapped minisign signature" % where)


def canonical(block):
    s = json.dumps(block, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    if len(s) > MAX_BLOCK:
        raise Refused("successor is larger than %d bytes" % MAX_BLOCK)
    return s


def load(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError) as e:
        raise Refused("can't read %s: %s" % (path, e))


def main(argv):
    if len(argv) == 2 and argv[0] == "canonical":
        block = load(argv[1])
        check_block(block)
        sys.stdout.write(canonical(block))
        return 0
    if len(argv) == 5 and argv[0] == "embed":
        manifest_path, block_path, key_id, sig_path = argv[1:]
        manifest, block = load(manifest_path), load(block_path)
        check_block(block)
        if not isinstance(manifest, dict) or not manifest.get("version"):
            raise Refused("%s is not a manifest with a version" % manifest_path)
        if not re.match(r"^[0-9A-F]{16}$", key_id):
            raise Refused("key id %r is not 16 upper hex" % key_id)
        with open(sig_path, "rb") as f:
            sig = f.read()
        if not sig.startswith(b"untrusted comment:"):
            raise Refused("%s is not a raw minisign signature" % sig_path)
        signed = dict(block)
        signed["k2_signatures"] = {key_id: base64.b64encode(sig).decode()}
        manifest["successor"] = signed
        tmp = manifest_path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(manifest, f, indent=2, ensure_ascii=False)
            f.write("\n")
        os.replace(tmp, manifest_path)
        return 0
    sys.stderr.write("usage: successor-block.py canonical <successor.json>\n"
                     "       successor-block.py embed <manifest.json> <successor.json> <key id> <minisig>\n")
    return 2


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Refused as e:
        sys.stderr.write("successor-block: %s\n" % e)
        sys.exit(1)
