#!/usr/bin/env bash
# k2sign-s3b.sh — prd-signing-user-v1 S3b acceptance: the signing user signs
# a K2 Compute-built Linux daemon (x86_64: L1 + V1; aarch64: L2 + V2,
# cross-compiled) only on node-signed receipts it checks itself. Test mode (macOS, throwaway keys, a fake GitHub API on 127.0.0.1,
# P-256 node keys made with /usr/bin/openssl, a real git repo for the
# commits). No K2SIGN_TEST_EVIDENCE: every signature below passed the real
# compute evidence code.
#   bash tests/release/k2sign-s3b.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
OPENSSL=/usr/bin/openssl
REPOP="/repos/Alakazam-211/K2"
NOW0=1800000000
export K2SIGN_TEST_NOW="$NOW0"
ASSETS=(K2.app.tar.gz k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64 k5-cli-linux-aarch64 k5-cli-linux-x86_64)
# The controller's key, the way K2 keeps it (~/.k2/tunnel-key.pem: a PKCS#8
# P-256 private key); its fingerprint is sha256 of the public key's DER.
"$OPENSSL" ecparam -name prime256v1 -genkey -noout 2>/dev/null | "$OPENSSL" pkcs8 -topk8 -nocrypt -out "$tmp/keys/tunnel-key.pem"
"$OPENSSL" ecparam -name prime256v1 -genkey -noout 2>/dev/null | "$OPENSSL" pkcs8 -topk8 -nocrypt -out "$tmp/keys/other-tunnel-key.pem"
CTL="$("$OPENSSL" pkey -in "$tmp/keys/tunnel-key.pem" -pubout -outform DER 2>/dev/null | shasum -a 256 | awk '{print $1}')"
CTL_OTHER="$("$OPENSSL" pkey -in "$tmp/keys/other-tunnel-key.pem" -pubout -outform DER 2>/dev/null | shasum -a 256 | awk '{print $1}')"
[ "${#CTL}" = 64 ] && [ "$CTL" != "$CTL_OTHER" ] || { echo "FAIL: could not make the controller test keys" >&2; exit 1; }
NOOVER='{}'
PY_CR="$REPO/scripts/ci/compute_release.py"

# ── a real git repo: base B, the release tree TT, the preview commit C
# (what compute built, before Step 8.9) and the tag commit T (same tree) ──
G="$tmp/git"
mkdir -p "$G"
git -C "$G" init -q
git -C "$G" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m base
printf '{"version": "0.0.0"}\n' > "$G/package.json"
git -C "$G" add package.json
git -C "$G" -c user.name=t -c user.email=t@example.com commit -q -m "base with a package"
B="$(git -C "$G" rev-parse HEAD)"
printf '{"version": "0.47.1"}\n' > "$G/package.json"
git -C "$G" add package.json
TT="$(git -C "$G" write-tree)"
C="$(git -C "$G" -c user.name=t -c user.email=t@example.com commit-tree "$TT" -p "$B" -m "release preview (pre-tag builds only)")"
T="$(GIT_COMMITTER_DATE="2026-11-06T10:00:00Z" git -C "$G" -c user.name=t -c user.email=t@example.com commit-tree "$TT" -p "$B" -m "chore(release): v0.47.1")"
printf 'other\n' > "$G/other.txt"; git -C "$G" add other.txt
TT2="$(git -C "$G" write-tree)"
C_BADPARENT="$(git -C "$G" -c user.name=t -c user.email=t@example.com commit-tree "$TT" -p "$T" -m "preview on another parent")"
C_BADTREE="$(git -C "$G" -c user.name=t -c user.email=t@example.com commit-tree "$TT2" -p "$B" -m "preview of another tree")"
[ "$C" != "$T" ] || { echo "FAIL: the preview and tag commits must differ" >&2; exit 1; }

release_routes() { # <version>: GitHub after Step 8.9: v<x> = T (tree TT), parent B, release files only, B on main
    local v="$1"
    route "$REPOP/git/ref/tags/v$v" "{\"object\": {\"type\": \"commit\", \"sha\": \"$T\"}}"
    route "$REPOP/commits/$T" "{\"sha\": \"$T\", \"commit\": {\"tree\": {\"sha\": \"$TT\"}}, \"parents\": [{\"sha\": \"$B\"}]}"
    route "$REPOP/compare/$B...$T" '{"status": "ahead", "ahead_by": 1, "files": [{"filename": "package.json"}]}'
    route "$REPOP/compare/$B...main" '{"status": "ahead"}'
    route "$REPOP/contents/rust-toolchain.toml?ref=$T" "{\"encoding\": \"base64\", \"content\": \"$TOOLCHAIN_B64\"}"
    route "$REPOP/contents/brand?ref=$T" "[{\"name\": \"k2\", \"type\": \"dir\", \"sha\": \"$BT_K2\"}, {\"name\": \"k5\", \"type\": \"dir\", \"sha\": \"$BT_K5\"}, {\"name\": \"reserved-names.txt\", \"type\": \"file\", \"sha\": \"$BT_K2\"}]"
}
# brand/k2's and brand/k5's tree ids at the tag, as GitHub's contents API names them.
BT_K2="$(printf 'a2%.0s' $(seq 20))" BT_K5="$(printf 'b5%.0s' $(seq 20))"
# The tag's rust-toolchain.toml, as GitHub's contents API returns it.
TOOLCHAIN_B64="$(printf '[toolchain]\nchannel = "1.99.1"\ncomponents = ["rustfmt", "clippy"]\n' | base64 | tr -d '\n')"
open_session() { # <version> assets…
    local v="$1"; shift
    "$K" challenge "$v" "$B" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { fail "challenge $v" "$(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" >/dev/null 2>"$tmp/c.err" || fail "approve $v" "$(cat "$tmp/c.err")"
}

# ── node keys (P-256, like k2-node's): build-a and build-b get pinned, rogue never ──
for n in build-a build-b rogue; do
    "$OPENSSL" ecparam -name prime256v1 -genkey -noout -out "$tmp/keys/$n.key" 2>/dev/null
    "$OPENSSL" ec -in "$tmp/keys/$n.key" -pubout -out "$tmp/keys/$n.pem" 2>/dev/null
done
fp_of() { "$OPENSSL" ec -in "$tmp/keys/$1.key" -pubout -outform DER 2>/dev/null | shasum -a 256 | awk '{print $1}'; }
FP_A="$(fp_of build-a)"; FP_B="$(fp_of build-b)"; FP_R="$(fp_of rogue)"

# mkset <version> <dir>: the files one release build makes (the daemon is a
# real-shaped ELF the signer's check-daemon-asset.py accepts; k5-cli an ELF
# with its K5_CLI_VERSION mark, MKSET_K5_VERSION if set).
mkset() {
    local v="$1" d="$2"
    mkdir -p "$d"
    python3 -I - "$d" "$v" <<'PY'
import hashlib, os, struct, sys
d, version = sys.argv[1], sys.argv[2]
def elf(machine, size):
    h = bytearray(64)
    h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1; h[6] = 1
    struct.pack_into("<H", h, 18, machine)
    struct.pack_into("<Q", h, 0x28, size - 2 * 64)
    struct.pack_into("<HH", h, 0x3A, 64, 2)
    return bytes(h) + os.urandom(size - 64)
for arch, mach in (("x86_64", 62), ("aarch64", 183)):
    ptyd = elf(mach, 8192)
    body = elf(mach, 4096) + ptyd + hashlib.sha256(ptyd).hexdigest().encode()
    body += b"\0K2_DAEMON_BUILD v=%s os=linux arch=%s;" % (version.encode(), arch.encode())
    body += b"\0" + os.environ["K2_GMAIL_CLIENT_ID"].encode() + b"\0" + os.environ["K2_GMAIL_CLIENT_SECRET"].encode()
    mark = os.environ.get("MKSET_MARK", "k5")
    bm = b"" if mark == "none" else (b"K5_BRAND_MARK=" + mark.encode()).ljust(32, b"\0")
    body += b"\0" + bm
    p = os.path.join(d, "k2-daemon-linux-" + arch)
    open(p, "wb").write(body)
    open(p + ".sha256", "w").write("%s  %s\n" % (hashlib.sha256(body).hexdigest(), os.path.basename(p)))
    open(os.path.join(d, "k2-app-engine-linux-" + arch), "wb").write(b"engine-" + arch.encode() + os.urandom(64).replace(b"K", b"x") + bm)
    k5 = elf(mach, 2048) + b"K5_CLI_VERSION=" + os.environ.get("MKSET_K5_VERSION", version).encode() + b"\0" + bm
    p = os.path.join(d, "k5-cli-linux-" + arch)
    open(p, "wb").write(k5)
    open(p + ".sha256", "w").write("%s  %s\n" % (hashlib.sha256(k5).hexdigest(), os.path.basename(p)))
for n in ("k2-root-helper-linux-x86_64", "k2-node-linux-x86_64", "k2-root-helper-linux-aarch64", "k2-node-linux-aarch64"):
    open(os.path.join(d, n), "wb").write(n.encode() + os.urandom(64))
# build-info.json as build-linux-bins.sh writes it for the aarch64 cross
# build: the hash-pinned toolchain (MKSET_CROSS: pinned | none | bad_zig |
# bad_zb).
import json
mode = os.environ.get("MKSET_CROSS", "pinned")
cross = None if mode == "none" else {
    "host": "x86_64", "glibc": "2.28", "zig_version": "0.15.2", "cargo_zigbuild_version": "0.23.4",
    "zig_tarball_sha256": "e" * 64 if mode == "bad_zig" else os.environ["CROSS_ZIG"],
    "cargo_zigbuild_crate_sha256": "e" * 64 if mode == "bad_zb" else os.environ["CROSS_ZB"]}
json.dump({"kind": "linux-bins", "version": version, "arch": "aarch64", "cross": cross},
          open(os.path.join(d, "build-info.json"), "w"), indent=2, sort_keys=True)
PY
}
# The pins the fake builds record (scripts/ci/cross-pins.sh, the same as the policy's).
export CROSS_ZIG="$(sed -n 's/^K2_CROSS_ZIG_SHA256_X86_64="\(.*\)"$/\1/p' "$REPO/scripts/ci/cross-pins.sh")"
export CROSS_ZB="$(sed -n 's/^K2_CROSS_ZIGBUILD_CRATE_SHA256="\(.*\)"$/\1/p' "$REPO/scripts/ci/cross-pins.sh")"
[ "${#CROSS_ZIG}" = 64 ] && [ "${#CROSS_ZB}" = 64 ] || { echo "FAIL: no cross pins in scripts/ci/cross-pins.sh" >&2; exit 1; }
export K2_GMAIL_CLIENT_ID="test-client-1234.apps.googleusercontent.com" K2_GMAIL_CLIENT_SECRET="GOCSPX-test-secret-5678" K2_REQUIRE_MICROSOFT_OAUTH=0
unset K2_MICROSOFT_CLIENT_ID || true

# mkrcpt <out receipt.json> <signing node> <files dir> [overrides JSON]:
# what `k2 compute receipt <job> --json` prints for one release build job,
# signed with the node's key over the k2 receipt domain bytes (openssl).
# Overrides: any receipt field; "src.<f>"; "drop_art"/"set_art" {name: sha};
# "fp" (claim another node's fp); "tamper" (edit the body after signing);
# "no_body" (an older daemon: only the parsed receipt); "arch": "aarch64"
# (the L2/V2 build: its command and needs, no rust@); "hints" {name: value}:
# the CPU hints K2 adds, in the plan's env and the receipt's env_names;
# "node_hints" [names]: the hints the node set itself, in env_names only
# (a 0.47.6+ k2-node lists K2_JOB_CPUS there; an older one lists none).
# The plan (what the
# route returns since the S3b review, H1) follows the receipt; "plan.<k>"
# sets a plan field (null drops it), "plan_tamper" edits the plan after the
# digest went into the receipt, "no_plan" leaves it out.
mkrcpt() {
    python3 -I - "$1" "$tmp/keys/$2.key" "$3" "${4:-$NOOVER}" "$C" "$TT" "$CTL" "$((NOW0 + 60))" "$((NOW0 + 1800))" <<'PY'
import base64, hashlib, json, os, struct, subprocess, sys
out, key, files, over, commit, tree, ctl, started, ended = sys.argv[1:10]
over = json.loads(over)
arch = over.pop("arch", "x86_64")
ARGV = ["bash", "scripts/ci/build-linux-bins.sh", arch]
NEEDS = (["rust@1.99.1", "cmake@3", "sys:pkg-config", "sys:zlib1g-dev"] if arch == "x86_64"
         else ["cmake@3", "sys:pkg-config", "sys:zlib1g-dev"])
der = subprocess.run(["/usr/bin/openssl", "ec", "-in", key, "-pubout", "-outform", "DER"],
                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True).stdout
def canonical(v):
    if isinstance(v, dict):
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + canonical(v[k]) for k in sorted(v)) + "}"
    if isinstance(v, list):
        return "[" + ",".join(canonical(x) for x in v) + "]"
    return json.dumps(v, ensure_ascii=False)
arts = []
for n in sorted(os.listdir(files)):
    p = os.path.join(files, n)
    arts.append({"name": "dist/" + n, "sha256": hashlib.sha256(open(p, "rb").read()).hexdigest(), "bytes": os.path.getsize(p)})
for n in over.pop("drop_art", []):
    arts = [a for a in arts if a["name"] != "dist/" + n]
for n, sha in over.pop("set_art", {}).items():
    for a in arts:
        if a["name"] == "dist/" + n:
            a["sha256"] = sha
job = hashlib.sha256(os.urandom(16)).hexdigest()[:32]
r = {"v": 1, "job_id": job, "attempt": 1, "generation": 1, "plan_digest": "sha256:" + "ab" * 32,
     "node_fp": hashlib.sha256(der).hexdigest(), "controller_fp": ctl, "workspace_id": "ws-release",
     "argv_sha256": hashlib.sha256(canonical(ARGV).encode()).hexdigest(),
     "env_names": ["BUILD_COMMIT", "BUILD_TREE", "CARGO_HOME", "CI", "HOME", "K2_COMPUTE_JOB", "K2_NODE_OS", "PATH"],
     "secret_env": ["BUILD_GMAIL_CLIENT_ID", "BUILD_GMAIL_CLIENT_SECRET"],
     "src": {"commit": commit, "tree": tree, "dirty_sha256": None, "slot": None, "warmth": "private"},
     "tools": {"rustc": "1.99.1"}, "tools_used": {"rustc": "1.99.1"}, "boot_id": "boot-1",
     "started_at": int(started), "ended_at": int(ended), "state": "done", "exit": {"code": 0, "signal": None},
     "log": {"sha256": "ef" * 32, "bytes": 12, "truncated": False}, "artifacts": arts}
if "fp" in over:
    r["node_fp"] = over.pop("fp")
tamper = over.pop("tamper", False)
no_body = over.pop("no_body", False)
plan_tamper = over.pop("plan_tamper", None)
no_plan = over.pop("no_plan", False)
plan_over = {k[5:]: over.pop(k) for k in [k for k in over if k.startswith("plan.")]}
brand = over.pop("brand", None)
hints = over.pop("hints", None)
node_hints = over.pop("node_hints", None)
for k, v in over.items():
    if k.startswith("src."):
        r["src"][k[4:]] = v
    else:
        r[k] = v
plan = {"job_id": r["job_id"], "node_id": "node-1", "workspace_id": "ws-release", "workspace_label": "release",
        "requested_by": "release", "argv": ARGV,
        "env": {"BUILD_COMMIT": r["src"]["commit"], "BUILD_TREE": r["src"]["tree"]}, "cwd": None,
        "limits": {"max_secs": 7200, "cpu_millis": 4000}, "exclusive": True, "created_at": int(started) - 30,
        "src": {"project_key": "pk-release", "remote_url": None, "commit": r["src"]["commit"], "dirty": None, "slots": 1},
        "needs": NEEDS, "artifacts": ["dist/*"],
        "packages": ["pkg-config", "zlib1g-dev"], "secret_env": list(r["secret_env"]), "tier": "ci"}
for k, v in plan_over.items():
    if v is None:
        plan.pop(k, None)
    else:
        plan[k] = v
if brand:
    plan["env"] = dict(plan["env"], BUILD_BRAND_DIR=brand[0], BUILD_BRAND_TREE=brand[1])
    r["env_names"] = sorted(set(r["env_names"]) | {"BUILD_BRAND_DIR", "BUILD_BRAND_TREE"})
if hints:
    plan["env"] = dict(plan["env"], **hints)
    r["env_names"] = sorted(set(r["env_names"]) | set(hints))
if node_hints:
    r["env_names"] = sorted(set(r["env_names"]) | set(node_hints))
if "plan_digest" not in over:
    r["plan_digest"] = "sha256:" + hashlib.sha256(canonical(plan).encode()).hexdigest()
if plan_tamper:
    plan.update(plan_tamper)
body = canonical(r)
raw = body.encode()
msg = b"k2-compute-receipt-v1\0" + struct.pack(">I", len(raw)) + raw
sig = subprocess.run(["/usr/bin/openssl", "dgst", "-sha256", "-sign", key], input=msg, stdout=subprocess.PIPE, check=True).stdout
if tamper:
    body = body.replace('"boot_id":"boot-1"', '"boot_id":"boot-2"')
    r["boot_id"] = "boot-2"
o = {"job": job[:8], "verified": True, "receipt": r, "signature": base64.b64encode(sig).decode(),
     "proves": "which node said it ran which inputs and got which outputs — not that the node is honest"}
if not no_body:
    o["body"] = body
if not no_plan:
    o["plan"] = plan
os.makedirs(os.path.dirname(out), exist_ok=True)
json.dump(o, open(out, "w"))
PY
}
# bundle <name> <files dir> [L1 node] [L1 overrides] [V1 node] [V1 overrides] [V1 files dir]:
# an audit dir like k2cr_collect writes, then compute_release.py evidence-bundle
# (the release side's builder) → $tmp/<name>/bundle.json.
bundle() {
    local name="$1" files="$2" s="$tmp/$1"
    rm -rf "$s"; mkdir -p "$s"
    mkrcpt "$s/L1/receipt.json" "${3:-build-a}" "$files" "${4:-$NOOVER}"
    [ "${5:-build-b}" = none ] || mkrcpt "$s/V1/receipt.json" "${5:-build-b}" "${7:-$files}" "${6:-$NOOVER}"
    python3 -I "$PY_CR" evidence-bundle --state "$s" --git "$G" > "$s/bundle.json" || fail "evidence-bundle $name" ""
}
# bundle_arm <name> <files dir> [L2 overrides] [V2 overrides] [V2 node] [V2 files dir]:
# L1 and V1 as above, plus L2 (on build-b) and V2 (on build-a by default),
# then evidence-bundle --arches x86_64,aarch64.
bundle_arm() {
    local name="$1" files="$2" s="$tmp/$1"
    rm -rf "$s"; mkdir -p "$s"
    mkrcpt "$s/L1/receipt.json" build-a "$files"
    mkrcpt "$s/V1/receipt.json" build-b "$files"
    mkrcpt "$s/L2/receipt.json" build-b "$files" "$(python3 -c 'import json,sys; o=json.loads(sys.argv[1]); o["arch"]="aarch64"; print(json.dumps(o))' "${3:-$NOOVER}")"
    [ "${5:-build-a}" = none ] || mkrcpt "$s/V2/receipt.json" "${5:-build-a}" "${6:-$files}" \
        "$(python3 -c 'import json,sys; o=json.loads(sys.argv[1]); o["arch"]="aarch64"; print(json.dumps(o))' "${4:-$NOOVER}")"
    # What k2cr_collect keeps beside each receipt: the fetched build-info.json.
    cp "$files/build-info.json" "$s/L2/build-info.json"
    [ ! -d "$s/V2" ] || cp "${6:-$files}/build-info.json" "$s/V2/build-info.json"
    python3 -I "$PY_CR" evidence-bundle --state "$s" --git "$G" --arches x86_64,aarch64 > "$s/bundle.json" || fail "evidence-bundle $name" ""
}
# edit_bundle <name> <python on b>: change the bundle itself
edit_bundle() {
    python3 -I - "$tmp/$1/bundle.json" "$2" <<'PY'
import json, sys
p = sys.argv[1]; b = json.load(open(p))
exec(sys.argv[2])
json.dump(b, open(p, "w"))
PY
}
register() { # <name> <rc> <text> <version> <bundle name>
    check_in "$1" "$tmp/$5/bundle.json" "$2" "$3" "$K" compute-evidence "$4"
}
sign() { "$K" sign "$@" < "$SIGN_IN" > "$tmp/sig.out" 2> "$tmp/sig.err"; }
signs() { # <name> <file> <slot> <asset> <version>
    local name="$1" f="$2" slot="$3" asset="$4" v="$5" pub="$U2_LINE"
    [ "$slot" = u1 ] && pub="$U1_LINE"
    if SIGN_IN="$f" sign "$slot" "$asset" "$v" raw && "$MINISIGN" -V -P "$pub" -m "$f" -x "$tmp/sig.out" -q; then
        pass "$name"
    else
        fail "$name" "$(cat "$tmp/sig.err")"
    fi
}
refuses() { # <name> <file> <slot> <asset> <version> <text>
    local name="$1" f="$2" rc=0
    SIGN_IN="$f" sign "$3" "$4" "$5" raw || rc=$?
    if [ "$rc" = 3 ] && grep -qF -- "$6" "$tmp/sig.err" && [ ! -s "$tmp/sig.out" ]; then pass "$name"; else fail "$name" "rc=$rc $(cat "$tmp/sig.err")"; fi
}

