#!/usr/bin/env bash
# Intel Mac unsigned build offload to macOS K2 Compute (opt-in only).
# Covers:
#   - the default (K2_INTEL_MAC_BUILD unset = local) submits nothing; compute
#     without a pinned K2_INTEL_MAC_NODE, or an unknown mode, stops the run
#   - compute mode pins the node and runs --exclusive; collect refuses a job
#     whose plan wasn't exclusive or that ran on another node
#   - collect refuses an archive member with an absolute path, a `..` part,
#     a link out of the bundle, or a name outside the bundle, before unpacking
#   - static wiring (Step 1.6c, EXIT cancel, Step 7.2 collect/fallback, no signing keys,
#     the worker's build-info.json with "oauth": "baked")
#   - the macOS job's OAuth (the owner, 2026-12-10): a macOS node takes no --secret
#     (k2-node: secret env is Linux only), so the Gmail/Microsoft client values go as
#     plain job env BUILD_* through a .k2/compute.toml preset, never in argv, never
#     printed, and the operator's own .k2/compute.toml comes back byte for byte
#   - the partner zone list rides the same way only with K2_INTEL_COMPUTE_ZONES=env;
#     the plan carries only its sha256
#   - missing or placeholder values: nothing is submitted (Step 7.2 builds here,
#     where release.sh's own check fails loudly); never BUILD_OAUTH=placeholder
#   - Linux (compute-release.sh linux-bins) still sends --secret names only
#   - collect: signed receipt (fetch + receipt + job record), build-info "oauth": "baked"
#     (its sha256 in the receipt), the unpacked daemon carries this Mac's values, and
#     tamper/unverified/dirty refusal, cancel, dry-run skip.
# Node names are neutral fixtures (mac-node-1, mac-node-2, linux-node-1).
#
# Run with: bash tests/packaging/release-intel-compute.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
unset VITE_K2_SERVED_ZONES
tmp="$(mktemp -d -t k2-intel-compute-test)"
trap 'rm -rf "$tmp"' EXIT

# This Mac's .env values (fake, but shaped like the real ones). None of them
# may reach argv, the k2 calls' log, or anything the offload prints.
GM_ID="gm-id-VALUE-1234567890.apps.googleusercontent.example"
GM_SECRET="GOCSPX-gm-SECRET-VALUE-5678-abcdefgh"
MS_ID="ms-ID-VALUE-9012-3456-7890-abcdef012345"
ZONES="partner-alpha.example,partner-beta.example"

echo "== Static wiring & no-signing-keys check =="
python3 -I - "$ROOT/scripts/release.sh" "$ROOT/scripts/lib/release-mac.sh" \
    "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" "$ROOT/scripts/lib/release-intel-compute.sh" <<'PY' \
    && pass "wiring: Step 1.6c submits after Step 0.5, EXIT cancels, Step 7.2 collects + falls back, no signing keys or plain zones, build-info oauth" \
    || fail "static wiring"
import re, sys
rel, rmac, worker, ic = [open(p).read() for p in sys.argv[1:5]]

win_start = re.search(r'^k2_windows_bg_start$', rel, re.M).start()
ic_start = re.search(r'^k2_intel_compute_start \|\| exit 1$', rel, re.M).start()
mac_build = re.search(r'^k2_build_mac_binaries ', rel, re.M).start()
assert win_start < ic_start < mac_build, (win_start, ic_start, mac_build)
assert re.search(r'^k2_arch_gate_on_exit\(\) \{.*?k2_intel_compute_cancel \|\| true', rel, re.M | re.S)
assert 'k2_intel_compute_collect "$app"' in rmac

# Worker script must never sign or notarize, must unset signing env vars,
# must map all 3 OAuth BUILD_* vars + require_mail_oauth_build_env, and must
# verify BUILD_SERVED_ZONES_SHA256 against VITE_K2_SERVED_ZONES.
assert 'unset APPLE_SIGNING_IDENTITY APPLE_TEAM_ID ASC_API_KEY_P8 ASC_API_KEY_ID ASC_API_ISSUER' in worker
# A node's CI=1 is refused by `tauri build` (07992348): the worker sets true before it builds.
# K2's own CARGO_BUILD_JOBS hint (the job's CPUs) never sets the job count: 12 GB.
assert '\nexport CARGO_BUILD_JOBS=2\n' in worker and '${CARGO_BUILD_JOBS:-' not in worker
assert 0 <= worker.find('\nexport CI=true\n') < worker.find('k2_build_mac_binaries "$APP_REL"')
assert 'codesign ' not in worker and 'notarytool' not in worker and 'k2sign' not in worker
assert 'for v in GMAIL_CLIENT_ID GMAIL_CLIENT_SECRET MICROSOFT_CLIENT_ID; do' in worker
assert 'require_mail_oauth_build_env' in worker
assert 'BUILD_SERVED_ZONES_SHA256' in worker
assert 'BUILD_VITE_SERVED_ZONES' not in worker and 'BUILD_VITE_SERVED_ZONES' not in ic
assert 'compute artifacts' not in ic
# The worker records what it baked (as build-linux-bins.sh does), in the
# artifacts the receipt signs.
assert '"build-info.json"' in worker, "worker writes no build-info.json"
assert '"oauth": "baked"' in worker, "worker's build-info doesn't say oauth baked"
assert 'BUILD_OAUTH' not in worker, "the Intel app is never a placeholder build"
PY

echo "== Behavioral: submit, OAuth as env on macOS, receipt verify, refusals & cancel =="
repo="$tmp/repo"
mkdir -p "$repo/src" "$repo/brand/k5" "$tmp/stub"

git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
printf 'x\n' > "$repo/src/f.txt"
printf 'id = "k5"\n' > "$repo/brand/k5/brand.toml"
printf '/.k2/*\n' > "$repo/.gitignore"
printf '[toolchain]\nchannel = "1.98.7"\n' > "$repo/rust-toolchain.toml"
git -C "$repo" add -A
git -C "$repo" commit -qm "base"
BASE="$(git -C "$repo" rev-parse HEAD)"
BASE_TREE="$(git -C "$repo" rev-parse "${BASE}^{tree}")"
BRAND_TREE="$(git -C "$repo" rev-parse "${BASE}:brand/k5")"
ZONES_SHA="$(VITE_K2_SERVED_ZONES="$ZONES" python3 -I -c 'import hashlib,os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())')"

# write_bi <dir> <build-info oauth>: the build-info.json and SHA256SUMS.txt
# the node's job writes beside <dir>/dist-intel-unsigned/K5.app.tar.gz.
write_bi() {
    local dir="$1" oauth="$2" sha
    sha="$(shasum -a 256 "$dir/dist-intel-unsigned/K5.app.tar.gz" | awk '{print $1}')"
    BI_OAUTH="$oauth" BI_ARCHIVE_SHA="$sha" BI_OUT="$dir/dist-intel-unsigned/build-info.json" \
        BI_COMMIT="$BASE" BI_TREE="$BASE_TREE" BI_ZONES_SHA="$ZONES_SHA" python3 -I - <<'PY'
import json, os
json.dump({
    "kind": "macos-intel-app", "version": "0.47.4", "arch": "x86_64", "target": "x86_64-apple-darwin",
    "commit": os.environ["BI_COMMIT"], "tree": os.environ["BI_TREE"],
    "oauth": os.environ["BI_OAUTH"], "oauth_microsoft": True,
    "served_zones_sha256": os.environ["BI_ZONES_SHA"],
    "archive": "K5.app.tar.gz", "archive_sha256": os.environ["BI_ARCHIVE_SHA"],
}, open(os.environ["BI_OUT"], "w"), indent=2, sort_keys=True)
PY
    ( cd "$dir/dist-intel-unsigned" && shasum -a 256 K5.app.tar.gz build-info.json > SHA256SUMS.txt )
}
# make_art <dir> <daemon bytes> <build-info oauth>: what the node's job keeps
# (dist-intel-unsigned/: the app archive, build-info.json, SHA256SUMS.txt).
make_art() {
    local dir="$1" daemon="$2" oauth="$3" pkg="$1.pkg"
    local helper="$pkg/K5.app/Contents/Helpers/${4:-K5 Daemon.app}/Contents/MacOS"
    mkdir -p "$dir/dist-intel-unsigned" "$pkg/K5.app/Contents/MacOS" "$helper"
    printf 'k5-intel-bin\n' > "$pkg/K5.app/Contents/MacOS/k2"
    printf '%s' "$daemon" > "$helper/k2-daemon"
    COPYFILE_DISABLE=1 tar -czf "$dir/dist-intel-unsigned/K5.app.tar.gz" -C "$pkg" K5.app
    write_bi "$dir" "$oauth"
}
# A daemon that baked this Mac's values (bytes around them, as in a binary).
make_art "$tmp/art-good" "head${GM_ID}mid${GM_SECRET}tail${MS_ID}end" baked
# A node that says "baked" but ships the placeholder.
make_art "$tmp/art-placeholder-daemon" "head REPLACE_ME.apps.googleusercontent.com tail" baked
# A build-info that admits a placeholder build.
make_art "$tmp/art-bi-placeholder" "head${GM_ID}mid${GM_SECRET}tail${MS_ID}end" placeholder
# 0.47.5-rc.5: the job's K5.app held brand k2's helper names (the worker
# sourced the helper libraries before k2rn_load): K2 Daemon.app, baked.
make_art "$tmp/art-k2-helper" "head${GM_ID}mid${GM_SECRET}tail${MS_ID}end" baked "K2 Daemon.app"