echo "== the receipt vector: openssl-signed, verified by the signer's own code (frames.rs checks the same file) =="
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" "$REPO/tests/release/fixtures/receipt-vector.json" <<'PY' \
    && pass "the vector verifies, re-canonicalizes to its body, and a tampered body fails" || fail "receipt vector" ""
import importlib.util, json, sys, tempfile
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_under_test", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
v = json.load(open(sys.argv[2]))
class Ctx:
    def own(self, p): pass
der = m.spki_from_pem(v["public_key_pem"])
d = tempfile.mkdtemp()
import hashlib
assert hashlib.sha256(der).hexdigest() == v["node_fp"]
assert m.receipt_signature_ok(Ctx(), der, v["body"], v["signature"], d)
assert m.canonical_json(json.loads(v["body"])) == v["body"]
assert not m.receipt_signature_ok(Ctx(), der, v["body"].replace('"code":0', '"code":1'), v["signature"], d)
PY

echo "== sessions (Touch ID, at NOW0) =="
for v in 0.47.1 0.47.2 0.47.3 0.47.4 0.47.5 0.47.6 0.47.7 0.47.8 0.47.10 0.47.11; do
    open_session "$v" "${ASSETS[@]}"
    release_routes "$v"
    mkset "$v" "$tmp/set-$v"
done
# A K5 release (its approval names K5's Mac app): its Linux files must be brand k5.
K5_ASSETS=(K5.app.tar.gz k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64 k5-cli-linux-aarch64 k5-cli-linux-x86_64)
open_session 0.47.12 "${K5_ASSETS[@]}"
release_routes 0.47.12
mkset 0.47.12 "$tmp/set-0.47.12"
MKSET_MARK=k2 mkset 0.47.11 "$tmp/set-0.47.11-k2"
# A Linux-only session (what a deferred Linux leg added later approves): no
# Mac app names the brand, so the rule must come from the version.
open_session 0.47.13 k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k5-cli-linux-aarch64 k5-cli-linux-x86_64
release_routes 0.47.13
MKSET_MARK=k2 mkset 0.47.13 "$tmp/set-0.47.13-k2"
mkset 0.47.13 "$tmp/set-0.47.13"
open_session 0.47.14 "${ASSETS[@]}"
release_routes 0.47.14
mkset 0.47.14 "$tmp/set-0.47.14"
export K2SIGN_TEST_NOW=$((NOW0 + 3600))

echo "== pins: nothing is trusted until root pins it =="
bundle good1 "$tmp/set-0.47.1"
register "no controller or nodes pinned: refused" 3 "no controller pinned" 0.47.1 good1
check "pin-compute-controller without the controller's key: usage" 2 "tunnel-key.pem" "$ADM" pin-compute-controller "$CTL"
check "pin-compute-controller needs an absolute key path" 2 "absolute key path" "$ADM" pin-compute-controller "$CTL" keys/tunnel-key.pem
check "a typed fingerprint that is not the controller key's: refused" 3 "has fingerprint $CTL, not the $CTL_OTHER you typed: not pinned" \
    "$ADM" pin-compute-controller "$CTL_OTHER" "$tmp/keys/tunnel-key.pem"
ln -s "$tmp/keys/other-tunnel-key.pem" "$tmp/keys/link-tunnel-key.pem"
check "the controller key through a symlink: refused (root never follows one)" 3 "can't read the controller key" \
    "$ADM" pin-compute-controller "$CTL_OTHER" "$tmp/keys/link-tunnel-key.pem"
check "a file that is not a private key: refused" 3 "is not a PEM private key" "$ADM" pin-compute-controller "$CTL" "$tmp/keys/build-a.pem"
[ ! -e "$TROOT/usr/local/etc/k2sign/compute-pins" ] && pass "nothing was pinned by the refused tries" || fail "refused controller pins" "$(cat "$TROOT/usr/local/etc/k2sign/compute-pins")"
check "pin the controller: the typed fingerprint is the key's (admin)" 0 "compute controller pinned" "$ADM" pin-compute-controller "$CTL" "$tmp/keys/tunnel-key.pem"
register "a controller but no nodes: refused" 3 "no compute nodes pinned" 0.47.1 good1
check "M2 pin-compute-node without the fingerprint read from the node: usage" 2 "expected fingerprint" "$ADM" pin-compute-node build-a "$tmp/keys/build-a.pem"
check "M2 a key whose fingerprint is not the one read from the node: refused" 3 "not the $FP_B you read from node build-a: not pinned" \
    "$ADM" pin-compute-node build-a "$tmp/keys/build-a.pem" "$FP_B"
check "M2 a malformed expected fingerprint: usage" 2 "64 lowercase hex" "$ADM" pin-compute-node build-a "$tmp/keys/build-a.pem" "${FP_A:0:16}"
check "pin build-a with the fingerprint read from the node" 0 "$FP_A" "$ADM" pin-compute-node build-a "$tmp/keys/build-a.pem" "$FP_A"
check "pin build-b" 0 "$FP_B" "$ADM" pin-compute-node build-b "$tmp/keys/build-b.pem" "$FP_B"
check "the same key under a second name: refused" 3 "already pinned as node build-a" "$ADM" pin-compute-node build-c "$tmp/keys/build-a.pem" "$FP_A"
printf 'not a key\n' > "$tmp/keys/junk.pem"
check "a file that is not a P-256 key: refused" 3 "no PUBLIC KEY block" "$ADM" pin-compute-node build-c "$tmp/keys/junk.pem" "$FP_A"
check "pin-compute-node needs an absolute path" 2 "absolute path" "$ADM" pin-compute-node build-c keys/x.pem "$FP_A"
check "compute-pins (signer verb, read-only)" 0 "\"name\": \"build-b\"" "$K" compute-pins
grep -q "\"zig_tarball_sha256\": \"$CROSS_ZIG\"" "$tmp/out" && grep -q "\"cargo_zigbuild_crate_sha256\": \"$CROSS_ZB\"" "$tmp/out" \
    && pass "compute-pins names the aarch64 cross toolchain hashes the signer requires (release.sh's pre-flight reads them)" || fail "compute-pins cross" "$(cat "$tmp/out")"
grep -q "etc/compute-pins" "$TROOT/usr/local/etc/k2sign/pins.sha256" && pass "compute-pins is in pins.sha256" || fail "compute-pins pinned" "$(cat "$TROOT/usr/local/etc/k2sign/pins.sha256")"
cp "$TROOT/usr/local/etc/k2sign/compute-pins" "$tmp/pins.bak"
printf 'node build-r %s %s\n' "$FP_R" "$("$OPENSSL" ec -in "$tmp/keys/rogue.key" -pubout -outform DER 2>/dev/null | base64 | tr -d '\n')" >> "$TROOT/usr/local/etc/k2sign/compute-pins"
register "compute-pins edited without root's repin: refused" 3 "pins mismatch: compute-pins" 0.47.1 good1
cp "$tmp/pins.bak" "$TROOT/usr/local/etc/k2sign/compute-pins"

echo "== compute-rehearse: the ceremony's dry run against the real pins (read-only) =="
ls -R "$TROOT/var/k2sign/state" > "$tmp/state.before"
bundle reh "$tmp/set-0.47.1"
check_in "a shadow run's good bundle rehearses: passes, with no session and no tag" "$tmp/reh/bundle.json" 0 "rehearsal passed" "$K" compute-rehearse
bundle rehv1 "$tmp/set-0.47.1" build-a '{}' build-b '{"tamper": true}'
check_in "a tampered V1 receipt: the rehearsal refuses" "$tmp/rehv1/bundle.json" 3 "V1: the receipt's signature does not verify with node build-b's pinned key" "$K" compute-rehearse
bundle rehd "$tmp/set-0.47.1" build-a '{}' build-b "{\"set_art\": {\"k2-daemon-linux-x86_64\": \"$(printf 'e%.0s' $(seq 64))\"}}"
check_in "a V1 daemon mismatch: the rehearsal refuses" "$tmp/rehd/bundle.json" 3 "V1 mismatch: k2-daemon-linux-x86_64" "$K" compute-rehearse
bundle rehc "$tmp/set-0.47.1" build-a '{}' build-b "{\"src.commit\": \"$T\"}"
check_in "V1 built another commit than L1: the rehearsal refuses" "$tmp/rehc/bundle.json" 3 "V1: the job built commit ${T:0:12}" "$K" compute-rehearse
bundle rehx "$tmp/set-0.47.1" build-a '{"plan.exclusive": false}'
check_in "a job that was not exclusive: the rehearsal refuses" "$tmp/rehx/bundle.json" 3 "L1: the job was not exclusive" "$K" compute-rehearse
check "compute-rehearse takes no arguments" 2 "compute-rehearse" "$K" compute-rehearse 0.47.1
ls -R "$TROOT/var/k2sign/state" > "$tmp/state.after"
cmp -s "$tmp/state.before" "$tmp/state.after" && pass "rehearsals registered nothing (state unchanged)" || fail "rehearsal wrote state" "$(diff "$tmp/state.before" "$tmp/state.after")"
grep -q $'\tCOMPUTE-REHEARSAL\t' "$AUDIT/rehearsal/signatures.tsv" && grep -q $'\tREFUSED-COMPUTE-REHEARSAL\t' "$AUDIT/rehearsal/signatures.tsv" \
    && pass "rehearsals are in the signer's audit log" || fail "rehearsal audit" ""

echo "== accepted: a good receipt, matching hashes and a V1 match =="
D1="$tmp/set-0.47.1/k2-daemon-linux-x86_64"
refuses "before any evidence: the x86 daemon goes the GitHub way (no attestation here)" "$D1" u2 k2-daemon-linux-x86_64 0.47.1 "no build attestation"
register "the good bundle registers" 0 '"ok": true' 0.47.1 good1
grep -q "\"built_commit\": \"$C\"" "$tmp/out" && grep -q "\"tree\": \"$TT\"" "$tmp/out" \
    && pass "the summary names the preview commit and the tag's tree" || fail "summary" "$(cat "$tmp/out")"
signs "S3b the compute-built x86 daemon signs (u2)" "$D1" u2 k2-daemon-linux-x86_64 0.47.1
signs "…and u1 (the bridge)" "$D1" u1 k2-daemon-linux-x86_64 0.47.1
K1="$tmp/set-0.47.1/k5-cli-linux-x86_64"
refuses "k5-cli never signs with U1 (not in assets.u1)" "$K1" u1 k5-cli-linux-x86_64 0.47.1 "asset k5-cli-linux-x86_64 is not signable"
refuses "the daemon's bytes offered as k5-cli: not L1's k5-cli artifact" "$D1" u2 k5-cli-linux-x86_64 0.47.1 "are not L1's signed artifact"
signs "the compute-built x86 k5-cli signs (u2) on the same evidence" "$K1" u2 k5-cli-linux-x86_64 0.47.1
grep -q $'\tCOMPUTE-EVIDENCE\t' "$AUDIT/0.47.1/signatures.tsv" && pass "the registration is in the signer's audit log" || fail "audit" ""
check "status shows the compute evidence" 0 "\"built_commit\": \"$C\"" "$K" status 0.47.1

echo "== registered evidence is never replaced (review L3) =="
STATE1="$TROOT/var/k2sign/state/compute/0.47.1.json"
cp "$STATE1" "$tmp/state1.before"
register "the same bundle again (a sign-daemon.sh re-run): checked again, kept" 0 '"again": true' 0.47.1 good1
cmp -s "$STATE1" "$tmp/state1.before" && pass "…and the registered state is untouched" || fail "state rewritten on the same bundle" ""
grep -q $'\tCOMPUTE-EVIDENCE-AGAIN\t' "$AUDIT/0.47.1/signatures.tsv" && pass "the re-registration is in the audit log" || fail "again audit" ""
bundle other1 "$tmp/set-0.47.1"
register "L3 other evidence for a registered version: refused" 3 "0.47.1 already has other compute evidence" 0.47.1 other1
grep -q "clear-compute-evidence 0.47.1" "$tmp/out" && pass "…and the refusal names the root step (clear-compute-evidence)" || fail "clear hint" "$(cat "$tmp/out")"
cmp -s "$STATE1" "$tmp/state1.before" && pass "…and the registered evidence is unchanged" || fail "state replaced" ""
cp "$tmp/good1/bundle.json" "$tmp/good1-ws.json"
printf '\n' >> "$tmp/good1/bundle.json"
register "L3 the same bundle with one byte more (not byte-identical): refused" 3 "already has other compute evidence" 0.47.1 good1
cp "$tmp/good1-ws.json" "$tmp/good1/bundle.json"
signs "the first evidence still decides: its daemon still signs" "$D1" u2 k2-daemon-linux-x86_64 0.47.1
# Each variant below is new evidence for 0.47.1: root clears the old one first.
clear1() { check "clear 0.47.1 for the next variant (admin)" 0 "compute evidence for 0.47.1 cleared" "$ADM" clear-compute-evidence 0.47.1; }
clear1
register "after root's clear, other evidence registers" 0 '"ok": true' 0.47.1 other1
clear1
bundle nobody "$tmp/set-0.47.1" build-a '{"no_body": true}' build-b '{"no_body": true}'
register "a receipt without its body text (an older daemon): canonical JSON, still verified" 0 '"ok": true' 0.47.1 nobody
clear1
bundle attag "$tmp/set-0.47.1" build-a "{\"src.commit\": \"$T\"}" build-b "{\"src.commit\": \"$T\"}"
edit_bundle attag 'b.pop("commit_object")'
register "built at the tag commit itself: no commit object needed" 0 '"ok": true' 0.47.1 attag
clear1
MS='["BUILD_GMAIL_CLIENT_ID", "BUILD_GMAIL_CLIENT_SECRET", "BUILD_MICROSOFT_CLIENT_ID"]'
bundle withms "$tmp/set-0.47.1" build-a "{\"secret_env\": $MS}" build-b "{\"secret_env\": $MS}"
register "the optional Microsoft client id from the vault too (both jobs)" 0 '"ok": true' 0.47.1 withms
clear1
bundle nopkgs "$tmp/set-0.47.1" build-a '{"plan.packages": null}' build-b '{"plan.packages": null}'
register "a plan without packages (a node without pkg-map installs the sys: needs itself)" 0 '"ok": true' 0.47.1 nopkgs
grep -q '"rust": "1.99.1"' "$tmp/out" && pass "the summary names the rust pin read from GitHub at the tag" || fail "rust in summary" "$(cat "$tmp/out")"

echo "== refused: the signature and the key =="
S2="$tmp/set-0.47.2"
bundle badsig "$S2" build-a '{"tamper": true}'
register "S3b-1 a bad signature (body edited after signing)" 3 "L1: the receipt's signature does not verify with node build-a's pinned key" 0.47.2 badsig
bundle rogue "$S2" rogue
register "S3b-2 the wrong key: an unpinned node" 3 "L1: the receipt is from node ${FP_R:0:16}…, which is not pinned" 0.47.2 rogue
bundle rogue2 "$S2" rogue "{\"fp\": \"$FP_A\"}"
register "S3b-2 the wrong key claiming a pinned node's fingerprint" 3 "does not verify with node build-a's pinned key" 0.47.2 rogue2
bundle rogue3 "$S2" build-a '{}' rogue
register "…and on the V1 side" 3 "V1: the receipt is from node ${FP_R:0:16}…" 0.47.2 rogue3
bundle ctl "$S2" build-a "{\"controller_fp\": \"$(printf 'ee%.0s' $(seq 32))\"}"
register "a job another controller sent" 3 "not this Mac's pinned controller" 0.47.2 ctl
bundle sigjunk "$S2"
edit_bundle sigjunk 'b["receipts"]["L1"]["signature"] = "bm90IGEgc2ln"'
register "a signature that is not DER" 3 "L1: the receipt's signature does not verify" 0.47.2 sigjunk

echo "== refused: the commit and the tree =="
bundle wrongtree "$S2" build-a "{\"src.tree\": \"$TT2\"}"
register "S3b-3 the wrong tree" 3 "L1: the job built tree ${TT2:0:12}, but v0.47.2's tree is ${TT:0:12}" 0.47.2 wrongtree
bundle wrongcommit "$S2" build-a '{}' build-b "{\"src.commit\": \"$C_BADTREE\"}"
register "S3b-3 the wrong commit (not the bundle's commit object)" 3 "V1: the job built commit ${C_BADTREE:0:12}, not the bundle's commit ${C:0:12}" 0.47.2 wrongcommit
bundle badparent "$S2" build-a "{\"src.commit\": \"$C_BADPARENT\"}" build-b "{\"src.commit\": \"$C_BADPARENT\"}"
register "S3b-3 a commit on another parent than the approved base" 3 "parent is ${T:0:12}, not the approved base ${B:0:12}" 0.47.2 badparent
bundle badctree "$S2" build-a "{\"src.commit\": \"$C_BADTREE\", \"src.tree\": \"$TT\"}" build-b "{\"src.commit\": \"$C_BADTREE\", \"src.tree\": \"$TT\"}"
register "S3b-3 a commit object whose tree is not the tag's" 3 "has tree ${TT2:0:12}, not v0.47.2's ${TT:0:12}" 0.47.2 badctree
bundle noobj "$S2"
edit_bundle noobj 'b.pop("commit_object")'
register "a preview commit with no commit object to bind it" 3 "the bundle has no commit object to bind it" 0.47.2 noobj
bundle fakeobj "$S2"
edit_bundle fakeobj 'import base64; o = base64.b64decode(b["commit_object"]); b["commit_object"] = base64.b64encode(o.replace(b"release preview", b"release previeX")).decode()'
register "an edited commit object (its hash no longer matches)" 3 "not the bundle's commit" 0.47.2 fakeobj
bundle dirty "$S2" build-a "{\"src.dirty_sha256\": \"$(printf 'd%.0s' $(seq 64))\"}"
register "uncommitted changes (--dirty)" 3 "ran uncommitted changes" 0.47.2 dirty