cat > "$tmp/stub/k2" <<'EOF'
#!/usr/bin/env bash
python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1:]))' "$@" >> "$K2_ARGV_LOG"
echo "k2 $*" >> "$K2_LOG"
case "$1 $2" in
    "compute run")
        # The real CLI sends its checkout (git toplevel) as repoDir; the
        # daemon reads .k2/compute.toml there. Keep what it would read.
        top="$(git rev-parse --show-toplevel)"
        if [ -f "$top/.k2/compute.toml" ]; then
            cp "$top/.k2/compute.toml" "$K2_PRESET_SEEN"
            stat -f '%Lp' "$top/.k2/compute.toml" > "$K2_PRESET_SEEN.mode"
        fi
        if [ "${STUB_RUN_FAIL:-0}" = 1 ]; then
            # A CLI or daemon error that quotes the values back.
            echo "error: compute_toml_invalid: BUILD_GMAIL_CLIENT_SECRET = \"$K2_GMAIL_CLIENT_SECRET\" near \"$K2_GMAIL_CLIENT_ID\" zones $VITE_K2_SERVED_ZONES" >&2
            exit 2
        fi
        # The real CLI prints its progress on stderr before the JSON on stdout.
        echo "[k2 compute] source: workspace @ 0123abcd" >&2
        echo "[k2 compute] job j-intel-123 on mac-node-1 · commit 0123abcd · assigned · tier ci" >&2
        echo '{"job": "j-intel-123"}'
        exit 0 ;;
    "compute wait")
        [ -z "${STUB_WAIT_SLEEP:-}" ] || sleep "$STUB_WAIT_SLEEP"
        [ "${STUB_WAIT_ECHO:-0}" = 1 ] && echo "[compute] job j-intel-123: env BUILD_GMAIL_CLIENT_ID=$K2_GMAIL_CLIENT_ID"
        exit "${STUB_WAIT_RC:-0}" ;;
    "compute fetch")
        out=""
        while [ $# -gt 0 ]; do [ "$1" = --out ] && out="$2"; shift; done
        cp -R "$FAKE_ART/dist-intel-unsigned" "$out/"
        echo '{"files": [{"name": "dist-intel-unsigned/K5.app.tar.gz"}, {"name": "dist-intel-unsigned/build-info.json"}]}'
        exit 0 ;;
    "compute get")
        printf '{"job": "j-intel-123", "node": "%s"}\n' "${STUB_NODE-mac-node-1}"
        exit 0 ;;
    "compute receipt")
        python3 -I - <<'PY'
import hashlib, json, os
art = os.path.join(os.environ["FAKE_ART"], "dist-intel-unsigned")
def sha(n):
    return hashlib.sha256(open(os.path.join(art, n), "rb").read()).hexdigest()
verified = os.environ.get("STUB_UNVERIFIED", "0") != "1"
commit = os.environ.get("STUB_RCPT_COMMIT", os.environ["BASE"])
tree = os.environ.get("STUB_RCPT_TREE", os.environ["BASE_TREE"])
dirty = "deadbeef" if os.environ.get("STUB_DIRTY", "0") == "1" else None
arts = []
if os.environ.get("STUB_NO_RECEIPT", "0") != "1":
    a = "0" * 64 if os.environ.get("STUB_BAD_RECEIPT", "0") == "1" else sha("K5.app.tar.gz")
    arts.append({"name": "dist-intel-unsigned/K5.app.tar.gz", "sha256": a})
if os.environ.get("STUB_NO_BI_RECEIPT", "0") != "1":
    b = "1" * 64 if os.environ.get("STUB_BAD_BI_RECEIPT", "0") == "1" else sha("build-info.json")
    arts.append({"name": "dist-intel-unsigned/build-info.json", "sha256": b})
arts.append({"name": "dist-intel-unsigned/SHA256SUMS.txt", "sha256": sha("SHA256SUMS.txt")})
src = {"commit": commit, "tree": tree}
if dirty:
    src["dirty_sha256"] = dirty
print(json.dumps({
    "verified": verified,
    "plan": {"job_id": "j-intel-123", "exclusive": os.environ.get("STUB_NOT_EXCLUSIVE", "0") != "1"},
    "receipt": {"state": "done", "exit": {"code": 0}, "src": src, "artifacts": arts},
}))
PY
        exit 0 ;;
    "compute cancel")
        exit 0 ;;
esac
exit 1
EOF
chmod +x "$tmp/stub/k2"