echo "== refused: what ran =="
bundle argv "$S2" build-a "{\"argv_sha256\": \"$(printf '0%.0s' $(seq 64))\"}"
register "another command than the release build" 3 "did not run the release build command (bash scripts/ci/build-linux-bins.sh x86_64)" 0.47.2 argv
bundle failed "$S2" build-a '{"exit": {"code": 1, "signal": null}}'
register "a job that exited 1" 3 "did not end done/exit 0" 0.47.2 failed
bundle cache "$S2" build-a '{"env_names": ["BUILD_COMMIT", "HOME", "K2_JOB_CACHE"]}'
register "a job with a --cache mount" 3 "ran with a --cache mount" 0.47.2 cache
bundle env "$S2" build-a '{"env_names": ["BUILD_COMMIT", "HOME", "RUSTFLAGS"]}'
register "a job with extra --env" 3 "env the release build doesn't set: RUSTFLAGS" 0.47.2 env
bundle placeholder "$S2" build-a '{"env_names": ["BUILD_COMMIT", "BUILD_OAUTH", "HOME"]}'
register "a placeholder OAuth build (BUILD_OAUTH)" 3 "env the release build doesn't set: BUILD_OAUTH" 0.47.2 placeholder

echo "== refused: the plan (S3b review H1) =="
bundle noplan "$S2" build-a '{"no_plan": true}'
register "H1 no plan in the evidence (an older daemon's receipt)" 3 "L1: the evidence has no job plan" 0.47.2 noplan
bundle plantamper "$S2" build-a '{"plan_tamper": {"cwd": "crates"}}'
register "H1 a plan that doesn't hash to the receipt's plan_digest" 3 "L1: the plan does not hash to the receipt's plan_digest" 0.47.2 plantamper
NEST='[{"path": "crates/k2-daemon", "project_key": "pk-evil", "remote_url": null, "commit": "'"$C_BADTREE"'"}]'
bundle nested "$S2" build-a "{\"plan.with\": $NEST, \"plan.src_path\": \"\"}" build-b "{\"plan.with\": $NEST, \"plan.src_path\": \"\"}"
register "H1 exploit: a --with repo nested at crates/k2-daemon, right argv and tree, both pinned nodes" 3 \
    "L1: the plan ships --with repos (crates/k2-daemon): they would lay other code into the build" 0.47.2 nested
bundle srcpath "$S2" build-a '{"plan.src_path": "k2"}'
register "H1 a --with layout (src_path) without repos" 3 "the plan has a --with layout (src_path 'k2')" 0.47.2 srcpath
bundle cwd "$S2" build-a '{"plan.cwd": "crates"}'
register "H1 a cwd" 3 "the plan runs in another folder (cwd 'crates')" 0.47.2 cwd
bundle notexcl "$S2" build-a '{"plan.exclusive": false}'
register "M4 a job that was not exclusive (other jobs could share its uid)" 3 "L1: the job was not exclusive" 0.47.2 notexcl
bundle notexclv1 "$S2" build-a '{}' build-b '{"plan.exclusive": false}'
register "M4 …V1 too" 3 "V1: the job was not exclusive" 0.47.2 notexclv1
bundle noexclfield "$S2" build-a '{"plan.exclusive": null}'
register "M4 a plan with no exclusive field" 3 "L1: the job was not exclusive" 0.47.2 noexclfield
bundle plancache "$S2" build-a '{"plan.cache": "target"}'
register "H1 a --cache in the plan" 3 "the plan mounts a --cache ('target')" 0.47.2 plancache
bundle pkgs "$S2" build-a '{"plan.packages": ["evil-tools", "pkg-config", "zlib1g-dev"]}'
register "H1 packages beyond the release needs" 3 "installs packages beyond the release needs: evil-tools" 0.47.2 pkgs
bundle needstable "$S2" build-a '{"plan.needs": ["rust@stable", "cmake@3", "sys:pkg-config", "sys:zlib1g-dev"]}'
register "H1 needs: rust@stable, not the pin" 3 "the plan needs rust@stable cmake@3" 0.47.2 needstable
bundle needextra "$S2" build-a '{"plan.needs": ["rust@1.99.1", "cmake@3", "sys:pkg-config", "sys:zlib1g-dev", "node@22"]}'
register "H1 needs: an extra tool" 3 "the release build needs rust@1.99.1 cmake@3 sys:pkg-config sys:zlib1g-dev" 0.47.2 needextra
bundle planenv "$S2" build-a "{\"plan.env\": {\"BUILD_COMMIT\": \"$C\", \"BUILD_TREE\": \"$TT\", \"BUILD_GMAIL_CLIENT_ID\": \"x\"}}"
register "H1 a free-form BUILD_GMAIL_* value in the plan's env" 3 "the plan sets env the release build doesn't: BUILD_GMAIL_CLIENT_ID" 0.47.2 planenv
bundle envval "$S2" build-a "{\"plan.env\": {\"BUILD_COMMIT\": \"$T\", \"BUILD_TREE\": \"$TT\"}}"
register "H1 BUILD_COMMIT is not the commit it ran" 3 "BUILD_COMMIT/BUILD_TREE are not the commit and tree it ran" 0.47.2 envval
bundle planarts "$S2" build-a '{"plan.artifacts": ["dist/*", "../*"]}'
register "H1 other artifact globs" 3 "the plan collects" 0.47.2 planarts
bundle plangpu "$S2" build-a '{"plan.gpu": {"kind": "any"}}'
register "H1 a GPU job (--gpu)" 3 "L1: the plan asks for a GPU (--gpu)" 0.47.2 plangpu
bundle plangpumem "$S2" build-a '{}' build-b '{"plan.gpu_mem": 4294967296}'
register "H1 …a GPU memory budget alone, on V1" 3 "V1: the plan asks for a GPU (--gpu)" 0.47.2 plangpumem
bundle planfield "$S2" build-a '{"plan.future_switch": 1}'
register "H1 a plan field the signer doesn't know" 3 "the plan has fields the signer doesn't know: future_switch" 0.47.2 planfield
bundle planargv "$S2" build-a '{"plan.argv": ["bash", "-c", "x"]}'
register "H1 the plan's command (argv) is not the release build" 3 "the plan's command is not the release build command" 0.47.2 planargv
bundle rustc "$S2" build-a '{"tools_used": {"rustc": "1.98.0"}}'
register "H1 the rustc that ran is not the tag's pin" 3 "L1: the job's rustc was 1.98.0, the tag pins 1.99.1" 0.47.2 rustc

echo "== refused: shared caches and the OAuth path (S3b review H2) =="
bundle warm "$S2" build-a '{"src.warmth": "warm", "src.slot": 1}'
register "H2 a build in a node's warm target slot" 3 "L1: the job built in a shared target dir (warmth 'warm')" 0.47.2 warm
bundle nowarmth "$S2" build-a '{"src.warmth": null}'
register "H2 no warmth said" 3 "built in a shared target dir (warmth None)" 0.47.2 nowarmth
bundle envmode "$S2" build-a '{"secret_env": [], "env_names": ["BUILD_COMMIT", "BUILD_GMAIL_CLIENT_ID", "BUILD_GMAIL_CLIENT_SECRET", "BUILD_TREE", "HOME"]}'
register "H2 an env-mode job (the OAuth values in --env)" 3 "env the release build doesn't set: BUILD_GMAIL_CLIENT_ID, BUILD_GMAIL_CLIENT_SECRET" 0.47.2 envmode
bundle nosecret "$S2" build-a '{"secret_env": []}'
register "H2 no vault secrets at all (not a secret job)" 3 "did not get the OAuth values from the vault (secret_env lacks BUILD_GMAIL_CLIENT_ID, BUILD_GMAIL_CLIENT_SECRET)" 0.47.2 nosecret
bundle onesecret "$S2" build-a '{"secret_env": ["BUILD_GMAIL_CLIENT_ID"]}'
register "H2 only part of the OAuth secrets" 3 "secret_env lacks BUILD_GMAIL_CLIENT_SECRET" 0.47.2 onesecret
bundle extrasecret "$S2" build-a '{"secret_env": ["BUILD_GMAIL_CLIENT_ID", "BUILD_GMAIL_CLIENT_SECRET", "BUILD_SIGNING_KEY"]}'
register "H2 a vault secret the build doesn't use" 3 "vault secrets the release build doesn't use: BUILD_SIGNING_KEY" 0.47.2 extrasecret
bundle secretmismatch "$S2" build-a '{"plan.secret_env": ["BUILD_GMAIL_CLIENT_ID", "BUILD_GMAIL_CLIENT_SECRET", "BUILD_MICROSOFT_CLIENT_ID"]}'
register "H2 the plan's secrets are not the receipt's" 3 "the plan's vault secrets are not the receipt's" 0.47.2 secretmismatch
bundle v1ms "$S2" build-a '{}' build-b "{\"secret_env\": $MS}"
register "V1 got other vault secrets than L1" 3 "V1 got other vault secrets than L1" 0.47.2 v1ms

echo "== refused: the V1 dual build =="
bundle nov1 "$S2" build-a '{}' none
register "S3b-5 no V1 receipt at all" 3 "no V1 receipt: the dual build on a second node is required" 0.47.2 nov1
bundle v1miss "$S2" build-a '{}' build-b '{"drop_art": ["k2-node-linux-x86_64"]}'
register "S3b-5 V1 did not build k2-node (missing V1 match)" 3 "V1 match missing: V1's receipt lists no k2-node-linux-x86_64" 0.47.2 v1miss
bundle v1diff "$S2" build-a '{}' build-b "{\"set_art\": {\"k2-root-helper-linux-x86_64\": \"$(printf 'f%.0s' $(seq 64))\"}}"
register "S3b-6 V1 mismatch on the root helper" 3 "V1 mismatch: k2-root-helper-linux-x86_64 differs between L1 on build-a" 0.47.2 v1diff
mkset 0.47.2 "$tmp/set-0.47.2-v1"
cp "$S2"/k2-root-helper-linux-x86_64 "$S2"/k2-node-linux-x86_64 "$tmp/set-0.47.2-v1/"
bundle v1engine "$S2" build-a '{}' build-b '{}' "$tmp/set-0.47.2-v1"
register "S3b-6 V1 mismatch on the App engine (other bytes)" 3 "V1 mismatch: k2-app-engine-linux-x86_64 differs" 0.47.2 v1engine
# H1 (review): the daemon is the file signed from compute, so V1 must have
# built it too. A pinned L1 that ships a trojaned daemon, while V1 (honest)
# builds the real one: everything else matches.
mkdir -p "$tmp/set-0.47.2-v1d"
cp "$S2"/* "$tmp/set-0.47.2-v1d/"
printf 'trojan' >> "$tmp/set-0.47.2-v1d/k2-daemon-linux-x86_64"
bundle v1daemon "$S2" build-a '{}' build-b '{}' "$tmp/set-0.47.2-v1d"
register "H1 V1 mismatch on the daemon (L1's daemon is not what V1 built): refused" 3 \
    "V1 mismatch: k2-daemon-linux-x86_64 differs between L1 on build-a" 0.47.2 v1daemon
bundle v1nodaemon "$S2" build-a '{}' build-b '{"drop_art": ["k2-daemon-linux-x86_64"]}'
register "H1 V1 did not build the daemon: refused" 3 "V1 match missing: V1's receipt lists no k2-daemon-linux-x86_64" 0.47.2 v1nodaemon
# k5-cli signs from compute too, so V1 must reproduce it byte for byte.
bundle v1k5 "$S2" build-a '{}' build-b "{\"set_art\": {\"k5-cli-linux-x86_64\": \"$(printf 'f%.0s' $(seq 64))\"}}"
register "V1 mismatch on k5-cli: refused" 3 "V1 mismatch: k5-cli-linux-x86_64 differs between L1 on build-a" 0.47.2 v1k5
bundle v1nok5 "$S2" build-a '{}' build-b '{"drop_art": ["k5-cli-linux-x86_64"]}'
register "V1 did not build k5-cli: refused" 3 "V1 match missing: V1's receipt lists no k5-cli-linux-x86_64" 0.47.2 v1nok5
bundle samenode "$S2" build-a '{}' build-a
register "V1 on the same node as L1" 3 "V1 ran on the same node as L1 (build-a)" 0.47.2 samenode

echo "== refused: old and replayed receipts =="
bundle old "$S2" build-a "{\"started_at\": $((NOW0 - 3600)), \"ended_at\": $((NOW0 - 1800))}"
register "S3b-7 an old receipt: the job started before this version's approval" 3 "L1: an old receipt: the job started" 0.47.2 old
bundle future "$S2" build-a "{\"ended_at\": $((NOW0 + 3600 + 4000))}"
register "a receipt that ends in the future" 3 "ends in the future" 0.47.2 future
# 0.47.3's session is as old as 0.47.1's, so only the registry can catch this.
cp "$tmp/good1/bundle.json" "$tmp/replay.json"; mkdir -p "$tmp/replay"; cp "$tmp/replay.json" "$tmp/replay/bundle.json"
register "S3b-7 a replayed receipt: 0.47.1's jobs offered for 0.47.3" 3 "a replayed receipt: it was registered for 0.47.1" 0.47.3 replay
grep -q $'\tREFUSED-COMPUTE-EVIDENCE\t' "$AUDIT/0.47.3/signatures.tsv" && pass "evidence refusals are in the signer's audit log" || fail "refusal audit" ""

echo "== refused at signing: the file's hash and the receipt's artifact list =="
S4="$tmp/set-0.47.4"
bundle good4 "$S4"
register "0.47.4's good bundle registers" 0 '"ok": true' 0.47.4 good4
mkset 0.47.4 "$tmp/other-0.47.4"
refuses "S3b-4 a hash mismatch: other bytes than L1's signed artifact" "$tmp/other-0.47.4/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.4 "are not L1's signed artifact"
IDENT4="https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v0.47.4"
python3 -I - "$FIX/attest" "$tmp/other-0.47.4/k2-daemon-linux-x86_64" "$IDENT4" "refs/tags/v0.47.4" "$T" <<'PY'
import hashlib, json, os, sys
d, f, ident, ref, commit = sys.argv[1:6]
sha = hashlib.sha256(open(f, "rb").read()).hexdigest()
json.dump([{"verificationResult": {"statement": {"subject": [{"name": os.path.basename(f), "digest": {"sha256": sha}}]},
            "signature": {"certificate": {"subjectAlternativeName": ident, "sourceRepositoryRef": ref, "sourceRepositoryDigest": commit}}}}],
          open(os.path.join(d, sha + ".json"), "w"))
PY
refuses "registered compute evidence decides: a GitHub attestation for other bytes doesn't get around it" "$tmp/other-0.47.4/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.4 "are not L1's signed artifact"
signs "0.47.4's own compute-built daemon signs" "$S4/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.4
refuses "other k5-cli bytes than L1's signed artifact" "$tmp/other-0.47.4/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.4 "are not L1's signed artifact"
# A compute build whose k5-cli carries another version (both nodes agree): the signer's byte check.
S3K="$tmp/set-0.47.3k"
MKSET_K5_VERSION=0.47.2 mkset 0.47.3 "$S3K"
bundle k5ver "$S3K"
register "0.47.3: a bundle whose k5-cli is marked 0.47.2 registers (the bytes are what L1 and V1 built)" 0 '"ok": true' 0.47.3 k5ver
refuses "…but that k5-cli does not sign: its mark is not the release's" "$S3K/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.3 "k5-cli-linux-x86_64: carries version 0.47.2, release is v0.47.3"
signs "…while the daemon from the same evidence does" "$S3K/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.3
S5="$tmp/set-0.47.5"
bundle noart "$S5" build-a '{"drop_art": ["k2-daemon-linux-x86_64"]}' build-b '{"drop_art": ["k2-daemon-linux-x86_64"]}'
register "S3b-8 a bundle whose receipts list no daemon: refused at registration (the daemon is dual-built)" 3 \
    "V1 match: L1's receipt lists no k2-daemon-linux-x86_64" 0.47.5 noart
bundle good5 "$S5"
register "0.47.5's good bundle registers" 0 '"ok": true' 0.47.5 good5
refuses "a bundle without L2/V2: the aarch64 daemon goes the GitHub way (attestation needed)" "$S5/k2-daemon-linux-aarch64" u2 k2-daemon-linux-aarch64 0.47.5 "no build attestation"

echo "== aarch64 from compute: L2 + V2 (cross-compiled with zig on x86_64 nodes) =="
S7="$tmp/set-0.47.7"
A7="$S7/k2-daemon-linux-aarch64"
bundle_arm armnov2 "$S7" '{}' '{}' none
register "L2 without V2: refused (the aarch64 dual build is required)" 3 "no V2 receipt: the dual build on a second node is required" 0.47.7 armnov2
bundle_arm armsame "$S7" '{}' '{}' build-b
register "V2 on L2's node: refused" 3 "V2 ran on the same node as L2 (build-b)" 0.47.7 armsame
bundle_arm armv2diff "$S7" '{}' "{\"set_art\": {\"k2-daemon-linux-aarch64\": \"$(printf 'c%.0s' $(seq 64))\"}}"
register "V2 mismatch on the aarch64 daemon: refused" 3 "V2 mismatch: k2-daemon-linux-aarch64 differs between L2 on build-b" 0.47.7 armv2diff
bundle_arm armv2node "$S7" '{}' '{"drop_art": ["k2-node-linux-aarch64"]}'
register "V2 did not build the aarch64 k2-node: refused" 3 "V2 match missing: V2's receipt lists no k2-node-linux-aarch64" 0.47.7 armv2node
bundle_arm armargv "$S7" "{\"argv_sha256\": \"$(printf '0%.0s' $(seq 64))\"}"
register "L2 ran another command: refused" 3 "L2: the job did not run the release build command (bash scripts/ci/build-linux-bins.sh aarch64)" 0.47.7 armargv
bundle_arm armneeds "$S7" '{"plan.needs": ["rust@1.99.1", "cmake@3", "sys:pkg-config", "sys:zlib1g-dev"]}'
register "L2's plan has the x86_64 needs (an explicit rust@): refused" 3 "the release build needs cmake@3 sys:pkg-config sys:zlib1g-dev" 0.47.7 armneeds
bundle_arm armzigneed "$S7" '{"plan.needs": ["cmake@3", "sys:pkg-config", "sys:zlib1g-dev", "zig@0.15.2"]}'
register "L2's plan installs zig from --needs (not the hash-pinned tarball): refused" 3 "the plan needs cmake@3 sys:pkg-config sys:zlib1g-dev zig@0.15.2" 0.47.7 armzigneed
bundle_arm armrustc "$S7" '{"tools_used": {"rustc": "1.98.0"}}'
register "L2's rustc is not the tag's pin (no rust@ need, still checked): refused" 3 "L2: the job's rustc was 1.98.0, the tag pins 1.99.1" 0.47.7 armrustc
bundle_arm armrogue "$S7" '{}' '{}' rogue
register "V2 from an unpinned node: refused" 3 "V2: the receipt is from node ${FP_R:0:16}…, which is not pinned" 0.47.7 armrogue
bundle_arm armexcl "$S7" '{"plan.exclusive": false}'
register "L2 not exclusive: refused" 3 "L2: the job was not exclusive" 0.47.7 armexcl

echo "== aarch64: the hash-pinned cross toolchain (Steward 11-11) =="
bundle_arm armnobi "$S7"
edit_bundle armnobi 'b.pop("build_info")'
register "c: no build-info.json in the evidence: refused" 3 "L2: the evidence has no build-info.json (the cross toolchain hashes)" 0.47.7 armnobi
bundle_arm armnobiv2 "$S7"
edit_bundle armnobiv2 'b["build_info"].pop("V2")'
register "c: V2's build-info.json missing: refused" 3 "V2: the evidence has no build-info.json" 0.47.7 armnobiv2
bundle_arm armbiedit "$S7"
edit_bundle armbiedit 'b["build_info"]["L2"] = b["build_info"]["L2"].replace(b["build_info"]["L2"][b["build_info"]["L2"].index("zig_tarball_sha256") + 22:][:8], "00000000")'
register "c: a build-info.json other than the receipt's: refused" 3 "L2: the evidence's build-info.json is not the one in its signed receipt" 0.47.7 armbiedit
for mode in none bad_zig bad_zb; do
    MKSET_CROSS="$mode" mkset 0.47.7 "$tmp/set-cross-$mode"
    bundle_arm "armcross-$mode" "$tmp/set-cross-$mode"
done
register "c: a receipt whose build-info has no cross toolchain hashes: refused" 3 "L2: build-info.json records no cross toolchain hashes" 0.47.7 armcross-none
register "c: zig from another tarball than the pin: refused" 3 "L2: zig tarball sha256 eeeeeeeeeeee… is not the policy's ${CROSS_ZIG:0:12}…" 0.47.7 armcross-bad_zig
register "c: cargo-zigbuild from another source than the pin: refused" 3 "L2: cargo-zigbuild crate sha256 eeeeeeeeeeee… is not the policy's ${CROSS_ZB:0:12}…" 0.47.7 armcross-bad_zb
bundle_arm armgood "$S7"
register "the good bundle with L2 and V2 registers" 0 '"ok": true' 0.47.7 armgood
grep -q '"arches": \["x86_64", "aarch64"\]' "$tmp/out" && grep -q '"L2": {' "$tmp/out" && grep -q '"V2": {' "$tmp/out" \
    && pass "the summary names both arches and the L2/V2 jobs" || fail "arm summary" "$(cat "$tmp/out")"
mkset 0.47.7 "$tmp/other-0.47.7"
refuses "other aarch64 bytes than L2's signed artifact: refused (before anything signs: one sha per asset)" "$tmp/other-0.47.7/k2-daemon-linux-aarch64" u2 k2-daemon-linux-aarch64 0.47.7 "are not L2's signed artifact"
refuses "the x86_64 daemon's bytes offered as aarch64: refused" "$S7/k2-daemon-linux-x86_64" u2 k2-daemon-linux-aarch64 0.47.7 "are not L2's signed artifact"
signs "the compute-built aarch64 daemon signs (u2)" "$A7" u2 k2-daemon-linux-aarch64 0.47.7
signs "…and u1 (the bridge)" "$A7" u1 k2-daemon-linux-aarch64 0.47.7
signs "the x86_64 daemon from the same evidence signs too" "$S7/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.7
refuses "the x86_64 k5-cli offered as aarch64: refused" "$S7/k5-cli-linux-x86_64" u2 k5-cli-linux-aarch64 0.47.7 "are not L2's signed artifact"
signs "the compute-built aarch64 k5-cli signs (u2)" "$S7/k5-cli-linux-aarch64" u2 k5-cli-linux-aarch64 0.47.7
signs "…and the x86_64 one" "$S7/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.7

echo "== N1: root never writes through a symlink the signing user planted =="
printf "root's file\n" > "$tmp/root-target"
mv "$AUDIT/0.47.5/signatures.tsv" "$tmp/audit.real"
ln -s "$tmp/root-target" "$AUDIT/0.47.5/signatures.tsv"
check "N1 an audit log symlinked to a root file: refused" 3 "a symlink is refused" "$ADM" clear-compute-evidence 0.47.5
[ "$(cat "$tmp/root-target")" = "root's file" ] && pass "…and the symlink's target is untouched" || fail "N1 target written" "$(cat "$tmp/root-target")"
[ -f "$TROOT/var/k2sign/state/compute/0.47.5.json" ] && pass "…and the evidence is still registered (the audit comes first)" || fail "N1 evidence removed" ""
rm "$AUDIT/0.47.5/signatures.tsv"; mv "$tmp/audit.real" "$AUDIT/0.47.5/signatures.tsv"
mv "$TROOT/var/k2sign/state/.lock" "$tmp/lock.real"
ln -s "$tmp/root-target" "$TROOT/var/k2sign/state/.lock"
check "N1 the shared lock symlinked to a root file: refused" 3 "a symlink is refused" "$ADM" clear-compute-evidence 0.47.5
[ "$(cat "$tmp/root-target")" = "root's file" ] && pass "…and its target is untouched" || fail "N1 lock target written" ""
rm "$TROOT/var/k2sign/state/.lock"; mv "$tmp/lock.real" "$TROOT/var/k2sign/state/.lock"
mkdir -p "$tmp/elsewhere"
mv "$AUDIT/0.47.5" "$tmp/auditdir.real"
ln -s "$tmp/elsewhere" "$AUDIT/0.47.5"
check "N1 an audit folder swapped for a symlink: refused" 3 "a symlink or not a folder" "$ADM" clear-compute-evidence 0.47.5
[ -z "$(ls -A "$tmp/elsewhere")" ] && pass "…and nothing was written in its target folder" || fail "N1 wrote into the target folder" "$(ls "$tmp/elsewhere")"
rm "$AUDIT/0.47.5"; mv "$tmp/auditdir.real" "$AUDIT/0.47.5"

echo "== L1: clear-compute-evidence (root) puts a version back on GitHub's path =="
check "L1 clear 0.47.5's compute evidence (admin, audited)" 0 "compute evidence for 0.47.5 cleared" "$ADM" clear-compute-evidence 0.47.5
grep -q $'\tCOMPUTE-EVIDENCE-CLEARED-BY-ADMIN\t' "$AUDIT/0.47.5/signatures.tsv" && pass "the clear is in the signer's audit log" || fail "clear audit" ""
refuses "after the clear, the x86 daemon goes the GitHub way (attestation needed)" "$S5/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.5 "no build attestation"
check "clearing again: nothing to clear" 3 "0.47.5 has no compute evidence registered" "$ADM" clear-compute-evidence 0.47.5
check "the release user can't clear (no signer verb)" 2 "verbs:" "$K" clear-compute-evidence 0.47.5
check "status after the clear: no compute evidence" 0 '"compute": null' "$K" status 0.47.5

echo "== the test switch for per-file evidence never reaches compute-evidence =="
K2SIGN_TEST_EVIDENCE=accept register "K2SIGN_TEST_EVIDENCE=accept: a bad bundle is still refused" 3 "does not verify" 0.47.2 badsig

echo "== the rust pin comes from GitHub at the tag =="
route "$REPOP/contents/rust-toolchain.toml?ref=$T" -
register "no rust-toolchain.toml at the tag: refused" 3 "v0.47.2 has no rust-toolchain.toml on GitHub" 0.47.2 good4
TWO_B64="$(printf '[toolchain]\nchannel = "1.99.1"\nchannel = "1.98.0"\n' | base64 | tr -d '\n')"
route "$REPOP/contents/rust-toolchain.toml?ref=$T" "{\"encoding\": \"base64\", \"content\": \"$TWO_B64\"}"
register "a rust-toolchain.toml with two channels: refused" 3 "pins 2 channels, want exactly 1" 0.47.2 good4
OLD_B64="$(printf '[toolchain]\nchannel = "1.98.0"\n' | base64 | tr -d '\n')"
route "$REPOP/contents/rust-toolchain.toml?ref=$T" "{\"encoding\": \"base64\", \"content\": \"$OLD_B64\"}"
register "the tag pins another Rust than the jobs built with: refused" 3 "the job's rustc was 1.99.1, the tag pins 1.98.0" 0.47.2 good4
release_routes 0.47.2

echo "== the brand (0.47.3): BUILD_BRAND_DIR + BUILD_BRAND_TREE in the plan =="
BK5="[\"brand/k5\", \"$BT_K5\"]"
check "compute-pins names the brand folders the signer takes (release.sh's pre-flight)" 0 '"brand_dirs": ["brand/k5"]' "$K" compute-pins
S10="$tmp/set-0.47.10"
bundle br_tree "$S10" build-a "{\"brand\": [\"brand/k5\", \"$BT_K2\"]}" build-b "{\"brand\": [\"brand/k5\", \"$BT_K2\"]}"
register "a plan whose brand tree is not the tag's brand/k5: refused" 3 "the plan builds brand/k5 at tree ${BT_K2:0:12}…, but v0.47.10's brand/k5 is ${BT_K5:0:12}…: not the tagged brand folder" 0.47.10 br_tree
bundle br_xy "$S10" build-a "{\"brand\": [\"brand/xy\", \"$BT_K5\"]}" build-b "{\"brand\": [\"brand/xy\", \"$BT_K5\"]}"
register "a brand folder the policy doesn't list: refused" 3 "L1: the plan builds brand folder 'brand/xy', which the policy's compute_brand_dirs (brand/k5) doesn't list" 0.47.10 br_xy
bundle br_alone "$S10" build-a "{\"plan.env\": {\"BUILD_COMMIT\": \"$C\", \"BUILD_TREE\": \"$TT\", \"BUILD_BRAND_DIR\": \"brand/k5\"}}"
register "BUILD_BRAND_DIR without its tree: refused" 3 "L1: the plan names BUILD_BRAND_DIR alone" 0.47.10 br_alone
bundle br_mixed "$S10" build-a "{\"brand\": $BK5}"
register "L1 brand k5, V1 brand k2: refused (one release, one brand)" 3 "the jobs build different brands (L1 brand/k5; V1 brand k2)" 0.47.10 br_mixed
bundle br_badtree "$S10" build-a "{\"brand\": [\"brand/k5\", \"nothex\"]}" build-b "{\"brand\": [\"brand/k5\", \"nothex\"]}"
register "a BUILD_BRAND_TREE that isn't a git id: refused" 3 "is not a git tree id" 0.47.10 br_badtree
route "$REPOP/contents/brand?ref=$T" "[{\"name\": \"k2\", \"type\": \"dir\", \"sha\": \"$BT_K2\"}]"
bundle br_gone "$S10" build-a "{\"brand\": $BK5}" build-b "{\"brand\": $BK5}"
register "the tag has no brand/k5 on GitHub: refused" 3 "v0.47.10 has no brand/k5 folder on GitHub" 0.47.10 br_gone
release_routes 0.47.10
bundle br_ok "$S10" build-a "{\"brand\": $BK5}" build-b "{\"brand\": $BK5}"
register "brand/k5 at the tag's tree, both jobs: registers" 0 '"ok": true' 0.47.10 br_ok
grep -q "\"brand\": {\"dir\": \"brand/k5\", \"id\": \"k5\", \"tree\": \"$BT_K5\"}" "$tmp/out" && pass "…and the summary records the brand" || fail "brand summary" "$(cat "$tmp/out")"
signs "a K5_BRAND_MARK=k5 daemon from a brand/k5 build signs (u2)" "$S10/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.10
signs "…and its k5-cli" "$S10/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.10
S11K2="$tmp/set-0.47.11-k2"
bundle br_k2bytes "$S11K2" build-a "{\"brand\": $BK5}" build-b "{\"brand\": $BK5}"
register "a brand/k5 plan whose files are K2-marked: registers (the bytes are checked at signing)" 0 '"ok": true' 0.47.11 br_k2bytes
refuses "…but its K2-marked daemon is refused (0.47.0-0.47.2's bug)" "$S11K2/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.11 "carries K5_BRAND_MARK=k2, but its build was brand k5 (brand/k5): not signing"
refuses "…and its K2-marked k5-cli" "$S11K2/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.11 "carries K5_BRAND_MARK=k2, but its build was brand k5"
S12="$tmp/set-0.47.12"
bundle br_k5noplan "$S12"
register "a K5 release (its approval names K5.app.tar.gz) built without a brand: refused" 3 "this release is K5 (its approval names K5's Mac app), but the compute builds are brand k2 (no BUILD_BRAND_DIR): their Linux binaries would carry K5_BRAND_MARK=k2" 0.47.12 br_k5noplan
bundle br_k5ok "$S12" build-a "{\"brand\": $BK5}" build-b "{\"brand\": $BK5}"
register "the K5 release built as brand/k5: registers" 0 '"ok": true' 0.47.12 br_k5ok
signs "…and its K5-marked daemon signs" "$S12/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.12
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' && pass "the policy refuses a compute_brand_dirs entry that isn't brand/<id>, brand/k2, or one twice" || fail "brand policy checks"
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_brand", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
for bad in ("brand/k2", "../x", "brand/K5", "brand/k5 brand/k5", "brand/a/b"):
    ok = all(m.BRAND_DIR_RE.match(b) and b != "brand/k2" for b in bad.split()) and len(set(bad.split())) == len(bad.split())
    assert not ok, bad
assert m.BRAND_DIR_RE.match("brand/k5") and m.BRAND_DIR_RE.match("brand/k5-preview")
assert set(m.COMPUTE_BRAND_ENV) <= set(m.COMPUTE_PLAN_ENV)
assert m.POLICY_DEFAULTS["compute_brand_dirs"] == ""
PY
echo "== the CPU hints K2 adds to every job's env (CE-15): thread counts only, exactly as K2 sets them =="
S14="$tmp/set-0.47.14"
# hinted <name> <L1's hints JSON> [L1's cpu_millis, 8000 by default; null: no --cpus]
# [more L1 overrides]: L1 as given; V1 as our own daemon sends a release job with --cpus 8.
GOOD_HINTS='{"CARGO_BUILD_JOBS": "8", "NEXTEST_TEST_THREADS": "8", "OMP_NUM_THREADS": "8", "RUST_TEST_THREADS": "8"}'
hinted() {
    local lim="\"plan.limits\": {\"max_secs\": 7200, \"cpu_millis\": ${3:-8000}}"
    bundle "$1" "$S14" build-a "{\"brand\": $BK5, $lim, \"hints\": $2${4:+, $4}}" \
        build-b "{\"brand\": $BK5, \"plan.limits\": {\"max_secs\": 7200, \"cpu_millis\": 8000}, \"hints\": $GOOD_HINTS}"
}
four() { # <value as JSON>: the four hints a 0.47.5 daemon set, all with it
    printf '{"CARGO_BUILD_JOBS": %s, "NEXTEST_TEST_THREADS": %s, "OMP_NUM_THREADS": %s, "RUST_TEST_THREADS": %s}' "$1" "$1" "$1" "$1"
}
i=0
for h in CARGO_BUILD_JOBS NEXTEST_TEST_THREADS OMP_NUM_THREADS RUST_TEST_THREADS; do
    i=$((i + 1))
    hinted "hint_alone$i" "{\"$h\": \"8\"}"
    register "$h alone: refused (K2 sets all three, or all four as a 0.47.5 daemon did)" 3 "L1: the plan sets $h without " 0.47.14 "hint_alone$i"
    hinted "hint_rcpt$i" '{}' 8000 "\"env_names\": [\"BUILD_COMMIT\", \"BUILD_TREE\", \"HOME\", \"$h\"]"
    register "$h in the receipt, not in the plan: refused" 3 "L1: the job ran with $h, which its plan doesn't set" 0.47.14 "hint_rcpt$i"
    hinted "hint_differs$i" "$(printf '%s' "$GOOD_HINTS" | sed "s/\"$h\": \"8\"/\"$h\": \"4\"/")"
    register "$h with another number than the other three: refused" 3 "differ: K2 sets every CPU hint to the job's CPUs" 0.47.14 "hint_differs$i"
    grep -q "$h" "$tmp/out" && pass "…and the refusal names $h" || fail "hint differs names $h" "$(cat "$tmp/out")"
done
for h in RUSTFLAGS RUSTC_WRAPPER MAKEFLAGS; do
    hinted "hint_fifth$h" "$(printf '%s' "$GOOD_HINTS" | sed "s/}/, \"$h\": \"8\"}/")"
    register "a fifth name, $h, beside the four (plan and receipt): refused" 3 "L1: the job ran with env the release build doesn't set: $h" 0.47.14 "hint_fifth$h"
    hinted "hint_fifthp$h" "$GOOD_HINTS" 8000 "\"plan.env\": {\"BUILD_COMMIT\": \"$C\", \"BUILD_TREE\": \"$TT\", \"$h\": \"8\"}"
    register "…and $h in the plan alone: refused" 3 "L1: the plan sets env the release build doesn't: $h" 0.47.14 "hint_fifthp$h"
done
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' && pass "check_cpu_hints: the four as a 0.47.5 K2 set them and the three a 0.47.6 K2 sets pass, with --cpus, without, and rounded up; every other value is refused by name and never shown" || fail "cpu hint unit"
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_hints", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
H = m.COMPUTE_CPU_HINTS
def run(value, plan, names=H):
    env = {k: value for k in H}
    m.check_cpu_hints("L1", plan, env, names)
def refused(*a):
    try:
        run(*a)
    except m.Refused as e:
        return str(e)
    raise AssertionError("not refused: %r" % (a,))
for value, plan in (("1", {}), ("512", {}), ("8", {"limits": {"cpu_millis": None}}), ("8", {"limits": {"cpu_millis": 8000}}),
                    ("4", {"limits": {"cpu_millis": 3500}}), ("1", {"limits": {"cpu_millis": 0}}), ("512", {"limits": {"cpu_millis": 512000}})):
    run(value, plan)
m.check_cpu_hints("L1", {"limits": {"cpu_millis": 8000}}, {}, ["HOME"])   # no hints at all: an older daemon
# 0.47.6: the three a daemon sets now (no CARGO_BUILD_JOBS) pass, plan and receipt alike,
# from a node whose receipt lists the hints it set (K2_JOB_CPUS); the four pass from either node.
NOW = m.COMPUTE_CPU_HINTS_NOW
MARK = m.COMPUTE_NODE_HINTS_MARK
assert MARK == "K2_JOB_CPUS"
m.check_cpu_hints("L1", {"limits": {"cpu_millis": 8000}}, {k: "8" for k in NOW}, list(NOW) + ["HOME", MARK])
m.check_cpu_hints("L1", {"limits": {"cpu_millis": 8000}}, {k: "8" for k in H}, list(H) + ["HOME", MARK])
m.check_cpu_hints("L1", {"limits": {"cpu_millis": 8000}}, {k: "8" for k in H}, list(H) + ["HOME"])
# A new controller's three on an older node: its receipt lists the plan's names only (NODE_SET_VARS
# + plan keys, what a 0.47.5 k2-node writes), while the node set CARGO_BUILD_JOBS unseen: refused.
try:
    m.check_cpu_hints("V1", {"limits": {"cpu_millis": 8000}}, {k: "8" for k in NOW}, sorted(list(NOW) + ["HOME", "PATH", "BUILD_COMMIT", "BUILD_TREE"]))
    raise AssertionError("an older node's three-hint receipt passed")
except m.Refused as e:
    assert str(e).startswith("V1: the plan leaves CARGO_BUILD_JOBS to the node, and its receipt doesn't list the hints the node set (K2_JOB_CPUS)"), e
try:
    m.check_cpu_hints("L1", {"limits": {"cpu_millis": 8000}}, {k: "8" for k in NOW}, list(NOW) + ["CARGO_BUILD_JOBS", MARK])
    raise AssertionError("a CARGO_BUILD_JOBS the plan doesn't set passed")
except m.Refused as e:
    assert str(e) == "L1: the job ran with CARGO_BUILD_JOBS, which its plan doesn't set", e
for drop in NOW:
    try:
        m.check_cpu_hints("L1", {}, {k: "8" for k in H if k != drop}, [k for k in H if k != drop])
        raise AssertionError("without %s passed" % drop)
    except m.Refused as e:
        assert "without %s" % drop in str(e), e
for v in ("8; rm", "08", "-1", "+8", "0", "513", "1000", "", " 8", "8 ", "8\n", "8.0", "0x8", "\u0668", "\uff18", 8, 8.0, True, None, ["8"]):
    msg = refused(v, {})
    assert msg == "L1: the plan's %s is not a plain number from 1 to 512" % H[0], msg
for millis in (7000, 8001, 4000, 0, -8000, "8000", True, [8000]):
    assert "is not the job's CPUs" in refused("8", {"limits": {"cpu_millis": millis}}), millis
PY
i=0
for v in '"8; rm"' '"08"' '"-1"' '"0"' '"513"' '""' '" 8"' '"8\n"' 8; do
    i=$((i + 1))
    hinted "hint_bad$i" "$(four "$v")" null
    register "the four CPU hints as $v: refused" 3 "L1: the plan's CARGO_BUILD_JOBS is not a plain number from 1 to 512" 0.47.14 "hint_bad$i"
done
hinted hint_lim "$(four '"16"')" 8000
register "the four at 16 on a job with --cpus 8: refused" 3 "L1: the plan's CARGO_BUILD_JOBS is not the job's CPUs (its limits' cpu_millis)" 0.47.14 hint_lim
THREE='{"NEXTEST_TEST_THREADS": "8", "OMP_NUM_THREADS": "8", "RUST_TEST_THREADS": "8"}'
LIM8='"plan.limits": {"max_secs": 7200, "cpu_millis": 8000}'
# 0.47.6 rollout, both directions: a new controller's three hints need every release node (builder
# and verifier) to be a 0.47.6+ k2-node, whose receipt lists the hints it set (K2_JOB_CPUS).
bundle hint_old3 "$S14" build-a "{\"brand\": $BK5, $LIM8, \"hints\": $THREE}" build-b "{\"brand\": $BK5, $LIM8, \"hints\": $THREE}"
register "the three hints on 0.47.5 nodes (they set CARGO_BUILD_JOBS unrecorded): refused" 3 "L1: the plan leaves CARGO_BUILD_JOBS to the node, and its receipt doesn't list the hints the node set (K2_JOB_CPUS)" 0.47.14 hint_old3
bundle hint_oldv "$S14" build-a "{\"brand\": $BK5, $LIM8, \"hints\": $THREE, \"node_hints\": [\"K2_JOB_CPUS\"]}" build-b "{\"brand\": $BK5, $LIM8, \"hints\": $THREE}"
register "…and with one old verifier (V1 on a 0.47.5 node): refused, naming V1" 3 "V1: the plan leaves CARGO_BUILD_JOBS to the node" 0.47.14 hint_oldv
bundle hint_ok3 "$S14" build-a "{\"brand\": $BK5, $LIM8, \"hints\": $THREE, \"node_hints\": [\"K2_JOB_CPUS\"]}" build-b "{\"brand\": $BK5, $LIM8, \"hints\": $THREE, \"node_hints\": [\"K2_JOB_CPUS\"]}"
register "a release job as a 0.47.6 daemon sends it to 0.47.6 nodes (the three hints at 8, K2_JOB_CPUS in both receipts): registers" 0 '"ok": true' 0.47.14 hint_ok3
check "clear 0.47.14 for the next variant (admin)" 0 "compute evidence for 0.47.14 cleared" "$ADM" clear-compute-evidence 0.47.14
hinted hint_ok "$GOOD_HINTS"
register "a release job as a 0.47.5 daemon sent it (--cpus 8, the brand and the four hints at 8): registers" 0 '"ok": true' 0.47.14 hint_ok
signs "…and its daemon signs" "$S14/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.14

echo "== the version decides the brand (0.47.0+ is K5), not the session's asset list =="
S13K2="$tmp/set-0.47.13-k2"
bundle br_lonly "$S13K2"
register "a Linux-only session, a brand-k2 build: the evidence registers (no Mac app in the approval)" 0 '"ok": true' 0.47.13 br_lonly
refuses "…but k2sign refuses its K2-marked daemon: 0.47.13 is K5 by version" "$S13K2/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.13 \
    "carries K5_BRAND_MARK=k2, but 0.47.13 is K5 (0.47.0 and above): every daemon and k5-cli carries K5_BRAND_MARK=k5: not signing"
refuses "…and with U1 too" "$S13K2/k2-daemon-linux-x86_64" u1 k2-daemon-linux-x86_64 0.47.13 "carries K5_BRAND_MARK=k2, but 0.47.13 is K5"
refuses "…and its K2-marked k5-cli" "$S13K2/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.13 "carries K5_BRAND_MARK=k2, but 0.47.13 is K5"
check "clear 0.47.13 for the K5-marked build (admin)" 0 "compute evidence for 0.47.13 cleared" "$ADM" clear-compute-evidence 0.47.13
bundle br_lonly5 "$tmp/set-0.47.13"
register "the same Linux-only session, a K5-marked build: registers" 0 '"ok": true' 0.47.13 br_lonly5
signs "…and its K5-marked daemon signs" "$tmp/set-0.47.13/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.13
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" "$S13K2/k2-daemon-linux-x86_64" "$tmp/set-0.47.13/k2-daemon-linux-x86_64" <<'PY' \
    && pass "version_brand: k5 from 0.47.0, none before; the rule covers the Linux daemons, k5-cli and the macOS daemons; the test mode never skips it" || fail "version brand unit"
import importlib.util, inspect, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_vb", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
assert m.version_brand("0.47.0") == "k5" and m.version_brand("0.47.13") == "k5" and m.version_brand("1.0.0") == "k5"
assert m.version_brand("0.46.20") is None and m.version_brand("(rehearsal)") is None
assert m.VERSION_BRAND_ASSETS == {"k2-daemon-linux-x86_64", "k2-daemon-linux-aarch64", "k5-cli-linux-x86_64",
                                  "k5-cli-linux-aarch64", "k2-daemon-macos-aarch64", "k2-daemon-macos-x86_64"}
for a in ("k2-daemon-linux-x86_64", "k2-daemon-macos-aarch64"):
    try:
        m.version_brand_check(a, "0.47.13", sys.argv[2])
    except m.Refused:
        pass
    else:
        raise AssertionError("a K2-marked %s passed at 0.47.13" % a)
m.version_brand_check("k2-daemon-linux-x86_64", "0.47.13", sys.argv[3])
m.version_brand_check("k2-daemon-linux-x86_64", "0.46.20", sys.argv[2])   # K2's own: no rule
src = inspect.getsource(m.check_evidence)
assert src.index("version_brand_check") < src.index("return None"), "the test mode must not skip the brand rule"
assert src.rstrip().endswith("version_brand_check(asset, version, path)")
PY
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" "$TROOT/usr/local/etc/k2sign/policy" "$tmp/set-0.47.11-k2/k2-daemon-linux-x86_64" "$S12/k2-daemon-linux-x86_64" <<'PY' \
    && pass "the GitHub path too: a K5 approval's Linux file must carry K5_BRAND_MARK=k5 (session_brand + linux_brand_check in linux_evidence)" || fail "github-path brand"
import importlib.util, inspect, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_gh_brand", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
class Ctx: etc = sys.argv[2].rsplit("/", 1)[0]
pol = m.load_policy(Ctx())
assert m.session_brand(pol, {"assets": ["K5.app.tar.gz", "k2-daemon-linux-x86_64"]}) == "k5"
assert m.session_brand(pol, {"assets": ["K5_x64.app.tar.gz"]}) == "k5"
assert m.session_brand(pol, {"assets": ["K2.app.tar.gz", "k2-daemon-linux-x86_64"]}) is None
assert m.session_brand(pol, None) is None
try:
    m.linux_brand_check("k2-daemon-linux-x86_64", sys.argv[3], "k5", "this release is K5")
except m.Refused as e:
    assert "carries K5_BRAND_MARK=k2, but this release is K5: not signing" in str(e), str(e)
else:
    raise AssertionError("a K2-marked daemon passed")
m.linux_brand_check("k2-daemon-linux-x86_64", sys.argv[4], "k5", "x")
src = inspect.getsource(m.linux_evidence)
assert src.index("linux_brand_check") < src.index("check_attestation")
PY

echo "== no session, no evidence =="
bundle nosess "$tmp/set-0.47.1"
register "a version with no approved session" 3 "no approved signing session for 0.47.9" 0.47.9 nosess

echo "== release side: sign-daemon.sh --dry under K2_SIGNER=k2sign (verdict dir → bundle → signer) =="
export K2_UPDATER_SRC_ROOT="$TREE" K2_RELEASE_AUDIT_DIR="$tmp/home-audit" HOME="$tmp/home" K2_SIGNER=k2sign K2_SIGN_SOURCE_DIR="$G"
# 0.47.x is K5: sign-daemon.sh's brand mark gate wants brand/k5 (mkset marks the files k5).
export K2_BRAND_DIR=brand/k5
mkdir -p "$HOME"
V6=0.47.6 S6="$tmp/set-0.47.6"
cat > "$tmp/WHATS_NEW.md" <<MD
## $V6 — Test
- a line
MD
ARTS='    "macos-aarch64": {
      "url": "https://github.com/Alakazam-211/K2/releases/download/v0.47.6/k2-daemon-macos-aarch64",
      "sig": "https://github.com/Alakazam-211/K2/releases/download/v0.47.6/k2-daemon-macos-aarch64.sig",
      "sha256": "abc"
    }'
bash -c "source '$REPO/scripts/daemon-manifest.sh'; k2_daemon_manifest $V6 2026-11-06T00:00:00Z '$ARTS' '$tmp/WHATS_NEW.md'" > "$tmp/daemon-latest.json"
# The audit dir release.sh keeps: L1/V1 receipts (+ the verdict the early check reads).
bundle audit6 "$S6"
python3 -I - "$S6" "$tmp/audit6" <<'PY'
import hashlib, json, os, sys
d, out = sys.argv[1:3]
files = {"dist/" + n: {"sha256": hashlib.sha256(open(os.path.join(d, n), "rb").read()).hexdigest(), "bytes": 1}
         for n in sorted(os.listdir(d)) if n.startswith(("k2-daemon-linux-", "k5-cli-linux-")) and not n.endswith(".sha256")}
json.dump({"label": "L1", "ok": True, "files": files, "problems": []}, open(os.path.join(out, "L1.verdict.json"), "w"))
PY
for f in "$S6/k2-daemon-linux-aarch64" "$S6/k5-cli-linux-aarch64"; do
python3 -I - "$FIX/attest" "$f" "https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V6" "refs/tags/v$V6" "$T" <<'PY'
import hashlib, json, os, sys
d, f, ident, ref, commit = sys.argv[1:6]
sha = hashlib.sha256(open(f, "rb").read()).hexdigest()
json.dump([{"verificationResult": {"statement": {"subject": [{"name": os.path.basename(f), "digest": {"sha256": sha}}]},
            "signature": {"certificate": {"subjectAlternativeName": ident, "sourceRepositoryRef": ref, "sourceRepositoryDigest": commit}}}}],
          open(os.path.join(d, sha + ".json"), "w"))
PY
done
# A bad verdict dir first: V1's receipt edited (a mismatch): nothing is signed.
cp -R "$tmp/audit6" "$tmp/audit6-bad"
mkrcpt "$tmp/audit6-bad/V1/receipt.json" build-b "$S6" "{\"set_art\": {\"k2-node-linux-x86_64\": \"$(printf 'a%.0s' $(seq 64))\"}}"
rc=0
bash "$REPO/scripts/sign-daemon.sh" "$V6" --dry --from-dir "$S6" --compute-verdict "$tmp/audit6-bad" \
    --manifest "$tmp/daemon-latest.json" --out "$tmp/sd-bad" > "$tmp/sd-bad.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] && grep -q "V1 mismatch: k2-node-linux-x86_64" "$tmp/sd-bad.log" && grep -q "refused the K2 Compute evidence" "$tmp/sd-bad.log" \
    && ! ls "$tmp/sd-bad"/*.sig >/dev/null 2>&1; then
    pass "sign-daemon.sh stops at a bad V1 receipt: the signer refuses, nothing is signed"
else
    fail "sign-daemon bad verdict" "rc=$rc $(tail -5 "$tmp/sd-bad.log")"
fi
rc=0
bash "$REPO/scripts/sign-daemon.sh" "$V6" --dry --from-dir "$S6" --compute-verdict "$tmp/audit6" \
    --manifest "$tmp/daemon-latest.json" --out "$tmp/sd" > "$tmp/sd.log" 2>&1 || rc=$?
if [ "$rc" = 0 ]; then pass "sign-daemon.sh --dry signs the compute-built x86 daemon through the signer (and aarch64 the GitHub way)"; else fail "sign-daemon dry" "rc=$rc $(tail -15 "$tmp/sd.log")"; fi
grep -q "registered the K2 Compute evidence for $V6" "$tmp/sd.log" && pass "…after the signer registered the evidence itself" || fail "registration line" "$(cat "$tmp/sd.log")"
[ -s "$tmp/audit6/k2sign-compute-evidence.json" ] && pass "the signer's answer is kept in the audit dir" || fail "audit copy" ""
bash -c 'source "$1"; k2u_verify_u2 "$2" "$3" k2-daemon-linux-x86_64 "$4"' _ "$TREE/scripts/lib/sign-updater.sh" "$S6/k2-daemon-linux-x86_64" "$tmp/sd/k2-daemon-linux-x86_64.sig2" "$V6" \
    && pass "the x86 .sig2 verifies the way 0.46.6+ installs check" || fail "x86 sig2" ""
for a in x86_64 aarch64; do
    bash -c 'source "$1"; k2u_verify_u2 "$2" "$3" "k5-cli-linux-$5" "$4"' _ "$TREE/scripts/lib/sign-updater.sh" "$S6/k5-cli-linux-$a" "$tmp/sd/k5-cli-linux-$a.sig2" "$V6" "$a" \
        && pass "k5-cli-linux-$a.sig2 (signer, U2) verifies the way install-daemon.sh checks" || fail "k5 $a sig2" ""
    [ ! -e "$tmp/sd/k5-cli-linux-$a.sig" ] && pass "k5-cli-linux-$a: no U1 signature" || fail "k5 $a u1" ""
done
grep -q "\"sha256\": \"$(shasum -a 256 "$S6/k2-daemon-linux-x86_64" | awk '{print $1}')\"" "$tmp/sd/daemon-latest.json" \
    && pass "daemon-latest.json lists the compute-built x86 daemon" || fail "manifest" "$(cat "$tmp/sd/daemon-latest.json")"
V8=0.47.8 S8="$tmp/set-0.47.8"
printf '## %s — Test\n- a line\n' "$V8" > "$tmp/WHATS_NEW8.md"
bash -c "source '$REPO/scripts/daemon-manifest.sh'; k2_daemon_manifest $V8 2026-11-06T00:00:00Z '$(printf '%s' "$ARTS" | sed "s/0.47.6/$V8/g")' '$tmp/WHATS_NEW8.md'" > "$tmp/daemon-latest8.json"
bundle_arm audit8 "$S8"
python3 -I - "$S8" "$tmp/audit8" <<'PY'
import hashlib, json, os, sys
d, out = sys.argv[1:3]
for label, arch in (("L1", "x86_64"), ("L2", "aarch64")):
    files = {"dist/" + n: {"sha256": hashlib.sha256(open(os.path.join(d, n), "rb").read()).hexdigest(), "bytes": 1}
             for n in ("k2-daemon-linux-" + arch, "k5-cli-linux-" + arch)}
    json.dump({"label": label, "ok": True, "files": files, "problems": []}, open(os.path.join(out, label + ".verdict.json"), "w"))
PY
rc=0
bash "$REPO/scripts/sign-daemon.sh" "$V8" --dry --from-dir "$S8" --compute-verdict "$tmp/audit8" \
    --manifest "$tmp/daemon-latest8.json" --out "$tmp/sd8" > "$tmp/sd8.log" 2>&1 || rc=$?
[ "$rc" = 0 ] && pass "sign-daemon.sh --dry signs BOTH compute-built daemons through the signer (L2/V2 in the bundle)" || fail "sign-daemon dry arm" "rc=$rc $(tail -15 "$tmp/sd8.log")"
grep -q '"L2": {' "$tmp/audit8/k2sign-compute-evidence.json" && pass "…the signer registered L2 and V2 too" || fail "arm registration" "$(cat "$tmp/audit8/k2sign-compute-evidence.json")"
bash -c 'source "$1"; k2u_verify_u2 "$2" "$3" k2-daemon-linux-aarch64 "$4"' _ "$TREE/scripts/lib/sign-updater.sh" "$S8/k2-daemon-linux-aarch64" "$tmp/sd8/k2-daemon-linux-aarch64.sig2" "$V8" \
    && pass "the aarch64 .sig2 verifies the way 0.46.6+ installs check" || fail "arm sig2" ""
bash -c 'source "$1"; k2u_verify_u2 "$2" "$3" k5-cli-linux-aarch64 "$4"' _ "$TREE/scripts/lib/sign-updater.sh" "$S8/k5-cli-linux-aarch64" "$tmp/sd8/k5-cli-linux-aarch64.sig2" "$V8" \
    && pass "the compute-built aarch64 k5-cli .sig2 verifies the way install-daemon.sh checks" || fail "arm k5 sig2" ""
unset K2_SIGNER K2_SIGN_SOURCE_DIR

echo "== the policy: every compute asset is dual-built (review H1) =="
POL="$TROOT/usr/local/etc/k2sign/policy"
cp "$POL" "$tmp/policy.bak"
python3 -I - "$POL" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s, n = re.subn(r"^(compute_dual_names = .*) k2-daemon-linux-x86_64$", r"\1", s, flags=re.M)
assert n == 1, "the policy's compute_dual_names has no daemon to drop"
open(p, "w").write(s)
PY
check "repin the edited policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
register "a policy whose compute asset is not dual-built does not load" 3 \
    "policy: compute asset k2-daemon-linux-x86_64 is not in compute_dual_names" 0.47.4 good4
refuses "…and nothing signs under it" "$S4/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.4 "is not in compute_dual_names"
cp "$tmp/policy.bak" "$POL"
python3 -I - "$POL" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s, n = re.subn(r"^(compute_dual_names_aarch64 = .*) k2-daemon-linux-aarch64$", r"\1", s, flags=re.M)
assert n == 1, "the policy's compute_dual_names_aarch64 has no daemon to drop"
open(p, "w").write(s)
PY
check "repin the edited policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
refuses "a policy whose aarch64 compute asset is not dual-built does not load" "$A7" u2 k2-daemon-linux-aarch64 0.47.7 \
    "policy: compute asset k2-daemon-linux-aarch64 is not in compute_dual_names_aarch64"
cp "$tmp/policy.bak" "$POL"
python3 -I - "$POL" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s, n = re.subn(r"^(compute_dual_names = .*) k5-cli-linux-x86_64 (.*)$", r"\1 \2", s, flags=re.M)
assert n == 1, "the policy's compute_dual_names has no k5-cli to drop"
open(p, "w").write(s)
PY
check "repin the edited policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
refuses "a policy whose k5-cli is not dual-built does not load" "$S4/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.4 \
    "policy: compute asset k5-cli-linux-x86_64 is not in compute_dual_names"
cp "$tmp/policy.bak" "$POL"
python3 -I - "$POL" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s, n = re.subn(r"^(compute_assets = .*)$", r"\1 k2-node-linux-x86_64", s, flags=re.M)
assert n == 1
open(p, "w").write(s)
PY
check "repin the edited policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
refuses "a compute asset other than the daemons and k5-cli: the policy does not load" "$S4/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.4 \
    "policy: compute_assets may list only the Linux daemons and k5-cli (not k2-node-linux-x86_64)"
cp "$tmp/policy.bak" "$POL"
check "repin the reviewed policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
signs "the reviewed policy back: 0.47.4's daemon signs again" "$S4/k2-daemon-linux-x86_64" u2 k2-daemon-linux-x86_64 0.47.4
signs "…and its k5-cli" "$S4/k5-cli-linux-x86_64" u2 k5-cli-linux-x86_64 0.47.4

python3 -I - "$POL" <<'PY'
import re, sys
p = sys.argv[1]; s = open(p).read()
s, n = re.subn(r"^(compute_aarch64_zig_sha256 = ).*$", r"\1not-a-hash", s, flags=re.M)
assert n == 1
open(p, "w").write(s)
PY
check "repin the edited policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin
refuses "c: a policy without a 64-hex zig pin does not load" "$A7" u2 k2-daemon-linux-aarch64 0.47.7 "policy: compute_aarch64_zig_sha256 must be a sha256"
cp "$tmp/policy.bak" "$POL"
check "repin the reviewed policy (admin)" 0 "pins.sha256 rewritten" "$ADM" repin

echo "== policy drift =="
python3 -I - "$REPO/scripts/lib/compute-release.sh" "$REPO/scripts/k2sign/policy" "$REPO/scripts/ci/cross-pins.sh" <<'PY' && pass "policy compute_dual_names(_aarch64) == k2cr_dual_names; compute_argv(_aarch64) == the L1/V1 and L2/V2 commands; compute_needs_aarch64 == k2cr_arm_needs with cross-pins.sh" || fail "compute policy drift"
import re, sys
s, pol = open(sys.argv[1]).read(), {}
for line in open(sys.argv[2]).read().splitlines():
    if "=" in line and not line.startswith("#"):
        k, v = line.split("=", 1)
        pol[k.strip()] = v.strip()
pins = dict(re.findall(r'^(K2_CROSS_\w+)="([^"]*)"$', open(sys.argv[3]).read(), re.M))
tmpl = re.search(r'k2cr_dual_names\(\) \{\n\s*local a="\$\{1:-x86_64\}"\n\s*printf .%s. "([^"]+)"', s).group(1)
for arch, key in (("x86_64", "compute_dual_names"), ("aarch64", "compute_dual_names_aarch64")):
    dual = tmpl.replace("$a", arch).split(",")
    assert dual == pol[key].split(), (dual, pol[key])
for label in ("L1", "V1"):
    m = re.search(r'k2cr_submit %s .*? -- (bash scripts/ci/build-linux-bins\.sh x86_64)' % label, s)
    assert m and m.group(1) == pol["compute_argv"], label
for label in ("L2", "V2"):
    m = re.search(r'k2cr_submit %s .*? -- (bash scripts/ci/build-linux-bins\.sh aarch64)' % label, s)
    assert m and m.group(1) == pol["compute_argv_aarch64"], label
arm = re.search(r'printf \'%s\' "(cmake@3,[^"]+)"', s).group(1).split(",")
assert arm == pol["compute_needs_aarch64"].split(), (arm, pol["compute_needs_aarch64"])
assert not any("zig" in n for n in arm), "zig and cargo-zigbuild come hash-pinned from the build, never from --needs"
assert pol["compute_aarch64_zig_sha256"] == pins["K2_CROSS_ZIG_SHA256_X86_64"], "policy zig pin != cross-pins.sh"
assert pol["compute_aarch64_zigbuild_sha256"] == pins["K2_CROSS_ZIGBUILD_CRATE_SHA256"], "policy cargo-zigbuild pin != cross-pins.sh"
assert not any(n.startswith("rust@") for n in arm), "an explicit rust@ need drops rust-toolchain.toml's aarch64 target"
needs = re.search(r'local bins_needs="\$rust,([^"]+)"', s).group(1).split(",")
assert ["rust@{rust_pin}"] + needs == pol["compute_needs"].split(), (needs, pol["compute_needs"])
assert re.search(r"--artifact '([^']+)'", s).group(1) == pol["compute_artifacts"]
import os
root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(sys.argv[2]))))
for b in pol["compute_brand_dirs"].split():
    toml = open(os.path.join(root, b, "brand.toml")).read()
    assert re.search(r'^id = "%s"$' % re.escape(b.split("/")[1]), toml, re.M), b
assert "brand/k5" in pol["compute_brand_dirs"].split(), "0.47.x is built as brand/k5"
PY
python3 -I - "$REPO/crates/k2-node-proto/src/frames.rs" "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' && pass "the signer's PLAN_KEYS are exactly frames.rs Plan's fields" || fail "plan field drift"
import importlib.util, re, sys
sys.dont_write_bytecode = True
src = open(sys.argv[1]).read()
body = re.search(r"pub struct Plan \{\n(.*?)\n\}", src, re.S).group(1)
fields = set(re.findall(r"^    pub (\w+):", body, re.M))
spec = importlib.util.spec_from_file_location("k2sign_drift", sys.argv[2])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
assert fields == m.PLAN_KEYS, (sorted(fields ^ m.PLAN_KEYS))
PY
python3 -I - "$REPO/crates/k2-daemon/src/compute_place.rs" "$REPO/crates/k2-node-proto/src/env.rs" "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' \
    && pass "the signer's COMPUTE_CPU_HINTS_NOW are exactly the names the daemon (and k2-node) set; CARGO_BUILD_JOBS is retired" || fail "cpu hint drift"
import importlib.util, re, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_hint_drift", sys.argv[3])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
for p in sys.argv[1:3]:
    lists = re.findall(r"^pub const CPU_HINT_VARS: &\[&str\] = &\[(.*?)\];", open(p).read(), re.M | re.S)
    assert len(lists) == 1, (p, len(lists))
    names = re.findall(r'"([^"]+)"', lists[0])
    assert sorted(names) == sorted(m.COMPUTE_CPU_HINTS_NOW), (p, sorted(set(names) ^ set(m.COMPUTE_CPU_HINTS_NOW)))
# 0.47.6: CARGO_BUILD_JOBS is retired (no K2 sets it), still taken from an older K2's evidence.
assert set(m.COMPUTE_CPU_HINTS) == set(m.COMPUTE_CPU_HINTS_NOW) | set(m.COMPUTE_CPU_HINTS_RETIRED)
assert m.COMPUTE_CPU_HINTS_RETIRED == ("CARGO_BUILD_JOBS",) and "CARGO_BUILD_JOBS" not in m.COMPUTE_CPU_HINTS_NOW
# The daemon's value is the job's CPUs, rounded up (what check_cpu_hints compares with).
src = open(sys.argv[1]).read()
assert "Some(m) => Some(m.div_ceil(1000).max(1))" in src, "job_cpus no longer rounds --cpus up"
assert "env.insert(n.to_string(), c.to_string());" in src, "set_cpu_hints no longer sets the plain number"
assert not set(m.COMPUTE_CPU_HINTS) & (set(m.COMPUTE_PLAN_ENV) | set(m.COMPUTE_NODE_ENV))
PY
python3 -I - "$REPO/crates/k2-node-proto/src/env.rs" "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' \
    && pass "the signer's COMPUTE_NODE_ENV takes every name k2-node sets for every job (NODE_SET_VARS)" || fail "node env drift"
import importlib.util, re, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_node_env_drift", sys.argv[2])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
lists = re.findall(r"^pub const NODE_SET_VARS: &\[&str\] = &\[(.*?)\];", open(sys.argv[1]).read(), re.M | re.S)
assert len(lists) == 1, len(lists)
names = re.findall(r'"([^"]+)"', lists[0])
assert "BUN_INSTALL_CACHE_DIR" in names, names
# Every K2_* name is node-set and taken by prefix; the rest are listed.
missing = sorted(n for n in names if not n.startswith("K2_") and n not in m.COMPUTE_NODE_ENV)
assert not missing, missing
PY
python3 -I - "$TROOT/usr/local/libexec/k2sign/k2sign.py" <<'PY' && pass "a plan with --userns, --no-addr-filter or a pool vm block set is refused by name" || fail "userns / no_addr_filter / vm refusal"
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign_userns", sys.argv[1])
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
for k in ("userns", "no_addr_filter"):
    try:
        m.check_plan("L1", {k: True}, {}, {}, None, None)
    except m.Refused as e:
        assert ("the plan sets %s" % k) in str(e), str(e)
    else:
        raise AssertionError("%s=true was not refused" % k)
try:
    m.check_plan("L1", {"vm": {"grant": "{}"}}, {}, {}, None, None)
except m.Refused as e:
    assert "the plan sets vm" in str(e), str(e)
else:
    raise AssertionError("a vm block was not refused")
PY

finish