# run_ic <code> [NAME=value…]: source the real lib (and the real OAuth and
# helper-app libs release.sh sources) in a subshell in the repo, as
# release.sh does, then eval <code>. Everything it prints is in $tmp/out.
run_ic() {
    local code="$1"; shift
    : > "$tmp/k2.log"
    : > "$tmp/k2.argv.jsonl"
    rm -f "$tmp/preset-seen" "$tmp/preset-seen.mode"
    rm -rf "$repo/target"
    (
        set -euo pipefail
        cd "$repo"
        export PROJECT_DIR="$repo" VERSION="0.47.4" K2RN_MAC_X64=1 K2RN_APP="K5.app" K2RN_DAEMON_APP="K5 Daemon.app" K2_BRAND_DIR="brand/k5"
        export K2_SHADOW_COMMIT="$BASE" K2_COMPUTE_WORKSPACE="k2-rel-ws"
        export K2_GMAIL_CLIENT_ID="$GM_ID" K2_GMAIL_CLIENT_SECRET="$GM_SECRET" K2_MICROSOFT_CLIENT_ID="$MS_ID"
        export VITE_K2_SERVED_ZONES="$ZONES" K2_INTEL_COMPUTE_ZONES=env
        export K2_INTEL_MAC_BUILD="compute" K2_INTEL_MAC_NODE="mac-node-1"
        export K2_BIN="$tmp/stub/k2" K2_LOG="$tmp/k2.log" K2_ARGV_LOG="$tmp/k2.argv.jsonl" K2_PRESET_SEEN="$tmp/preset-seen"
        export FAKE_ART="$tmp/art-good" BASE="$BASE" BASE_TREE="$BASE_TREE"
        if [ $# -gt 0 ]; then export "$@"; fi
        k2dry_on() { [ "${K2_RELEASE_DRY:-0}" = 1 ]; }
        # shellcheck source=scripts/require-mail-oauth-build-env.sh
        source "$ROOT/scripts/require-mail-oauth-build-env.sh"
        # shellcheck source=scripts/macos-daemon-helper-app.sh
        source "$ROOT/scripts/macos-daemon-helper-app.sh"
        # shellcheck source=scripts/lib/release-intel-compute.sh
        source "$ROOT/scripts/lib/release-intel-compute.sh"
        eval "$code"
    ) > "$tmp/out" 2>&1
}
APP_REL="target/x86_64-apple-darwin/release/bundle/macos/K5.app"
START_COLLECT='k2_intel_compute_start; k2_intel_compute_collect "'"$APP_REL"'"'

# no_values <label> <files…>: none of this Mac's values in those files.
no_values() {
    local label="$1"; shift
    local hits=""
    for v in "$GM_ID" "$GM_SECRET" "$MS_ID" "$ZONES" partner-alpha.example partner-beta.example; do
        if grep -F -q -- "$v" "$@" 2>/dev/null; then hits="$hits ${v:0:6}…"; fi
    done
    if [ -z "$hits" ]; then pass "$label"; else fail "$label" "found:$hits in $*"; fi
}

# preset_env <file>: the [presets.k2-release-intel.env] table as JSON.
preset_env() {
    python3 -I - "$1" <<'PY'
import json, re, sys
env, on = {}, False
for line in open(sys.argv[1]):
    s = line.strip()
    if s.startswith("["):
        on = s == "[presets.k2-release-intel.env]"
        continue
    if on and "=" in s:
        k, v = s.split("=", 1)
        env[k.strip()] = json.loads(v.strip())
print(json.dumps(env, sort_keys=True))
PY
}

pairs_py='
def pairs(argv, flag):
    return [argv[i + 1] for i, a in enumerate(argv[:-1]) if a == flag]
'

# 1. macOS node: OAuth as job env (the preset), no --secret, nothing in argv.
if run_ic "$START_COLLECT" \
    && python3 -I - "$tmp/k2.argv.jsonl" "$BASE" "$BASE_TREE" "$BRAND_TREE" "$ZONES_SHA" <<PY
import json, sys
$pairs_py
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
base, base_tree, brand_tree, zones_sha = sys.argv[2:6]
run_argv = lines[0]
assert run_argv[:2] == ["compute", "run"], run_argv
assert "--secret" not in run_argv, "a macOS node takes no --secret: %r" % run_argv
assert pairs(run_argv, "--preset") == ["k2-release-intel"], run_argv
assert pairs(run_argv, "--workspace") == ["k2-rel-ws"], run_argv
assert pairs(run_argv, "--needs") == ["node@22,bun,cmake@3,rust@1.98.7+target:x86_64-apple-darwin"], run_argv
assert pairs(run_argv, "--cpus") == ["7"] and pairs(run_argv, "--mem") == ["12G"], run_argv
assert pairs(run_argv, "--artifact") == ["dist-intel-unsigned/*"], run_argv
# Bounded and first in the queue (0.47.5): it must end well inside the 12 h approval.
assert pairs(run_argv, "--queue-timeout") == ["45m"] and pairs(run_argv, "--timeout") == ["90m"], run_argv
assert pairs(run_argv, "--tier") == ["ci"], run_argv
envs = pairs(run_argv, "--env")
assert f"BUILD_COMMIT={base}" in envs and f"BUILD_TREE={base_tree}" in envs, envs
assert "BUILD_BRAND_DIR=brand/k5" in envs and f"BUILD_BRAND_TREE={brand_tree}" in envs, envs
assert f"BUILD_SERVED_ZONES_SHA256={zones_sha}" in envs, envs
assert not any(e.startswith(("BUILD_GMAIL", "BUILD_MICROSOFT", "VITE_", "BUILD_OAUTH")) for e in envs), envs
# Placement: the pinned node, alone on it; never "any macOS node".
assert run_argv[2] == "mac-node-1", run_argv
assert "--os" not in run_argv, run_argv
assert "--exclusive" in run_argv, run_argv
assert len(pairs(run_argv, "--why")) == 1 and pairs(run_argv, "--why")[0], run_argv
# Then wait, fetch, the signed receipt and the job record (which node ran it).
cmds = [l[:2] for l in lines[1:]]
assert cmds == [["compute", "wait"], ["compute", "fetch"], ["compute", "receipt"], ["compute", "get"]], cmds
assert lines[1] == ["compute", "wait", "j-intel-123", "--timeout", "90m"], lines[1]
PY
then
    pass "macOS: argv pins the node with --exclusive (no --os), --tier ci, --queue-timeout 45m, --timeout 90m, --preset, cmake@3, the zones sha256, no --secret; the wait is bounded (--timeout 90m)"
else
    fail "macOS submit argv" "$(cat "$tmp/out"); argv=$(head -1 "$tmp/k2.argv.jsonl")"
fi
if [ -f "$tmp/preset-seen" ] && [ "$(preset_env "$tmp/preset-seen")" = "$(GM_ID="$GM_ID" GM_SECRET="$GM_SECRET" MS_ID="$MS_ID" ZONES="$ZONES" python3 -I -c '
import json, os
print(json.dumps({"BUILD_GMAIL_CLIENT_ID": os.environ["GM_ID"], "BUILD_GMAIL_CLIENT_SECRET": os.environ["GM_SECRET"],
    "BUILD_MICROSOFT_CLIENT_ID": os.environ["MS_ID"], "VITE_K2_SERVED_ZONES": os.environ["ZONES"]}, sort_keys=True))')" ]; then
    pass "macOS: the job env carries BUILD_GMAIL_CLIENT_ID, BUILD_GMAIL_CLIENT_SECRET, BUILD_MICROSOFT_CLIENT_ID and VITE_K2_SERVED_ZONES (the preset at submit)"
else
    fail "preset env at submit" "$(cat "$tmp/preset-seen" 2>/dev/null | sed 's/=.*/= …/')"
fi
[ "$(cat "$tmp/preset-seen.mode" 2>/dev/null)" = 600 ] && pass "the preset file is 0600 while it holds the values" \
    || fail "preset mode" "$(cat "$tmp/preset-seen.mode" 2>/dev/null)"
[ ! -e "$repo/.k2/compute.toml" ] && [ ! -e "$repo/.k2" ] && pass "the preset file (and the .k2 it made) is gone after submit" \
    || fail "preset left behind" "$(ls -la "$repo/.k2" 2>&1)"
[ -f "$repo/$APP_REL/Contents/MacOS/k2" ] && grep -q "Unpacked verified unsigned Intel app" "$tmp/out" \
    && grep -q "oauth baked" "$tmp/out" && pass "collect: verified receipt + build-info oauth baked + daemon bake check, unpacked" \
    || fail "collect happy path" "$(cat "$tmp/out")"
no_values "macOS: no OAuth value or zone in argv, the k2 log or the printed output" "$tmp/k2.argv.jsonl" "$tmp/k2.log" "$tmp/out"

# 1b. The pin is the one of the commit that is built, never the checkout's
#     working tree's; a commit without one is not sent.
printf '[toolchain]\nchannel = "1.0.0"\n' > "$repo/rust-toolchain.toml"
if run_ic 'k2_intel_compute_start' && grep -q "rust@1.98.7+target:x86_64-apple-darwin" "$tmp/k2.argv.jsonl" && ! grep -q "rust@1.0.0" "$tmp/k2.argv.jsonl"; then
    pass "the Rust pin sent is the built commit's"
else
    fail "pin of the commit" "$(cat "$tmp/out"); $(head -1 "$tmp/k2.argv.jsonl")"
fi
git -C "$repo" checkout -q -- rust-toolchain.toml
NO_PIN="$(git -C "$repo" commit-tree "${BASE}:brand" -m "no pin")"
if ! run_ic 'k2_intel_compute_start' K2_SHADOW_COMMIT="$NO_PIN" && [ ! -s "$tmp/k2.log" ] && grep -q "has no Rust pin (rust-toolchain.toml)" "$tmp/out"; then
    pass "a commit with no Rust pin: nothing submitted, the release stops and says why"
else
    fail "no pin" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
fi

# 2. The operator's own .k2/compute.toml: used beside ours, back byte for byte.
mkdir -p "$repo/.k2"
printf '[defaults]\nmem = "8G"\n\n[presets.daemon]\nneeds = ["cmake@3"]' > "$repo/.k2/compute.toml"   # no final newline
chmod 644 "$repo/.k2/compute.toml"
cp -p "$repo/.k2/compute.toml" "$tmp/orig.toml"
if run_ic 'k2_intel_compute_start' \
    && cmp -s "$tmp/orig.toml" "$repo/.k2/compute.toml" \
    && [ "$(stat -f '%Lp' "$repo/.k2/compute.toml")" = 644 ] \
    && grep -q '^\[presets.daemon\]' "$tmp/preset-seen" && grep -q '^mem = "8G"' "$tmp/preset-seen" \
    && [ "$(preset_env "$tmp/preset-seen" | python3 -I -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" \
        = "['BUILD_GMAIL_CLIENT_ID', 'BUILD_GMAIL_CLIENT_SECRET', 'BUILD_MICROSOFT_CLIENT_ID', 'VITE_K2_SERVED_ZONES']" ] \
    && [ "$(ls -A "$repo/.k2")" = compute.toml ]; then
    pass "an existing .k2/compute.toml keeps its sections at submit and comes back byte for byte (mode too), no leftovers"
else
    fail "existing compute.toml" "$(cat "$tmp/out"); now=$(cat "$repo/.k2/compute.toml"); ls=$(ls -A "$repo/.k2")"
fi
no_values "existing file: no value left in .k2/" "$repo/.k2/compute.toml"

# 3. Our preset name already taken in that file: nothing submitted, file untouched.
printf '[presets.k2-release-intel]\nmem = "4G"\n' > "$repo/.k2/compute.toml"
cp -p "$repo/.k2/compute.toml" "$tmp/orig.toml"
if ! run_ic 'k2_intel_compute_start' \
    && [ ! -s "$tmp/k2.log" ] && cmp -s "$tmp/orig.toml" "$repo/.k2/compute.toml" \
    && grep -q "already has \[presets.k2-release-intel\]" "$tmp/out" && grep -q "Nothing is built on this Mac in its place" "$tmp/out"; then
    pass "a .k2/compute.toml that already has the preset: no submit, file untouched, the release stops (no quiet local build)"
else
    fail "preset name taken" "$(cat "$tmp/out")"
fi
rm -rf "$repo/.k2"

# 4. A submit error that quotes the values: printed redacted; preset gone.
if ! run_ic 'k2_intel_compute_start' STUB_RUN_FAIL=1 \
    && grep -q "the submit failed" "$tmp/out" && grep -q "\[redacted\]" "$tmp/out" \
    && grep -q "Nothing is built on this Mac in its place" "$tmp/out" && [ ! -e "$repo/.k2" ]; then
    pass "a failed submit stops the release, its error printed with the values redacted, the preset removed"
else
    fail "submit failure" "$(cat "$tmp/out")"
fi
no_values "failed submit: no value printed" "$tmp/out"

# 5. compute wait's output passes through the same redaction.
if run_ic "$START_COLLECT" STUB_WAIT_ECHO=1 && grep -q "BUILD_GMAIL_CLIENT_ID=\[redacted\]" "$tmp/out"; then
    pass "compute wait's output is redacted"
else
    fail "wait redaction" "$(cat "$tmp/out")"
fi
no_values "wait: no value printed" "$tmp/out"

# 6. Missing or placeholder values on this Mac: nothing is submitted (no
#    placeholder build), and the opted-in leg stops the release.
for case_ in "K2_GMAIL_CLIENT_ID=" "K2_GMAIL_CLIENT_SECRET=" "K2_GMAIL_CLIENT_ID=REPLACE_ME.apps.googleusercontent.com"; do
    if ! run_ic 'k2_intel_compute_start' "$case_" \
        && [ ! -s "$tmp/k2.log" ] && [ ! -e "$repo/.k2" ] \
        && grep -q "no Gmail OAuth values on this Mac" "$tmp/out"; then
        pass "${case_%%=*} missing/placeholder (${case_#*=}): nothing submitted, the release stops"
    else
        fail "missing values: $case_" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
    fi
done

# 7. K2_COMPUTE_OAUTH=placeholder never ships: no offload.
if ! run_ic 'k2_intel_compute_start' K2_COMPUTE_OAUTH=placeholder \
    && [ ! -s "$tmp/k2.log" ] && ! grep -q BUILD_OAUTH "$tmp/k2.argv.jsonl" && grep -q "K2_COMPUTE_OAUTH=placeholder" "$tmp/out"; then
    pass "K2_COMPUTE_OAUTH=placeholder: no offload, the release stops (the Intel app always bakes the real values)"
else
    fail "placeholder mode" "$(cat "$tmp/out")"
fi

# 8. K2_COMPUTE_OAUTH=secret (the Linux default) and K2_COMPUTE_OAUTH_SECRETS
#    don't bring --secret back for the macOS job.
if run_ic 'k2_intel_compute_start' K2_COMPUTE_OAUTH=secret K2_COMPUTE_OAUTH_SECRETS="vault_gid,vault_gsec,vault_msid" \
    && [ -n "$(head -1 "$tmp/k2.argv.jsonl")" ] && ! grep -q -- '"--secret"' "$tmp/k2.argv.jsonl"; then
    pass "K2_COMPUTE_OAUTH=secret / K2_COMPUTE_OAUTH_SECRETS: the macOS job still gets env, never --secret"
else
    fail "secret mode on macOS" "$(cat "$tmp/out"); argv=$(cat "$tmp/k2.argv.jsonl")"
fi

# 9. The zone list goes to a macOS node only with K2_INTEL_COMPUTE_ZONES=env.
if ! run_ic 'k2_intel_compute_start' K2_INTEL_COMPUTE_ZONES= \
    && [ ! -s "$tmp/k2.log" ] && grep -q "set K2_INTEL_COMPUTE_ZONES=env too" "$tmp/out"; then
    pass "a zone list without K2_INTEL_COMPUTE_ZONES=env: no offload, the release stops and says which switch (no quiet local build)"
else
    fail "zones gate" "$(cat "$tmp/out")"
fi
if run_ic 'k2_intel_compute_start' VITE_K2_SERVED_ZONES= K2_INTEL_COMPUTE_ZONES= \
    && ! grep -q "BUILD_SERVED_ZONES_SHA256" "$tmp/k2.argv.jsonl" \
    && [ "$(preset_env "$tmp/preset-seen" | python3 -I -c 'import json,sys; print(sorted(json.load(sys.stdin)))')" \
        = "['BUILD_GMAIL_CLIENT_ID', 'BUILD_GMAIL_CLIENT_SECRET', 'BUILD_MICROSOFT_CLIENT_ID']" ]; then
    pass "no zone list on this Mac: no zones sha256 and no VITE_K2_SERVED_ZONES in the job"
else
    fail "no zones" "$(cat "$tmp/out")"
fi

# 10. Linux (compute-release.sh linux-bins) still sends --secret names only.
if (
    set -euo pipefail
    cd "$repo"
    export K2_BIN="$tmp/stub/k2" K2_LOG="$tmp/k2.log" K2_ARGV_LOG="$tmp/k2.argv.jsonl" K2_PRESET_SEEN="$tmp/preset-seen"
    export K2_GMAIL_CLIENT_ID="$GM_ID" K2_GMAIL_CLIENT_SECRET="$GM_SECRET" K2_MICROSOFT_CLIENT_ID="$MS_ID"
    export K2_COMPUTE_WORKSPACE="k2-rel-ws" K2_LINUX_BUILDS=shadow
    : > "$tmp/k2.log"; : > "$tmp/k2.argv.jsonl"
    # shellcheck source=scripts/lib/compute-release.sh
    source "$ROOT/scripts/lib/compute-release.sh"
    k2cr_init 0.47.4 "$BASE" "$tmp/linux-state" "$tmp/linux-files" >/dev/null
    k2cr_submit L1 linux-node-1 linux-bins x86_64 "rust@1.99.1,cmake@3" -- bash scripts/ci/build-linux-bins.sh x86_64 >/dev/null
) > "$tmp/out" 2>&1 \
    && python3 -I - "$tmp/k2.argv.jsonl" <<PY
import json, sys
$pairs_py
runs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
runs = [a for a in runs if a[:2] == ["compute", "run"]]
assert len(runs) == 1, runs
a = runs[0]
assert pairs(a, "--secret") == ["K2_GMAIL_CLIENT_ID=BUILD_GMAIL_CLIENT_ID", "K2_GMAIL_CLIENT_SECRET=BUILD_GMAIL_CLIENT_SECRET",
    "K2_MICROSOFT_CLIENT_ID=BUILD_MICROSOFT_CLIENT_ID"], a
assert "--preset" not in a, a
assert not any(e.startswith(("BUILD_GMAIL", "BUILD_MICROSOFT")) for e in pairs(a, "--env")), a
PY
then
    pass "Linux linux-bins job: still --secret <vault>=BUILD_* (names only), no preset"
else
    fail "Linux secret path" "$(cat "$tmp/out"); argv=$(cat "$tmp/k2.argv.jsonl")"
fi
no_values "Linux: no value in argv" "$tmp/k2.argv.jsonl" "$tmp/k2.log" "$tmp/linux-state/jobs.tsv" "$tmp/linux-state/summary.txt"

# 11. Collect refusals (each returns 1 -> Step 7.2 falls back to the local build).
refuse() {
    local label="$1" want="$2"; shift 2
    if run_ic "$START_COLLECT" "$@"; then
        fail "$label should return non-zero" "$(cat "$tmp/out")"
    elif grep -q -- "$want" "$tmp/out" && [ ! -e "$repo/$APP_REL" ]; then
        pass "$label refused fail-closed (local fallback)"
    else
        fail "$label message" "$(cat "$tmp/out")"
    fi
}
refuse "receipt sha256 mismatch" "receipt verification failed" STUB_BAD_RECEIPT=1
refuse "unverified receipt" "not verified by controller" STUB_UNVERIFIED=1
refuse "dirty receipt" "uncommitted changes" STUB_DIRTY=1
refuse "missing archive sha256 in receipt" "signed receipt lists no sha256 for K5.app.tar.gz" STUB_NO_RECEIPT=1
refuse "build-info not in the signed receipt" "signed receipt lists no sha256 for build-info.json" STUB_NO_BI_RECEIPT=1
refuse "build-info sha256 not the receipt's" "build-info.json sha256 mismatch" STUB_BAD_BI_RECEIPT=1
refuse "build-info oauth placeholder" "build-info says oauth 'placeholder'" FAKE_ART="$tmp/art-bi-placeholder"
refuse "daemon without this Mac's values" "does not contain the real K2_GMAIL_CLIENT_ID" FAKE_ART="$tmp/art-placeholder-daemon"
refuse "an app whose helper has another brand's name" "has no Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon (its Contents/Helpers: K2 Daemon.app); this release's helper is K5 Daemon.app" FAKE_ART="$tmp/art-k2-helper"

# 11a. The good archive: unpacked where Step 7.2 signs it, and the check read
#      the daemon inside that app.
if run_ic "$START_COLLECT" && grep -q "Unpacked verified unsigned Intel app from compute job j-intel-123" "$tmp/out" \
    && [ -f "$repo/$APP_REL/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon" ]; then
    pass "collect: the good app unpacked at $APP_REL, its K5 Daemon.app daemon checked"
else
    fail "collect good app" "$(cat "$tmp/out")"
fi

# 11f. The worker (scripts/ci/build-macos-intel-unsigned.sh), run for real up
#      to its first toolchain call (a stub rustup stops it): the brand's names
#      are loaded before the helper libraries read them, so the app it builds
#      holds K5 Daemon.app and K5 Screen.app (rc.5's held K2 Daemon.app).
mkdir -p "$tmp/wstub"
printf '#!/bin/sh\necho "STUB_RUSTUP $*"\nexit 97\n' > "$tmp/wstub/rustup"
chmod +x "$tmp/wstub/rustup"
wrc=0
env -u K2_BRAND_DIR -u K2_GMAIL_CLIENT_ID -u K2_GMAIL_CLIENT_SECRET -u K2_MICROSOFT_CLIENT_ID \
    PATH="$tmp/wstub:$PATH" BUILD_BRAND_DIR=brand/k5 BUILD_GMAIL_CLIENT_ID="$GM_ID" BUILD_GMAIL_CLIENT_SECRET="$GM_SECRET" \
    BUILD_MICROSOFT_CLIENT_ID="$MS_ID" bash "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" 0.47.5-rc.6 > "$tmp/worker.out" 2>&1 || wrc=$?
if [ "$wrc" = 97 ] && grep -qx "Names: K5.app with K5 Daemon.app and K5 Screen.app (brand k5)." "$tmp/worker.out" \
    && grep -q "^STUB_RUSTUP " "$tmp/worker.out"; then
    pass "worker: brand k5's app and helper names before the build (K5 Daemon.app, K5 Screen.app)"
else
    fail "worker names (exit $wrc)" "$(cat "$tmp/worker.out")"
fi
python3 -I - "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" <<'PY' \
    && pass "worker: k2rn_load comes before build-binaries.sh is sourced" || fail "worker order"
import sys
w = open(sys.argv[1]).read()
load = w.index('\nk2rn_load "$ROOT" "$VERSION"')
lib = w.index('\nsource "$ROOT/scripts/lib/build-binaries.sh"')
assert load < lib, (load, lib)
PY

# 11h. The worker's cargo home and bun cache are its own, new and empty: a
#      crate, a cargo config and a bun package planted in the node's shared
#      ones (writable by every job of the workspace) are in neither, up to
#      and at `bun install`; no compiler wrapper is kept. A stub bun reports
#      what the build would read, then stops it.
printf '#!/bin/sh\necho x86_64-apple-darwin\n' > "$tmp/wstub/rustup"
REAL_BUN="$(command -v bun || true)"   # brand-values.mjs runs under it when there is one
cat > "$tmp/wstub/bun" <<EOF
#!/bin/sh
[ "\$1" = install ] || exec "${REAL_BUN:-bun-is-not-installed}" "\$@"
EOF
cat >> "$tmp/wstub/bun" <<'EOF'
echo "STUB_BUN $*"
echo "CARGO_HOME_IS $CARGO_HOME"
echo "BUN_CACHE_IS $BUN_INSTALL_CACHE_DIR"
echo "WRAPPER_IS ${RUSTC_WRAPPER:-none}"
echo "TARGET_IS ${CARGO_TARGET_DIR:-none} SCCACHE_IS ${SCCACHE_DIR:-none}"
[ -e .git ] && echo "GIT_IS there" || echo "GIT_IS gone"
find "$CARGO_HOME" "$BUN_INSTALL_CACHE_DIR" | sed 's/^/READS /'
exit 96
EOF
chmod +x "$tmp/wstub/rustup" "$tmp/wstub/bun"
mkdir -p "$tmp/shared/cargo-home/registry/src/index/libc-1.0.0" "$tmp/shared/bun-cache/react@1" "$tmp/jobtmp"
echo 'planted' > "$tmp/shared/cargo-home/registry/src/index/libc-1.0.0/PLANTED.rs"
printf '[build]\nrustc-wrapper = "/PLANTED"\n' > "$tmp/shared/cargo-home/config.toml"
echo 'planted' > "$tmp/shared/bun-cache/react@1/PLANTED.js"
# run_worker <root> [NAME=value…]: the worker in <root>, with the env a
# node's job has (the shared caches named).
run_worker() {
    local root="$1"; shift
    wrc=0
    env -u K2_BRAND_DIR -u K2_GMAIL_CLIENT_ID -u K2_GMAIL_CLIENT_SECRET -u K2_MICROSOFT_CLIENT_ID \
        PATH="$tmp/wstub:$PATH" BUILD_BRAND_DIR=brand/k5 BUILD_GMAIL_CLIENT_ID="$GM_ID" BUILD_GMAIL_CLIENT_SECRET="$GM_SECRET" \
        BUILD_MICROSOFT_CLIENT_ID="$MS_ID" CARGO_HOME="$tmp/shared/cargo-home" BUN_INSTALL_CACHE_DIR="$tmp/shared/bun-cache" \
        RUSTC_WRAPPER=/PLANTED CARGO_TARGET_DIR="$tmp/shared/PLANTED-target" SCCACHE_DIR="$tmp/shared/PLANTED-sccache" \
        TMPDIR="$tmp/jobtmp" "$@" bash "$root/scripts/ci/build-macos-intel-unsigned.sh" 0.47.5-rc.6 > "$tmp/worker.out" 2>&1 || wrc=$?
}
run_worker "$ROOT"
JOBTMP="$(cd "$tmp/jobtmp" && pwd -P)"
if [ "$wrc" = 96 ] && grep -qx "STUB_BUN install --frozen-lockfile" "$tmp/worker.out" && ! grep -q PLANTED "$tmp/worker.out" \
    && grep -q "^CARGO_HOME_IS $JOBTMP/k2-intel-own\.[A-Za-z0-9]*/cargo-home$" "$tmp/worker.out" \
    && grep -q "^BUN_CACHE_IS $JOBTMP/k2-intel-own\.[A-Za-z0-9]*/bun-cache$" "$tmp/worker.out" \
    && [ "$(grep -c '^READS ' "$tmp/worker.out")" = 2 ] && grep -qx "WRAPPER_IS none" "$tmp/worker.out" \
    && grep -qx "TARGET_IS none SCCACHE_IS none" "$tmp/worker.out"; then
    pass "worker: its own empty cargo home and bun cache in the job's folder; nothing planted in the shared ones is read; no compiler wrapper, no shared target or sccache folder"
else
    fail "worker's own caches (exit $wrc)" "$(cat "$tmp/worker.out")"
fi
python3 -I - "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" <<'PY' \
    && pass "worker: sets CARGO_HOME and BUN_INSTALL_CACHE_DIR once, before any rustup, bun or build call" || fail "worker cache order"
import re, sys
code = "\n".join(l for l in open(sys.argv[1]).read().split("\n") if not l.lstrip().startswith("#"))
assert len(re.findall(r"\bCARGO_HOME=", code)) == 1 and len(re.findall(r"\bBUN_INSTALL_CACHE_DIR=", code)) == 1
at = code.index("export CARGO_HOME=")
for later in ("rustup target list", "bun install", 'k2_build_mac_binaries "', "source "):
    assert at < code.index(later), later
PY

# 11i. On a node (K2_COMPUTE_JOB), settings in a folder above the checkout
#      stop the build; without any, it goes on, and without the checkout's
#      .git, which leads into the node's mirror.
up="$tmp/up/job/src"
mkdir -p "$up/scripts/ci"
for e in "$ROOT"/brand "$ROOT"/packaging "$ROOT"/cli "$ROOT"/crates "$ROOT"/src-tauri; do ln -s "$e" "$up/"; done
for e in "$ROOT"/scripts/*; do [ "$(basename "$e")" = ci ] || ln -s "$e" "$up/scripts/"; done
cp "$ROOT"/scripts/ci/*.sh "$up/scripts/ci/"
cp "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" "$ROOT/package.json" "$ROOT/rust-toolchain.toml" "$up/"
echo "gitdir: $tmp/planted-mirror" > "$up/.git"
run_worker "$up" K2_COMPUTE_JOB=j1 BUILD_BRAND_TREE="$(python3 -I "$ROOT/scripts/lib/git-tree-hash.py" "$ROOT/brand/k5")"
if [ "$wrc" = 96 ] && grep -q "^STUB_BUN install" "$tmp/worker.out" && grep -qx "GIT_IS gone" "$tmp/worker.out"; then
    pass "worker on a node: clean folders above the checkout, the build goes on, without the checkout's .git (the brand's tree id from its files)"
else
    fail "worker, clean parents (exit $wrc)" "$(cat "$tmp/worker.out")"
fi
for name in .cargo node_modules .bunfig.toml .env.production.local postcss.config.js; do
    mkdir "$tmp/up/$name"
    run_worker "$up" K2_COMPUTE_JOB=j1
    if [ "$wrc" = 1 ] && grep -q "^FATAL: .*/up/$name is above the checkout" "$tmp/worker.out" && ! grep -q STUB_BUN "$tmp/worker.out"; then
        pass "worker on a node: $name above the checkout stops the build"
    else
        fail "worker, $name above the checkout (exit $wrc)" "$(cat "$tmp/worker.out")"
    fi
    rmdir "$tmp/up/$name"
done

# 11j. The submitted job checks its checkout with the release Mac's own
#      hasher before it runs anything from it: the exact command the fake
#      CLI got, run in a checkout of the commit.
run_ic 'k2_intel_compute_start' || fail "submit for the source check" "$(cat "$tmp/out")"
node_src="$tmp/node-src"
git -C "$repo" worktree add -q --detach "$node_src" "$BASE"
cat > "$tmp/run-job.py" <<'PY'
import json, os, sys
argv = json.loads(open(sys.argv[1]).readline())
cmd = argv[argv.index("--") + 1:]
assert cmd[:2] == ["/bin/bash", "-c"] and cmd[-1] == "0.47.4", cmd
os.chdir(sys.argv[2])
os.execv(cmd[0], cmd)
PY
# run_job: that command in $node_src (the repo has no build script: bash
# naming the missing file says the check let it through).
run_job() { src_rc=0; src_out="$(BUILD_TREE="$BASE_TREE" python3 -I "$tmp/run-job.py" "$tmp/k2.argv.jsonl" "$node_src" 2>&1)" || src_rc=$?; }
run_job
if grep -qx "Source: every file is tree $BASE_TREE." <<<"$src_out" && grep -q "scripts/ci/build-macos-intel-unsigned.sh" <<<"$src_out"; then
    pass "submit: the job hashes its checkout (every file, against the tree it builds), then runs the build script"
else
    fail "job source check, clean" "$src_out"
fi
for change in "echo changed >> src/f.txt" "echo new > src/new.txt" "chmod +x src/f.txt" "mkdir src/.git && echo new > src/.git/x"; do
    git -C "$node_src" checkout -q -f . && git -C "$node_src" clean -qfdx
    ( cd "$node_src" && eval "$change" )
    run_job
    if [ "$src_rc" = 1 ] && grep -q "^FATAL: the files here are tree .*, the release builds $BASE_TREE" <<<"$src_out" \
        && ! grep -q "build-macos-intel-unsigned.sh" <<<"$src_out"; then
        pass "submit: '$change' in the checkout: the job stops before it runs anything from it"
    else
        fail "job source check, '$change' (exit $src_rc)" "$src_out"
    fi
done
git -C "$repo" worktree remove --force "$node_src"

# 11b. A job still running at Step 7.2's limit: cancelled, the reason kept for
#      the summary; a failed job the same (both return 1: Step 7.2 decides).
if run_ic 'k2_intel_compute_start; if k2_intel_compute_collect "'"$APP_REL"'"; then echo COLLECTED; fi' STUB_WAIT_RC=124 K2_INTEL_COMPUTE_WAIT_MIN=5 \
    && ! grep -qx COLLECTED "$tmp/out" \
    && grep -qx "k2 compute wait j-intel-123 --timeout 5m" "$tmp/k2.log" && grep -qx "k2 compute cancel j-intel-123 --force" "$tmp/k2.log" \
    && ! grep -q "^k2 compute fetch" "$tmp/k2.log" && grep -q "not done after 5 min" "$tmp/out"; then
    pass "a job not done in K2_INTEL_COMPUTE_WAIT_MIN: the wait is bounded, the job cancelled, nothing fetched"
else
    fail "wait timeout" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
fi
if run_ic 'k2_intel_compute_start; k2_intel_compute_collect "'"$APP_REL"'" || true; echo "FELL_BACK=$K2_INTEL_COMPUTE_FELL_BACK"' STUB_WAIT_RC=124 \
    && grep -q "FELL_BACK=job j-intel-123 not done in 90 min (cancelled)" "$tmp/out"; then
    pass "and the reason is kept for Step 7.2's banner and the summary (K2_INTEL_COMPUTE_FELL_BACK)"
else
    fail "wait timeout reason" "$(cat "$tmp/out")"
fi
if run_ic 'k2_intel_compute_start; k2_intel_compute_collect "'"$APP_REL"'" || true; echo "FELL_BACK=$K2_INTEL_COMPUTE_FELL_BACK"' STUB_WAIT_RC=1 \
    && grep -q "FELL_BACK=job j-intel-123 failed (k2 compute wait exit 1)" "$tmp/out" && ! grep -q "^k2 compute fetch" "$tmp/k2.log"; then
    pass "a failed job: not fetched, the reason kept"
else
    fail "wait failure reason" "$(cat "$tmp/out")"
fi

# 11c. Step 7.2 (release-mac.sh, as written): a compute job that didn't give
#      a verified app is built here only with a banner, or stops with
#      K2_INTEL_COMPUTE_FALLBACK=stop. The build itself is a stand-in.
LEG_STUBS='k2_build_mac_binaries() { echo "LOCAL-BUILD $1"; }; k2_assert_mac_app_arch() { echo "ARCH-CHECK"; return 1; }
source "$ROOT/scripts/lib/release-mac.sh"'
if run_ic "$LEG_STUBS"'; k2_intel_compute_start; k2_intel_app_leg id ent dent dist || true' STUB_WAIT_RC=1 \
    && grep -q "THE INTEL APP IS BUILT ON THIS MAC, NOT ON COMPUTE: job j-intel-123 failed" "$tmp/out" && grep -q "^LOCAL-BUILD " "$tmp/out"; then
    pass "Step 7.2: a failed compute job: built here, with a banner naming why (not quietly)"
else
    fail "7.2 fallback banner" "$(cat "$tmp/out")"
fi
if run_ic "$LEG_STUBS"'; k2_intel_compute_start; if k2_intel_app_leg id ent dent dist; then echo LEG-OK; else echo LEG-FAILED; fi' STUB_WAIT_RC=1 K2_INTEL_COMPUTE_FALLBACK=stop \
    && grep -qx LEG-FAILED "$tmp/out" && grep -q "K2_INTEL_COMPUTE_FALLBACK=stop, so it is not built here" "$tmp/out" && ! grep -q "^LOCAL-BUILD " "$tmp/out"; then
    pass "Step 7.2 with K2_INTEL_COMPUTE_FALLBACK=stop: the release stops, nothing built here"
else
    fail "7.2 fallback stop" "$(cat "$tmp/out")"
fi
if run_ic "$LEG_STUBS"'; unset K2_INTEL_MAC_BUILD; k2_intel_app_leg id ent dent dist || true' \
    && ! grep -q "THE INTEL APP IS BUILT ON THIS MAC" "$tmp/out" && grep -q "^LOCAL-BUILD " "$tmp/out"; then
    pass "Step 7.2 on the default (local): built here, no banner"
else
    fail "7.2 local" "$(cat "$tmp/out")"
fi

# 11g. The collect in the background (0.47.5-rc.6): started at Step 1.6c,
#      it fetches and checks at once, signs and notarizes only after the go
#      (Step 3.9), and Step 7.2 joins it. The signing, notarization, update
#      bundle and disk image parts are stand-ins that log; the fetch, the
#      checks and the unpack are the real ones.
BG_STUBS='source "$ROOT/scripts/lib/release-mac.sh"
_rt_start() { echo "RT-START $1"; }; _rt_end() { echo "RT-END $1 ${2:-0}"; }; _rt_span() { echo "RT-SPAN $1 rc=${5:-0}"; }
_k2_intel_sign_check() { echo "SIGN $1"; [ "${STUB_FAIL_PART:-}" != sign ] || [ -z "${K2_LAUNCH_CHECK_OUT:-}" ]; }
_k2_intel_node_submit() { NODE_X64_NOTARY_ID="11111111-2222-3333-4444-555555555555"; echo "NODE-SUBMIT"; }
# STUB_FAIL_PART fails that part in the background worker only (its own K2_LAUNCH_CHECK_OUT).
_k2_intel_notarize() { echo "NOTARIZE $1 $2"; [ "${STUB_FAIL_PART:-}" != notarize ] || [ -z "${K2_LAUNCH_CHECK_OUT:-}" ]; }
k2_mac_update_bundle() { mkdir -p "$1"; echo tarball > "$1/$K2RN_APP_TARBALL_X64"; echo "UPDATE-BUNDLE $1"; }
_k2_intel_dmg() { DMG_X64_NOTARY_ID="aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"; echo "DMG $2"; }
k2_release_pin_sha256() { echo "PIN $1 expected=${3:-}"; }
k2_build_standalone_macos_daemon() { echo "STANDALONE $2"; }
k2_build_mac_binaries() { echo "LOCAL-BUILD $1"; mkdir -p "$1"; }
k2_assert_mac_app_arch() { return 0; }
k2_standalone_macos_daemon_start() { echo "LEG-STANDALONE-START"; }
k2_standalone_macos_daemon_poll() { return 0; }
k2_standalone_macos_daemon_finish() { echo "LEG-STANDALONE-FINISH"; }
K2RN_APP_TARBALL_X64="K5_x64.app.tar.gz"; K2_SIGN_APPROVAL_DONE=1; K2_INTEL_BG_POLL_SEC=0.2
BG_LOG="$PROJECT_DIR/target/x86_64-apple-darwin/release/intel-collect-bg/log"
bg_part() { cat "$PROJECT_DIR/target/x86_64-apple-darwin/release/intel-collect-bg/part" 2>/dev/null; }
until_part() { local i=0; while [ "$(bg_part)" != "$1" ] && [ "$i" -lt 200 ]; do sleep 0.1; i=$((i + 1)); done; [ "$(bg_part)" = "$1" ]; }'
BG_RUN="$BG_STUBS"'
k2_intel_compute_start
k2_intel_collect_bg_start id ent dent --keychain-profile p
until_part wait-go && echo "WAITING-FOR-GO"
echo "SIGNED-BEFORE-GO=$(grep -c "^SIGN " "$BG_LOG")"
k2_intel_collect_bg_go
if [ "${STUB_FAIL_PART:-}" = "" ]; then
    until_part wait-arm-dmg && echo "WAITING-FOR-ARM-DMG"
    echo "DMG-BEFORE-ARM-DMG=$(grep -c "^DMG " "$BG_LOG")"
fi
echo "== STEP 7.2"
if k2_intel_app_step id ent dent "$PROJECT_DIR/dist" --keychain-profile p; then echo STEP-OK; else echo STEP-FAILED; fi
echo "DMG_X64_NOTARY_ID=${DMG_X64_NOTARY_ID:-} NODE_X64_NOTARY_ID=${NODE_X64_NOTARY_ID:-} FELL_BACK=${K2_INTEL_COMPUTE_FELL_BACK:-} JOB=${K2_INTEL_COMPUTE_JOB:-}"'
if run_ic "$BG_RUN" && grep -qx WAITING-FOR-GO "$tmp/out" && grep -qx "SIGNED-BEFORE-GO=0" "$tmp/out" \
    && grep -qx WAITING-FOR-ARM-DMG "$tmp/out" && grep -qx "DMG-BEFORE-ARM-DMG=0" "$tmp/out" \
    && grep -qx STEP-OK "$tmp/out" && grep -q "^  | SIGN " "$tmp/out" && grep -q "^  | NOTARIZE " "$tmp/out" && grep -q "^  | DMG " "$tmp/out" \
    && grep -qx "DMG_X64_NOTARY_ID=aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee NODE_X64_NOTARY_ID=11111111-2222-3333-4444-555555555555 FELL_BACK= JOB=" "$tmp/out" \
    && grep -q "^PIN x64_tarball expected=[0-9a-f]\{64\}$" "$tmp/out" && grep -q "^STANDALONE .*/dist/k2-daemon-macos-x86_64$" "$tmp/out" && grep -q "^PIN x64_daemon " "$tmp/out" \
    && ! grep -q "^LOCAL-BUILD \|LEG-STANDALONE\|THE INTEL APP IS BUILT ON THIS MAC" "$tmp/out" \
    && grep -qx "RT-START 7.2:join" "$tmp/out" && grep -qx "RT-END 7.2:join 0" "$tmp/out" && grep -qx "RT-SPAN 7.2:collect-bg rc=0" "$tmp/out" \
    && [ "$(grep -n "^== STEP 7.2" "$tmp/out" | cut -d: -f1)" -lt "$(grep -n "^RT-START 7.2:join" "$tmp/out" | cut -d: -f1)" ] \
    && [ "$(grep -n "^k2 compute fetch" "$tmp/k2.log" | wc -l | tr -d ' ')" = 1 ]; then
    pass "background collect: fetched and checked at once, nothing signed before the go, no disk image before the Apple silicon one; Step 7.2 joins it (7.2:join, 7.2:collect-bg rows), pins the update bundle, builds the standalone daemon; no local build"
else
    fail "background collect then join" "$(cat "$tmp/out")"
fi
if run_ic "$BG_RUN" STUB_FAIL_PART=notarize \
    && grep -qx STEP-OK "$tmp/out" && grep -q "background collect failed at 'notarize'" "$tmp/out" \
    && grep -q "THE INTEL APP IS BUILT ON THIS MAC, NOT ON COMPUTE: the background collect failed at 'notarize'" "$tmp/out" \
    && grep -q "^LOCAL-BUILD " "$tmp/out" && grep -q "^LEG-STANDALONE-START" "$tmp/out" && grep -q "^DMG " "$tmp/out"; then
    pass "background collect failed (at notarize): Step 7.2 says which part, then builds here with the banner"
else
    fail "background failure then local fallback" "$(cat "$tmp/out")"
fi
if run_ic "$BG_RUN" STUB_FAIL_PART=notarize K2_INTEL_COMPUTE_FALLBACK=stop \
    && grep -qx STEP-FAILED "$tmp/out" && grep -q "K2_INTEL_COMPUTE_FALLBACK=stop, so it is not built here" "$tmp/out" && ! grep -q "^LOCAL-BUILD " "$tmp/out"; then
    pass "background collect failed with K2_INTEL_COMPUTE_FALLBACK=stop: the release stops, nothing built here"
else
    fail "background failure stop" "$(cat "$tmp/out")"
fi
if run_ic "$BG_RUN" FAKE_ART="$tmp/art-placeholder-daemon" \
    && grep -qx STEP-OK "$tmp/out" && grep -q "background collect failed at 'collect'" "$tmp/out" && grep -q "^LOCAL-BUILD " "$tmp/out" \
    && ! grep -q "^  | SIGN " "$tmp/out"; then
    pass "a fetched app that doesn't check out: failed at 'collect', never signed, built here"
else
    fail "background collect check failure" "$(cat "$tmp/out")"
fi
if run_ic "$BG_RUN" K2_RELEASE_INTEL_COLLECT_BG=0 \
    && grep -qx STEP-OK "$tmp/out" && ! grep -q "background collect" "$tmp/out" && ! grep -q "RT-START 7.2:join" "$tmp/out" \
    && [ "$(grep -n "^== STEP 7.2" "$tmp/out" | cut -d: -f1)" -lt "$(grep -n "Using unsigned Intel app built on macOS compute" "$tmp/out" | cut -d: -f1)" ] \
    && grep -q "^SIGN " "$tmp/out" && grep -q "^LEG-STANDALONE-START" "$tmp/out" && ! grep -q "^LOCAL-BUILD " "$tmp/out"; then
    pass "K2_RELEASE_INTEL_COLLECT_BG=0: no worker; Step 7.2 collects, signs and notarizes in order, as before"
else
    fail "off switch" "$(cat "$tmp/out")"
fi
if run_ic "$BG_STUBS"'
k2_intel_compute_start; K2_SIGN_APPROVAL_DONE=0
k2_intel_collect_bg_start id ent dent p; echo "PID=${K2_INTEL_BG_PID:-none} DIR=${K2_INTEL_BG_DIR:-none}"' \
    && grep -qx "PID=none DIR=none" "$tmp/out" && grep -q "signing approval (Step 1.55) isn't in force yet" "$tmp/out"; then
    pass "no signing approval in force: no background worker (Step 7.2 collects it)"
else
    fail "approval gate" "$(cat "$tmp/out")"
fi
if run_ic "$BG_STUBS"'
k2_intel_compute_start
k2_intel_collect_bg_start id ent dent p
pid="$K2_INTEL_BG_PID"; sleep 0.5
kill -0 "$pid" 2>/dev/null && echo "RUNNING"
kids="$(pgrep -P "$pid" | tr "\n" " ")"
k2_intel_collect_bg_kill
sleep 0.3
alive=""; for p in $pid $kids; do kill -0 "$p" 2>/dev/null && alive="$alive $p"; done
echo "ALIVE=[${alive}] PID=[${K2_INTEL_BG_PID}]"' STUB_WAIT_SLEEP=30 \
    && grep -qx RUNNING "$tmp/out" && grep -qxF "ALIVE=[] PID=[]" "$tmp/out" && ! grep -q "^k2 compute fetch" "$tmp/k2.log"; then
    pass "the EXIT trap's k2_intel_collect_bg_kill stops the worker and what it runs (k2 compute wait), mid-wait"
else
    fail "trap stops the worker" "$(cat "$tmp/out")"
fi
python3 -I - "$ROOT/scripts/release.sh" "$ROOT/scripts/lib/release-mac.sh" <<'PY' \
    && pass "release.sh: started after each k2_intel_compute_start, the go after Step 3.9 (before Step 4), joined at Step 7.2, stopped by the EXIT trap (which deletes no tag)" \
    || fail "background collect wiring"
import re, sys
rel, rmac = open(sys.argv[1]).read(), open(sys.argv[2]).read()
start = 'k2_intel_collect_bg_start "$SIGNING_IDENTITY" "$ENTITLEMENTS" "$DAEMON_ENTITLEMENTS" "${NOTARY_AUTH[@]}" || exit 1'
assert rel.count(start) == 2
for m in re.finditer(re.escape(start), rel):
    assert 'k2_intel_compute_start || exit 1' in rel[m.start() - 400:m.start()], m.start()
approval = rel.index('K2_SIGN_APPROVAL_DONE=1')
assert approval < rel.index(start)
gates = rel.index('    k2_gates_bg_collect\n')
go = rel.index('k2_intel_collect_bg_go\n', gates)
step4 = rel.index('# ── Step 4: Notarize app via ZIP ──')
assert gates < go < step4
step6 = rel.index('# ── Step 6: Create DMG from notarized app ──')
step7 = rel.index('# ── Step 7: Notarize DMG ──')
mark = rel.index('k2_intel_collect_bg_mark arm-dmg-done')
assert step6 < mark < step7 and rel.rfind('    _rt_skip 6\nfi\n', 0, mark) > step6
assert rel.count('k2_intel_app_step "$SIGNING_IDENTITY"') == 1 and 'k2_intel_app_leg "$SIGNING_IDENTITY"' not in rel
trap = re.search(r'^k2_arch_gate_on_exit\(\) \{(.*?)^\}', rel, re.M | re.S).group(1)
assert '\n    k2_intel_collect_bg_kill || true\n' in trap
kill = re.search(r'^k2_intel_collect_bg_kill\(\) \{(.*?)^\}', rmac, re.M | re.S).group(1)
assert 'tag' not in kill and 'gh ' not in kill and 'git ' not in kill
# Nothing it signs or notarizes comes before the go file in the worker.
w = re.search(r'^k2_intel_collect_bg_start\(\) \{(.*?)^\}', rmac, re.M | re.S).group(1)
gofile = w.index('while [ ! -f "$d/go" ]')
for part in ('_k2_intel_sign_check', '_k2_intel_node_submit', '_k2_intel_notarize', 'k2_mac_update_bundle', '_k2_intel_dmg'):
    assert gofile < w.index(part), part
assert w.index('while [ ! -f "$d/arm-dmg-done" ]') < w.index('_k2_intel_dmg')
assert 'k2_release_pin_sha256' not in w, "the pins file is the release shell's alone"
PY

# 11d. The preflight (release.sh, before the approval and the gate jobs): an
#      opt-in that can't run stops there; no gate job on the Intel node.
pre_stops() {
    local label="$1" want="$2"; shift 2
    if run_ic 'k2_intel_compute_preflight' "$@"; then
        fail "$label should stop" "$(cat "$tmp/out")"
    elif grep -q -- "$want" "$tmp/out" && [ ! -s "$tmp/k2.log" ]; then
        pass "preflight: $label: stops before anything is sent"
    else
        fail "preflight $label" "$(cat "$tmp/out")"
    fi
}
pre_stops "the vitest gate pinned to the Intel node" "pins the vitest gate to the Intel node" K2_RELEASE_VITEST_NODE=mac-node-1
pre_stops "the macOS check sent to the Intel node" "sends the macOS cargo check to the Intel node" K2_RELEASE_MAC_CHECK=compute K2_RELEASE_MAC_CHECK_NODE=mac-node-1
pre_stops "a zone list without K2_INTEL_COMPUTE_ZONES=env" "set K2_INTEL_COMPUTE_ZONES=env too" K2_INTEL_COMPUTE_ZONES=
pre_stops "no node" "needs K2_INTEL_MAC_NODE" K2_INTEL_MAC_NODE=
if run_ic 'k2_intel_compute_preflight' K2_RELEASE_VITEST_NODE=linux-node-1 && grep -q "Intel Mac app: on compute node mac-node-1" "$tmp/out" && [ ! -s "$tmp/k2.log" ]; then
    pass "preflight: a good opt-in (vitest on another node) passes and says where Intel builds"
else
    fail "preflight ok" "$(cat "$tmp/out")"
fi
if run_ic 'k2_intel_compute_preflight' K2_INTEL_MAC_BUILD= K2_INTEL_COMPUTE_ZONES= K2_GMAIL_CLIENT_ID= && [ ! -s "$tmp/out" ]; then
    pass "preflight: the default (local) checks nothing and says nothing"
else
    fail "preflight local" "$(cat "$tmp/out")"
fi

# 11e. On an older k2 CLI (no --tier), the ci queue tier is --gate.
if run_ic 'source "$ROOT/scripts/lib/compute-tier.sh"; K2_COMPUTE_CLI_HAS_TIER=0; k2_intel_compute_start' \
    && python3 -I -c 'import json,sys; a=json.loads(open(sys.argv[1]).readline()); assert "--gate" in a and "--tier" not in a, a' "$tmp/k2.argv.jsonl"; then
    pass "an older k2 CLI: --gate (the same first place in the queue) instead of --tier ci"
else
    fail "tier on old CLI" "$(cat "$tmp/out"); $(head -1 "$tmp/k2.argv.jsonl")"
fi

# 12. Abort cancels the in-flight job with --force.
if run_ic 'k2_intel_compute_start; k2_intel_compute_cancel' && grep -qx "k2 compute cancel j-intel-123 --force" "$tmp/k2.log"; then
    pass "k2_intel_compute_cancel cancels in-flight compute job on abort"
else
    fail "cancel" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
fi

# 13. Dry-run skips submit completely.
if run_ic 'k2_intel_compute_start; [ -z "$K2_INTEL_COMPUTE_JOB" ]' K2_RELEASE_DRY=1 && [ ! -s "$tmp/k2.log" ]; then
    pass "dry-run skips compute submit cleanly"
else
    fail "dry-run skip" "$(cat "$tmp/out")"
fi

# 14. Unset K2_INTEL_MAC_BUILD = local: nothing goes to compute.
if run_ic 'unset K2_INTEL_MAC_BUILD K2_INTEL_MAC_NODE; source "$ROOT/scripts/lib/release-intel-compute.sh"; [ "$K2_INTEL_MAC_BUILD" = local ]; k2_intel_compute_start; [ -z "$K2_INTEL_COMPUTE_JOB" ]' \
    && [ ! -s "$tmp/k2.log" ] && [ ! -e "$repo/.k2" ]; then
    pass "default (K2_INTEL_MAC_BUILD unset) is local: no compute submit, no preset written"
else
    fail "default local" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
fi

# 15. compute without a pinned node, an unknown mode or a flag-shaped node
#     name stops the run (release.sh: k2_intel_compute_start || exit 1),
#     submits nothing and writes no preset.
stops() {
    local label="$1" want="$2"; shift 2
    if run_ic 'k2_intel_compute_start' "$@"; then
        fail "$label should return non-zero" "$(cat "$tmp/out")"
    elif grep -q -- "$want" "$tmp/out" && [ ! -s "$tmp/k2.log" ] && [ ! -e "$repo/.k2" ]; then
        pass "$label: refused, nothing submitted"
    else
        fail "$label message" "$(cat "$tmp/out"); log=$(cat "$tmp/k2.log")"
    fi
}
stops "K2_INTEL_MAC_BUILD=compute without K2_INTEL_MAC_NODE" "needs K2_INTEL_MAC_NODE" K2_INTEL_MAC_NODE=
stops "unknown K2_INTEL_MAC_BUILD" "must be local or compute" K2_INTEL_MAC_BUILD=remote
stops "flag-shaped K2_INTEL_MAC_NODE" "is not a node name" K2_INTEL_MAC_NODE=--os
stops "K2_INTEL_MAC_NODE with a space" "is not a node name" "K2_INTEL_MAC_NODE=mac-node-1 --os"
# The checks come before the dry-run skip: a dry run with a bad opt-in stops too.
stops "dry run, compute without a node" "needs K2_INTEL_MAC_NODE" K2_INTEL_MAC_NODE= K2_RELEASE_DRY=1

# 16. Collect refuses a job that wasn't exclusive or ran on another node.
refuse "a job whose plan was not exclusive" "plan was not exclusive" STUB_NOT_EXCLUSIVE=1
refuse "a job that ran on another node" "not the pinned node mac-node-1" STUB_NODE=mac-node-2
refuse "a job record with no node" "not the pinned node mac-node-1" STUB_NODE=

# 17. Collect refuses archive members outside the bundle. Each archive has a
#     SHA256SUMS.txt, a build-info.json ("baked") and a signed receipt that
#     all match it, so only the member check stands between it and the unpack.
outside="$tmp/outside-target"
make_bad() {
    local kind="$1" dir="$tmp/bad-$1"
    mkdir -p "$dir/dist-intel-unsigned"
    python3 -I - "$dir/dist-intel-unsigned/K5.app.tar.gz" "$kind" "$outside" <<'PY'
import io, sys, tarfile
path, kind, outside = sys.argv[1:4]
def add_file(tf, name, data=b"x\n"):
    ti = tarfile.TarInfo(name); ti.size = len(data); tf.addfile(ti, io.BytesIO(data))
with tarfile.open(path, "w:gz") as tf:
    add_file(tf, "K5.app/Contents/MacOS/k2")
    if kind == "abs":
        add_file(tf, outside + "/planted")
    elif kind == "dotdot":
        add_file(tf, "K5.app/../../../../planted")
    elif kind == "symlink":
        ti = tarfile.TarInfo("K5.app/Contents/escape"); ti.type = tarfile.SYMTYPE; ti.linkname = "../../../../.."
        tf.addfile(ti)
    elif kind == "abslink":
        ti = tarfile.TarInfo("K5.app/Contents/escape"); ti.type = tarfile.SYMTYPE; ti.linkname = outside
        tf.addfile(ti)
    elif kind == "hardlink":
        ti = tarfile.TarInfo("K5.app/Contents/hard"); ti.type = tarfile.LNKTYPE; ti.linkname = outside + "/planted"
        tf.addfile(ti)
    elif kind == "fifo":
        ti = tarfile.TarInfo("K5.app/Contents/pipe"); ti.type = tarfile.FIFOTYPE
        tf.addfile(ti)
    elif kind == "sibling":
        add_file(tf, "Other.app/Contents/MacOS/k2")
    else:
        sys.exit("unknown kind " + kind)
PY
    write_bi "$dir" baked
}
for kind in abs dotdot symlink abslink hardlink fifo sibling; do
    rm -rf "$outside"
    make_bad "$kind"
    refuse "archive with a $kind member" "archive member refused" FAKE_ART="$tmp/bad-$kind"
    if grep -q "holds a path outside K5.app" "$tmp/out" && [ ! -e "$outside" ] \
        && ! grep -q "Unpacked verified" "$tmp/out"; then
        pass "archive with a $kind member: nothing unpacked, nothing written outside"
    else
        fail "archive $kind unpack" "$(cat "$tmp/out")"
    fi
done

bash -n "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" && bash -n "$ROOT/scripts/lib/release-intel-compute.sh" \
    && pass "bash -n scripts" || fail "bash -n"

echo ""
echo "release-intel-compute: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
