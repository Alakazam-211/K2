#!/usr/bin/env bash
# scripts/k5-feed.sh: K5's
# release onto dl.k5.dev (write-once files, then the pointers, signature
# first when signed; every file read back over its public URL, the pointers
# at the brand's own feed URLs), the GitHub fallback tag k5-feed (never
# Latest, never K2's), and release-complete.json. Brand k2 does nothing.
#
# How: a gh stand-in keeps releases as folders; a curl stand-in plays k2dl
# (PUT: the token header, sha256, write-once 409, signature-first 409) and
# the public web (GET), serving k2dl's paths at the brand's URLs the way
# K2 Web's Caddy is asked to. The script runs from a small git repo copy
# with the release tag (complete checks the commit). Hermetic, loud.
# Bites: K5_FEED_SCRIPT names another copy of the script.
# Run with: bash tests/packaging/k5-feed.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="${K5_FEED_SCRIPT:-$ROOT/scripts/k5-feed.sh}"
command -v minisign >/dev/null || { echo "FAIL: minisign is needed" >&2; exit 1; }
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k5-feed-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
FAKE="$WORK/github"; WEB="$WORK/web"; STUBS="$WORK/stubs"; LOG="$WORK/calls.log"; R="$WORK/repo"
mkdir -p "$FAKE" "$WEB" "$STUBS"
REPO="Alakazam-211/K2"
V=0.47.0
DL="https://dl.k5.dev/k5/releases/download"
GH="https://github.com/Alakazam-211/K2/releases/download"
GH2="https://github.com/AlakazamLabs/K5/releases/download"

# The repo copy the script runs from (its tag v0.47.0 is the release commit).
mkdir -p "$R/scripts/lib" "$R/crates/k2-release-keys/src" "$R/brand"
cp "$SCRIPT" "$R/scripts/k5-feed.sh"
cp "$ROOT/scripts/lib/release-repo.sh" "$ROOT/scripts/lib/sign-updater.sh" "$ROOT/scripts/lib/k2-signer.sh" "$R/scripts/lib/"
cp "$ROOT/scripts/brand-values.mjs" "$R/scripts/"
# The committed leg exceptions (0.47.3: Intel Mac app and Linux deferred).
cp "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" "$R/scripts/"
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" "$R/brand/"
# Brand k5's root-helper installer (check_local compares the release's
# with the copy this checkout makes): the real maker and its source.
mkdir -p "$R/scripts/brand"
cp "$ROOT/scripts/install-root-helper.sh" "$R/scripts/"
cp "$ROOT/scripts/brand/root-helper-copy.sh" "$ROOT/scripts/brand/release-fallback.block" "$R/scripts/brand/"
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/root-helper-copy.sh" "$WORK/k5-rh/install-root-helper.sh" >/dev/null
minisign -G -W -p "$WORK/u2.pub" -s "$WORK/u2.key" >/dev/null 2>&1
PUB="$(sed -n 2p "$WORK/u2.pub")"
KID="$(python3 -I -c 'import base64,sys; print(base64.b64decode(sys.argv[1])[2:10][::-1].hex().upper())' "$PUB")"
cp "$ROOT/crates/k2-release-keys/src/lib.rs" "$R/crates/k2-release-keys/src/"
# The tree whose update keys check signatures (K2_UPDATER_SRC_ROOT): the test key.
KEYTREE="$WORK/keytree"; mkdir -p "$KEYTREE/crates/k2-release-keys/src"
printf '// BEGIN UPDATER_KEYS\nTrustedKey {\n        role: "primary",\n        key_id: "%s",\n        public_key_b64: "%s",\n    },\n// END UPDATER_KEYS\n' "$KID" "$PUB" \
    >"$KEYTREE/crates/k2-release-keys/src/lib.rs"
git -C "$R" init -q && git -C "$R" add -A && git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -qm t && git -C "$R" tag "v$V"
COMMIT="$(git -C "$R" rev-parse HEAD)"

cat >"$STUBS/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >>"$CALL_LOG"
[ "${1:-}" = release ] || { echo "gh stand-in: $*" >&2; exit 2; }
sub="$2"; tag="$3"; shift 3
pats=(); dir=""; files=(); flags=""
while [ $# -gt 0 ]; do
    case "$1" in
        -R|--repo) [ "$2" = "$GH_WANT_REPO" ] || { echo "gh stand-in: repo $2" >&2; exit 2; }; shift 2 ;;
        -p) pats+=("$2"); shift 2 ;;
        -D) dir="$2"; shift 2 ;;
        --clobber) shift ;;
        --title|--notes) shift 2 ;;
        --prerelease|--latest=false) flags="$flags $1"; shift ;;
        *) files+=("$1"); shift ;;
    esac
done
rel="$GH_FAKE/$tag"
case "$sub" in
    view) [ -d "$rel" ] ;;
    create) [ ! -d "$rel" ] || exit 1; mkdir -p "$rel"; echo "$flags" >"$rel.flags" ;;
    upload) [ -d "$rel" ] || exit 1; for f in "${files[@]}"; do cp "$f" "$rel/"; done ;;
    download)
        [ -d "$rel" ] || { echo "release not found" >&2; exit 1; }
        mkdir -p "$dir"; n=0
        [ "${#pats[@]}" -gt 0 ] || pats=("*")
        for p in "${pats[@]}"; do for f in "$rel"/$p; do [ -f "$f" ] && { cp "$f" "$dir/"; n=$((n + 1)); }; done; done
        [ "$n" -gt 0 ] || { echo "no assets match" >&2; exit 1; } ;;
    *) exit 2 ;;
esac
EOF
cat >"$STUBS/curl" <<'EOF'
#!/usr/bin/env bash
# k2dl (PUT on $DL_API) and the public web ($WEB_ROOT/<host>/<path>).
# -D gets the response headers, -w the status (-f: exit 22 at >= 400).
# THROTTLE_N > 0: the first THROTTLE_N requests (per method and URL) to a
# URL matching THROTTLE_MATCH answer 429, with Retry-After: THROTTLE_RA when
# set. TIME_LOG: one "<epoch seconds> <method> <url>" line per request.
method=GET; out=""; url=""; data=""; hdrs=(); dump=""; wcode=0; failf=0
while [ $# -gt 0 ]; do
    case "$1" in
        -X) method="$2"; shift 2 ;;
        -o) out="$2"; shift 2 ;;
        -w) wcode=1; shift 2 ;;
        -D) dump="$2"; shift 2 ;;
        --data-binary) data="${2#@}"; shift 2 ;;
        -H) hdrs+=("$2"); shift 2 ;;
        --proto|--proto-redir|--max-redirs|--connect-timeout) shift 2 ;;
        -*) case "$1" in --*) ;; *f*) failf=1 ;; esac; shift ;;
        *) url="$1"; shift ;;
    esac
done
if [ -n "${TIME_LOG:-}" ]; then # bash 5's clock when it has one (no spawn), else python3
    now="${EPOCHREALTIME:-}"; [ -n "$now" ] || now="$(python3 -I -c 'import time; print("%.3f" % time.time())')"
    echo "${now/,/.} $method $url" >>"$TIME_LOG"
fi
echo "curl $method $url" >>"$CALL_LOG"
case "$url" in https://*) ;; *) exit 1 ;; esac
status() { # status <code> [Retry-After]: the header dump and the -w code
    [ -z "$dump" ] || { printf 'HTTP/1.1 %s X\r\n' "$1"; [ -z "${2:-}" ] || printf 'Retry-After: %s\r\n' "$2"; printf '\r\n'; } >"$dump"
    [ "$wcode" -eq 0 ] || printf '%s' "$1"
}
if [ "${THROTTLE_N:-0}" -gt 0 ] && [[ "$url" == $THROTTLE_MATCH ]]; then
    key="$THROTTLE_STATE/$method-$(printf '%s' "$url" | shasum | cut -c1-16)"
    n="$(cat "$key" 2>/dev/null || echo 0)"
    if [ "$n" -lt "$THROTTLE_N" ]; then
        echo $((n + 1)) >"$key"
        [ -z "$out" ] || printf '{"error":"rate_limited"}' >"$out"
        if [ "$method" = GET ] && [ "$failf" -eq 1 ]; then exit 22; fi
        status 429 "${THROTTLE_RA:-}"; exit 0
    fi
fi
if [ "$method" = PUT ]; then
    auth=""; shaw=""
    for h in "${hdrs[@]}"; do
        case "$h" in
            @*) auth="$(cat "${h#@}")" ;;
            X-Content-SHA256:*) shaw="${h#X-Content-SHA256: }" ;;
        esac
    done
    reply() { printf '%s' "$2" >"$out"; status "$1"; exit 0; }
    [ "$auth" = "Authorization: Bearer $DL_TOKEN" ] || reply 401 '{"error":"unauthorized"}'
    [ "$(shasum -a 256 "$data" | awk '{print $1}')" = "$shaw" ] || reply 422 '{"error":"sha_mismatch"}'
    path="${url#"$DL_API"/}"
    [ "$path" != "$url" ] || reply 404 '{"error":"not_found"}'
    [ ! -f "$DL_DOWN" ] || reply 503 '{"error":"busy"}'
    case "$path" in
        download/v*/*) v="${path#download/v}"; v="${v%%/*}"; f="${path##*/}"
            dest="$WEB_ROOT/dl.k5.dev/k5/releases/download/v$v/$f"
            if [ -f "$dest" ]; then cmp -s "$dest" "$data" && reply 200 '{}' || reply 409 '{"error":"immutable"}'; fi ;;
        */*) reply 400 '{"error":"bad_name"}' ;;
        *) dest="$WEB_ROOT/dl.k5.dev/k5/releases/latest/download/$path"
            case "$path" in *.minisig) ;; *)
                if [ -f "$SIGNED_REQUIRED" ] && [ ! -f "$dest.minisig.fresh" ]; then reply 409 '{"error":"signature_required"}'; fi
                rm -f "$dest.minisig.fresh" ;; esac ;;
    esac
    mkdir -p "$(dirname "$dest")"; cp "$data" "$dest"
    case "$path" in *.minisig) touch "${dest%.minisig}.minisig.fresh" ;; esac
    reply 201 '{}'
fi
f="$WEB_ROOT/${url#https://}"
if [ ! -f "$f" ]; then
    [ "$failf" -eq 0 ] || exit 22
    printf 'not found' >"$out"; status 404; exit 0
fi
cp "$f" "$out"
status 200
EOF
# K2's successor note (k2-successor.sh live, tested in k2-successor.sh):
# live unless $NOTE_STATE names a file saying otherwise.
cat >"$STUBS/successor" <<'EOF'
#!/usr/bin/env bash
echo "successor $*" >>"$CALL_LOG"
state="live"; [ -f "$NOTE_STATE" ] && state="$(cat "$NOTE_STATE")"
[ "$state" = live ] && { echo "k2-successor: live: (stand-in)"; exit 0; }
echo "k2-successor: the note is $state (stand-in)" >&2
exit 1
EOF
chmod +x "$STUBS/gh" "$STUBS/curl" "$STUBS/successor"
echo "tok-123" >"$WORK/token"; chmod 600 "$WORK/token"
echo dark >"$WORK/note.dark"; echo "not published" >"$WORK/note.none"

# release <version>: v<version> on the fake GitHub, its manifests at dl.k5.dev URLs.
release() {
    local v="$1" d="$FAKE/v$1"
    rm -rf "$d"; mkdir -p "$d"
    echo "app $v" >"$d/K5.app.tar.gz"; echo "sig" >"$d/K5.app.tar.gz.sig"
    echo "dmg $v" >"$d/K5_${v}_aarch64.dmg"
    echo "daemon $v" >"$d/k2-daemon-linux-x86_64"; echo "sig2" >"$d/k2-daemon-linux-x86_64.sig2"
    printf '%064d  K5_%s_amd64.deb\n' 0 "$v" >"$d/SHA256SUMS-linux-x86_64.txt"
    cp "$WORK/k5-rh/install-root-helper.sh" "$d/"
    printf '{"version":"%s","platforms":{"darwin-aarch64":{"url":"%s/v%s/K5.app.tar.gz","signature":"s"}}}\n' "$v" "$GH" "$v" >"$d/latest.json"
    printf '{"version":"%s","artifacts":{"linux-x86_64":{"url":"%s/v%s/k2-daemon-linux-x86_64","sig2":"%s/v%s/k2-daemon-linux-x86_64.sig2"}}}\n' "$v" "$GH" "$v" "$GH2" "$v" >"$d/daemon-latest.json"
}
run() { # run [env...] -- args
    local envs=()
    while [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
    : >"$LOG"
    set +e
    OUT="$(env PATH="$STUBS:$PATH" CALL_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" WEB_ROOT="$WEB" \
        DL_API="https://api.dl.test/feeds/k5" K5_DL_API="https://api.dl.test/feeds/k5" DL_TOKEN="tok-123" \
        DL_DOWN="$WORK/dl.down" SIGNED_REQUIRED="$WORK/signed.required" K5_DL_BACKOFF=0 K5_DL_PACE_MS=0 \
        K2_UPDATER_SRC_ROOT="$KEYTREE" K5_FEED_SUCCESSOR_SCRIPT="$STUBS/successor" NOTE_STATE="$WORK/note.live" \
        ${envs[@]+"${envs[@]}"} bash "$R/scripts/k5-feed.sh" "$@" 2>&1)"
    RC=$?
    set -e
}
K5=(K2_BRAND_DIR=brand/k5)
TOK=(K5_DL_TOKEN_FILE="$WORK/token")
refused() { if [ "$RC" -ne 0 ] && printf '%s' "$OUT" | grep -qF -- "$2"; then ok "$1"; else bad "$1 (exit $RC)"; show "$OUT"; fi; }
puts() { grep -c '^curl PUT' "$LOG" || true; }

echo "== brand k2 (and any GitHub brand): nothing to do =="
release "$V"
for verb in "dl $V" "github $V" "complete $V --commit $COMMIT" "local $FAKE/v$V $V"; do
    # shellcheck disable=SC2086
    run -- $verb
    [ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "releases on GitHub" && [ ! -s "$LOG" ] \
        && ok "brand k2: $verb: exit 0, no call" || { bad "brand k2: $verb (exit $RC)"; show "$OUT"; }
done

echo "== local and files: the per-release list =="
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
[ "$RC" -eq 0 ] && ok "local: K5 v$V's files" || { bad "local: exit $RC"; show "$OUT"; }
run "${K5[@]}" -- files "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(printf '%s\n' "$OUT" | grep -c .)" = 9 ] && printf '%s\n' "$OUT" | grep -qx latest.json \
    && printf '%s\n' "$OUT" | grep -qx install-root-helper.sh \
    && ok "files: the release's 9 files, listed" || { bad "files"; show "$OUT"; }
release 0.46.20
run "${K5[@]}" -- local "$FAKE/v0.46.20" 0.46.20
refused "a K2 version is refused" "is a K2 version"
release "$V"
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["platforms"]["darwin-aarch64"]["url"]="https://github.com/Someone/Fork/releases/download/v0.47.0/K5.app.tar.gz"; json.dump(m,open(sys.argv[1],"w"))' "$FAKE/v$V/latest.json"
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
refused "a manifest URL off the brand's download base is refused (installs would never fetch it from dl.k5.dev)" "not a file under"
release "$V"
rm "$FAKE/v$V/k2-daemon-linux-x86_64.sig2"
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
refused "a file the manifests name but the release lacks is refused" "doesn't have"
release "$V"
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["version"]="0.47.1"; json.dump(m,open(sys.argv[1],"w"))' "$FAKE/v$V/daemon-latest.json"
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
refused "a manifest naming another version is refused" "names version '0.47.1'"
release "$V"
rm "$FAKE/v$V/install-root-helper.sh"
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
refused "a release without install-root-helper.sh is refused" "install-root-helper.sh is missing from v$V"
cp "$ROOT/scripts/install-root-helper.sh" "$FAKE/v$V/"
run "${K5[@]}" -- local "$FAKE/v$V" "$V"
refused "brand k2's install-root-helper.sh (GitHub only) on a K5 release is refused" "is not brand k5's copy"
release "$V"

echo "== dl: upload, then read every file back over the public URLs =="
run "${K5[@]}" -- dl "$V" --repo "$REPO" --dry-run
[ "$RC" -eq 0 ] && [ "$(puts)" = 0 ] && ok "--dry-run: nothing uploaded" || { bad "--dry-run"; show "$OUT"; }
run "${K5[@]}" -- dl "$V" --repo "$REPO"
refused "no token file: refused before any upload" "K5_DL_TOKEN_FILE"
[ "$(puts)" = 0 ] && ok "  (and nothing was uploaded)" || bad "uploaded without a token"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "dl: exit 0" || { bad "dl: exit $RC"; show "$OUT"; }
mkdir -p "$WORK/feedcopy"
cp "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" "$WEB/dl.k5.dev/k5/releases/latest/download/daemon-latest.json" "$WORK/feedcopy/"
python3 -I - "$WORK/feedcopy" "$FAKE/v$V" "$DL/v$V" <<'PY' && ok "the pointers name the files at dl.k5.dev (both repo names' GitHub URLs turned), nothing else changed" || bad "the pointers' URLs"
import json, sys
fc, rel, base = sys.argv[1:]
a = json.load(open(fc + "/latest.json")); d = json.load(open(fc + "/daemon-latest.json"))
assert a["platforms"]["darwin-aarch64"]["url"] == base + "/K5.app.tar.gz", a
assert d["artifacts"]["linux-x86_64"]["url"] == base + "/k2-daemon-linux-x86_64", d
assert d["artifacts"]["linux-x86_64"]["sig2"] == base + "/k2-daemon-linux-x86_64.sig2", d
ra = json.load(open(rel + "/latest.json"))
ra["platforms"]["darwin-aarch64"]["url"] = a["platforms"]["darwin-aarch64"]["url"]
assert ra == a, (ra, a)
PY
cmp -s "$FAKE/v$V/latest.json" "$WEB/dl.k5.dev/k5/releases/download/v$V/latest.json" \
    && ok "the versioned latest.json is the release's own file" || bad "the versioned latest.json"
cmp -s "$WORK/k5-rh/install-root-helper.sh" "$WEB/dl.k5.dev/k5/releases/download/v$V/install-root-helper.sh" \
    && grep -q '^curl GET https://dl.k5.dev/k5/releases/download/v0.47.0/install-root-helper.sh$' "$LOG" \
    && ok "dl.k5.dev serves brand k5's install-root-helper.sh (read back)" || bad "install-root-helper.sh on dl.k5.dev"
[ "$(puts)" = 11 ] && ok "9 files + 2 pointers uploaded" || { bad "uploads: $(puts)"; show "$(cat "$LOG")"; }
last_file="$(grep -n '^curl PUT .*/download/' "$LOG" | tail -n1 | cut -d: -f1)"
first_ptr="$(grep -n '^curl PUT https://api.dl.test/feeds/k5/[a-z-]*latest.json$' "$LOG" | head -n1 | cut -d: -f1)"
[ -n "$last_file" ] && [ -n "$first_ptr" ] && [ "$last_file" -lt "$first_ptr" ] \
    && ok "the pointers move only after every file is up" || { bad "upload order"; show "$(cat "$LOG")"; }
grep -q "^curl GET https://dl.k5.dev/k5/releases/latest/download/latest.json$" "$LOG" \
    && grep -q "^curl GET https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json$" "$LOG" \
    && ok "the pointers are read back at the brand's own feed URLs" || { bad "pointer read-back"; show "$(cat "$LOG")"; }
[ "$(grep -c '^curl GET https://dl.k5.dev/k5/releases/download/v0.47.0/' "$LOG")" = 9 ] \
    && ok "every versioned file is read back exactly once over https://dl.k5.dev (no duplicate manifest-URL GET)" || { bad "file read-back count: $(grep -c '^curl GET https://dl.k5.dev/k5/releases/download/v0.47.0/' "$LOG")"; show "$(cat "$LOG")"; }
! grep -q 'tok-123' "$LOG" && ! printf '%s' "$OUT" | grep -q 'tok-123' && ok "the token is never on a command line or in the output" || bad "the token leaked"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "dl again (same bytes): fine (write-once answers 200)" || { bad "dl again: exit $RC"; show "$OUT"; }

echo "== dl refuses =="
echo "changed" >"$FAKE/v$V/K5_${V}_aarch64.dmg"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
refused "a different file under a published name: 409 immutable, pointers not moved" "the pointers were not moved"
! grep -q '^curl PUT https://api.dl.test/feeds/k5/latest.json$' "$LOG" && ok "  (no pointer PUT)" || bad "a pointer moved after a refused file"
release "$V"
rm -rf "$WEB"; mkdir -p "$WEB"
echo "wrong" >"$WORK/badtoken"
run "${K5[@]}" K5_DL_TOKEN_FILE="$WORK/badtoken" -- dl "$V" --repo "$REPO"
refused "a wrong token: 401, refused" "HTTP 401"
touch "$WORK/dl.down"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
refused "dl.k5.dev busy: tried 6 times, then refused" "after 6 tries"
rm -f "$WORK/dl.down"
# A file the public URL doesn't serve back fails the read-back.
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "after the refusals, a clean run goes up" || { bad "clean run: exit $RC"; show "$OUT"; }
python3 -I - "$STUBS/curl" <<'PY'
import sys
p = sys.argv[1]; s = open(p).read()
s = s.replace('f="$WEB_ROOT/${url#https://}"', 'f="$WEB_ROOT/${url#https://}"; case "$url" in */v0.47.0/K5.app.tar.gz) [ -f "$HIDE_APP" ] && exit 22 ;; esac', 1)
open(p, "w").write(s)
PY
touch "$WORK/hide.app"
run "${K5[@]}" "${TOK[@]}" HIDE_APP="$WORK/hide.app" -- dl "$V" --repo "$REPO"
refused "a file that doesn't come back over its public URL fails the read-back" "the read-back over https://dl.k5.dev failed"
printf '%s' "$OUT" | grep -q "named in the manifests" && ok "  (and says the manifests name it)" || { bad "no manifest line"; show "$OUT"; }
rm -f "$WORK/hide.app"

echo "== dl with signed pointers (signature first) =="
rm -rf "$WEB"; mkdir -p "$WEB"; touch "$WORK/signed.required"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
refused "a signature-required feed refuses unsigned pointers" "signature_required"
mkdir -p "$WORK/psigs"
for p in latest.json daemon-latest.json; do
    minisign -S -s "$WORK/u2.key" -m "$WORK/feedcopy/$p" -x "$WORK/psigs/$p.minisig" -t "timestamp:1"$'\t'"file:$p"$'\t'"version:$V" >/dev/null 2>&1 </dev/null
done
rm -rf "$WEB"; mkdir -p "$WEB"
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO" --pointer-sigs "$WORK/psigs"
[ "$RC" -eq 0 ] && ok "signed pointers: exit 0" || { bad "signed: exit $RC"; show "$OUT"; }
s="$(grep -n '^curl PUT https://api.dl.test/feeds/k5/latest.json.minisig$' "$LOG" | cut -d: -f1)"
p="$(grep -n '^curl PUT https://api.dl.test/feeds/k5/latest.json$' "$LOG" | cut -d: -f1)"
[ -n "$s" ] && [ -n "$p" ] && [ "$s" -lt "$p" ] && ok "each .minisig goes up before its pointer" || { bad "signature order"; show "$(cat "$LOG")"; }
grep -q '^curl GET https://dl.k5.dev/k5/releases/latest/download/latest.json.minisig$' "$LOG" && ok "the signatures are read back too" || bad "no .minisig read-back"
minisign -S -s "$WORK/u2.key" -m "$WORK/feedcopy/latest.json" -x "$WORK/psigs/latest.json.minisig" -t "timestamp:1"$'\t'"file:latest.json"$'\t'"version:0.47.1" >/dev/null 2>&1 </dev/null
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO" --pointer-sigs "$WORK/psigs"
refused "a pointer signature naming another version is refused before any upload" "is not the U2 signature"
[ "$(puts)" = 0 ] && ok "  (nothing uploaded)" || bad "uploaded with a bad signature"
rm -f "$WORK/signed.required"

echo "== release order: K5's pointers wait for K2's successor note =="
rm -rf "$WEB"; mkdir -p "$WEB"
for st in dark none; do
    run "${K5[@]}" "${TOK[@]}" NOTE_STATE="$WORK/note.$st" -- dl "$V" --repo "$REPO"
    [ "$RC" -eq 4 ] && printf '%s' "$OUT" | grep -q "held: v$V's 9 files are on dl.k5.dev" \
        && ok "dl with the note $st: exit 4 (held), the files up" || { bad "dl, note $st: exit $RC"; show "$OUT"; }
    [ "$(puts)" = 9 ] && ! grep -q '^curl PUT https://api.dl.test/feeds/k5/[a-z-]*latest.json' "$LOG" \
        && [ ! -e "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" ] \
        && ok "  (9 versioned files, no pointer moved)" || { bad "  pointers moved with the note $st"; show "$(cat "$LOG")"; }
done
grep -qxF "successor live --k5-version $V" "$LOG" && ok "the guard asks k2-successor.sh live for this K5 version" || { bad "the guard's call"; show "$(cat "$LOG")"; }
l_check="$(grep -n '^successor live' "$LOG" | cut -d: -f1)"; l_file="$(grep -n '^curl PUT .*/download/' "$LOG" | tail -n1 | cut -d: -f1)"
[ -n "$l_check" ] && [ -n "$l_file" ] && [ "$l_file" -lt "$l_check" ] \
    && ok "  (asked after the files are up, the note's downloads need them)" || { bad "guard order"; show "$(cat "$LOG")"; }
run "${K5[@]}" NOTE_STATE="$WORK/note.dark" -- dl "$V" --repo "$REPO" --dry-run
[ "$RC" -eq 4 ] && [ "$(puts)" = 0 ] && printf '%s' "$OUT" | grep -q "stop there" \
    && ok "dl --dry-run says it would stop before the pointers (exit 4)" || { bad "dl --dry-run held"; show "$OUT"; }
run "${K5[@]}" NOTE_STATE="$WORK/note.dark" -- github "$V" --repo "$REPO"
[ "$RC" -eq 4 ] && [ ! -d "$FAKE/k5-feed" ] && ! grep -q 'release create\|release upload' "$LOG" \
    && ok "github with the note dark: exit 4, k5-feed not made or changed" || { bad "github held: exit $RC"; show "$OUT"; }
run "${K5[@]}" NOTE_STATE="$WORK/note.dark" -- github "$V" --repo "$REPO" --rollback
[ "$RC" -eq 4 ] && [ ! -d "$FAKE/k5-feed" ] && ! grep -q 'release create\|release upload' "$LOG" \
    && ok "--rollback on a first release (no k5-feed yet) is held too" || { bad "first-release --rollback: exit $RC"; show "$OUT"; }
run "${K5[@]}" "${TOK[@]}" K5_FEED_SUCCESSOR_SCRIPT="$R/scripts/k2-successor.sh" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 4 ] && [ ! -e "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" ] \
    && ok "a guard that can't run holds too (fails closed)" || { bad "guard missing: exit $RC"; show "$OUT"; }
run "${K5[@]}" "${TOK[@]}" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && [ -f "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" ] \
    && ok "with the note live, dl again moves the pointers (the files: same bytes, 200)" || { bad "dl after the note: exit $RC"; show "$OUT"; }

echo "== github: the fallback tag =="
run "${K5[@]}" -- github "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "github: exit 0" || { bad "github: exit $RC"; show "$OUT"; }
[ "$(cat "$FAKE/k5-feed.flags" 2>/dev/null)" = " --prerelease --latest=false" ] && ok "k5-feed is made a prerelease, never Latest" || { bad "k5-feed flags"; show "$(cat "$LOG")"; }
cmp -s "$WORK/feedcopy/latest.json" "$FAKE/k5-feed/latest.json" && cmp -s "$WORK/feedcopy/daemon-latest.json" "$FAKE/k5-feed/daemon-latest.json" \
    && ok "k5-feed carries v$V's manifests" || bad "k5-feed's manifests"
! grep -q 'k2-feed\|releases/latest' "$LOG" && ok "never touches k2-feed or releases/latest" || { bad "touched K2's feed"; show "$(cat "$LOG")"; }
release 0.47.1
run "${K5[@]}" -- github 0.47.1 --repo "$REPO"
run "${K5[@]}" -- github "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "already names v0.47.1" && ok "never backwards" || { bad "went backwards"; show "$OUT"; }
python3 -I -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))["version"] == "0.47.1" else 1)' "$FAKE/k5-feed/latest.json" \
    && ok "  (k5-feed still names 0.47.1)" || bad "k5-feed moved back without --rollback"
run "${K5[@]}" NOTE_STATE="$WORK/note.none" -- github "$V" --repo "$REPO" --rollback
python3 -I -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))["version"] == "0.47.0" else 1)' "$FAKE/k5-feed/latest.json" \
    && printf '%s' "$OUT" | grep -q "rolling k5-feed back from v0.47.1 to v0.47.0" \
    && ok "--rollback pulls a bad release off k5-feed (and says dl.k5.dev needs its own rollback)" || { bad "--rollback"; show "$OUT"; }
! grep -q '^successor ' "$LOG" && ok "  (a rollback isn't held for the note: it points back to a release already live)" || { bad "rollback asked for the note"; show "$(cat "$LOG")"; }
run "${K5[@]}" NOTE_STATE="$WORK/note.none" -- github 0.47.1 --repo "$REPO" --rollback
[ "$RC" -eq 4 ] && ! grep -q 'release upload' "$LOG" \
    && python3 -I -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))["version"] == "0.47.0" else 1)' "$FAKE/k5-feed/latest.json" \
    && ok "--rollback with the tag on an older K5 (a move forward) is held: k5-feed still names 0.47.0" || { bad "forward --rollback: exit $RC"; show "$OUT"; }
run "${K5[@]}" NOTE_STATE="$WORK/note.none" -- github "$V" --repo "$REPO" --rollback
[ "$RC" -eq 4 ] && ! grep -q 'release upload' "$LOG" \
    && ok "--rollback with the tag on the same K5 is held" || { bad "same-version --rollback: exit $RC"; show "$OUT"; }
release 0.46.20
run "${K5[@]}" -- github 0.46.20 --repo "$REPO"
refused "a K2 version never goes onto k5-feed" "is a K2 version"
run "${K5[@]}" -- github "$V" --repo "Someone/Else"
refused "only the release repo" "is not the release repo"

echo "== complete: release-complete.json =="
run "${K5[@]}" -- complete "$V" --repo "$REPO" --commit "$COMMIT"
[ "$RC" -eq 0 ] && [ -f "$FAKE/v$V/release-complete.json" ] && ok "complete: the marker is on v$V" || { bad "complete: exit $RC"; show "$OUT"; }
python3 -I - "$FAKE/v$V" "$COMMIT" <<'PY' && ok "the marker: version, tag, commit, the SHA256SUMS file's sha256" || bad "the marker's fields"
import hashlib, json, sys
d, c = sys.argv[1:]
m = json.load(open(d + "/release-complete.json"))
assert m["schema"] == "k5-release-complete/1" and m["brand"] == "k5", m
assert m["version"] == "0.47.0" and m["tag"] == "v0.47.0" and m["commit"] == c, m
s = hashlib.sha256(open(d + "/SHA256SUMS-linux-x86_64.txt", "rb").read()).hexdigest()
assert m["sha256sums"] == [{"asset": "SHA256SUMS-linux-x86_64.txt", "sha256": s}], m
PY
run "${K5[@]}" -- check-complete "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "v$V $COMMIT" && ok "check-complete (the Conductor's T1): the tag and commit" || { bad "check-complete: exit $RC"; show "$OUT"; }
echo "late line" >>"$FAKE/v$V/SHA256SUMS-linux-x86_64.txt"
run "${K5[@]}" -- check-complete "$V" --repo "$REPO"
refused "check-complete: SUMS changed after the marker fails" "changed since the marker"
run "${K5[@]}" -- complete "$V" --repo "$REPO" --commit "$(printf 'a%.0s' $(seq 40))"
refused "complete: a commit that isn't the tag's is refused" "not aaaa"
rm -f "$FAKE/v$V/release-complete.json"
run "${K5[@]}" -- complete "$V" --repo "$REPO" --commit "$COMMIT" --dry-run
[ "$RC" -eq 0 ] && [ ! -f "$FAKE/v$V/release-complete.json" ] && ! grep -q 'release upload' "$LOG" \
    && ok "complete --dry-run: written locally, not uploaded" || { bad "complete --dry-run"; show "$OUT"; }
run "${K5[@]}" -- check-complete "$V" --repo "$REPO"
refused "check-complete with no marker: not complete" "isn't complete"

echo "== deferred legs (scripts/release-exceptions.tsv: 0.47.3 Intel Mac app + Linux deferred) =="
# A change to the exception file is a commit (k5-feed refuses an
# uncommitted one, tested at the end).
rcommit() { git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -qam "$1"; }
D=0.47.3
release "$D"
rm -rf "$WEB"; mkdir -p "$WEB"
run "${K5[@]}" "${TOK[@]}" -- dl "$D" --repo "$REPO"
[ "$RC" -eq 5 ] && printf '%s' "$OUT" | grep -qF "held: v$D has deferred legs (Intel Mac app, Linux builds" \
    && ok "dl $D (listed, deferred): exit 5, held for the deferred legs" || { bad "dl $D: exit $RC"; show "$OUT"; }
[ "$(puts)" = 9 ] && ! grep -q '^curl PUT https://api.dl.test/feeds/k5/[a-z-]*latest.json' "$LOG" \
    && [ ! -e "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" ] && [ ! -e "$WEB/dl.k5.dev/k5/releases/latest/download/daemon-latest.json" ] \
    && ok "  (its 9 versioned files up; latest.json and daemon-latest.json NOT moved)" || { bad "  a pointer moved for a deferred version"; show "$(cat "$LOG")"; }
! grep -q '^successor ' "$LOG" && ok "  (held before the note is even asked)" || { bad "asked for the note"; show "$(cat "$LOG")"; }
run "${K5[@]}" -- dl "$D" --repo "$REPO" --dry-run
[ "$RC" -eq 5 ] && [ "$(puts)" = 0 ] && ok "dl $D --dry-run: exit 5, nothing uploaded" || { bad "dl $D --dry-run: exit $RC"; show "$OUT"; }
k5feed_before="$(cat "$FAKE/k5-feed/latest.json")"
run "${K5[@]}" -- github "$D" --repo "$REPO"
[ "$RC" -eq 5 ] && ! grep -q '^gh ' "$LOG" && [ "$(cat "$FAKE/k5-feed/latest.json")" = "$k5feed_before" ] \
    && ok "github $D: exit 5, no gh call, k5-feed unchanged" || { bad "github $D: exit $RC"; show "$OUT"; }
run "${K5[@]}" -- github "$D" --repo "$REPO" --rollback
[ "$RC" -eq 5 ] && ! grep -q '^gh ' "$LOG" && ok "github $D --rollback: exit 5 too" || { bad "github $D --rollback: exit $RC"; show "$OUT"; }
run "${K5[@]}" -- complete "$D" --repo "$REPO" --commit "$COMMIT"
[ "$RC" -eq 5 ] && [ ! -f "$FAKE/v$D/release-complete.json" ] && ! grep -q '^gh ' "$LOG" \
    && ok "complete $D: exit 5, no release-complete.json" || { bad "complete $D: exit $RC"; show "$OUT"; }
# Unlisted versions are untouched by the file (0.47.0's runs above moved
# the pointers); 0.47.4 is not listed: dl moves its pointers as always.
release 0.47.4
run "${K5[@]}" "${TOK[@]}" -- dl 0.47.4 --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$WEB/dl.k5.dev/k5/releases/latest/download/daemon-latest.json")" = 0.47.4 ] \
    && ok "dl 0.47.4 (not listed): the pointers move as always" || { bad "dl 0.47.4: exit $RC"; show "$OUT"; }
# Both legs marked done (a reviewed commit): the version moves like any other.
sed -e 's/^0\.47\.3\tintel-mac\tdeferred\t/0.47.3\tintel-mac\tdone\t/' -e 's/^0\.47\.3\tlinux\tdeferred\t/0.47.3\tlinux\tdone\t/' \
    "$ROOT/scripts/release-exceptions.tsv" >"$R/scripts/release-exceptions.tsv"
rcommit "both legs done"
grep -c $'^0\\.47\\.3\t[a-z-]*\tdone\t' "$R/scripts/release-exceptions.tsv" | grep -qx 2 || bad "the done fixture"
release "$D"
rm -rf "$WEB"; mkdir -p "$WEB"
run "${K5[@]}" "${TOK[@]}" -- dl "$D" --repo "$REPO"
[ "$RC" -eq 0 ] && [ -f "$WEB/dl.k5.dev/k5/releases/latest/download/latest.json" ] \
    && ok "dl $D with both legs done: the pointers move" || { bad "dl $D done: exit $RC"; show "$OUT"; }
# Only Linux still deferred: still held (any deferred leg holds).
sed -e 's/^0\.47\.3\tintel-mac\tdeferred\t/0.47.3\tintel-mac\tdone\t/' "$ROOT/scripts/release-exceptions.tsv" >"$R/scripts/release-exceptions.tsv"
rcommit "intel done"
run "${K5[@]}" -- github "$D" --repo "$REPO"
[ "$RC" -eq 5 ] && printf '%s' "$OUT" | grep -qF "deferred legs (Linux builds," && ok "Intel done, Linux still deferred: held" || { bad "half done: exit $RC"; show "$OUT"; }
# A bad exception file stops every verb (fails closed).
printf '0.47.3\tlinux\tsoon\twhatever reason here\n' >"$R/scripts/release-exceptions.tsv"
rcommit "malformed"
run "${K5[@]}" "${TOK[@]}" -- dl 0.47.4 --repo "$REPO"
refused "a malformed exception file stops dl even for another version" "state 'soon' is not one of"
cp "$ROOT/scripts/release-exceptions.tsv" "$R/scripts/release-exceptions.tsv"
rcommit "restored"
# "adding" (release-add-deferred.sh at work): still held.
sed -e 's/^0\.47\.3\tlinux\tdeferred\t/0.47.3\tlinux\tadding\t/' "$ROOT/scripts/release-exceptions.tsv" >"$R/scripts/release-exceptions.tsv"
rcommit "linux adding"
run "${K5[@]}" -- github "$D" --repo "$REPO"
[ "$RC" -eq 5 ] && ! grep -q '^gh ' "$LOG" && ok "Linux adding (the add step at work): still held" || { bad "adding: exit $RC"; show "$OUT"; }
cp "$ROOT/scripts/release-exceptions.tsv" "$R/scripts/release-exceptions.tsv"
rcommit "restored again"
# Only the committed file decides: an uncommitted edit, or one git was told
# to hide (skip-worktree / assume-unchanged), stops dl, github and complete
# before any upload, even when the edit would hold more.
rm -rf "$WEB"; mkdir -p "$WEB"
printf '0.47.4\tlinux\tdeferred\tan uncommitted row in the working tree\n' >>"$R/scripts/release-exceptions.tsv"
for verb in "dl 0.47.4" "github 0.47.4" "complete 0.47.4 --commit $COMMIT"; do
    # shellcheck disable=SC2086
    run "${K5[@]}" "${TOK[@]}" -- $verb --repo "$REPO"
    [ "$RC" -eq 1 ] && printf '%s' "$OUT" | grep -qF "differs from HEAD" && [ "$(puts)" = 0 ] && ! grep -q '^gh release upload\|^gh release create' "$LOG" \
        && ok "an uncommitted exception file: $verb refused, nothing uploaded" || { bad "uncommitted: $verb: exit $RC"; show "$OUT"; }
done
git -C "$R" checkout -q -- scripts/release-exceptions.tsv
git -C "$R" update-index --skip-worktree scripts/release-exceptions.tsv
run "${K5[@]}" "${TOK[@]}" -- dl 0.47.4 --repo "$REPO"
[ "$RC" -eq 1 ] && printf '%s' "$OUT" | grep -qF "marked skip-worktree" && [ "$(puts)" = 0 ] \
    && ok "a skip-worktree exception file: dl refused, nothing uploaded" || { bad "skip-worktree: exit $RC"; show "$OUT"; }
git -C "$R" update-index --no-skip-worktree scripts/release-exceptions.tsv
git -C "$R" update-index --assume-unchanged scripts/release-exceptions.tsv
run "${K5[@]}" -- github 0.47.4 --repo "$REPO"
[ "$RC" -eq 1 ] && printf '%s' "$OUT" | grep -qF "marked assume-unchanged" && ok "an assume-unchanged exception file: github refused" || { bad "assume-unchanged: exit $RC"; show "$OUT"; }
git -C "$R" update-index --no-assume-unchanged scripts/release-exceptions.tsv

echo "== beta: the k5-beta-feed tag (release candidates and releases) =="
B=k5-beta-feed
bver() { python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$FAKE/$B/latest.json"; }
rm -rf "$FAKE/$B" "$FAKE/$B.flags"
k5feed_before="$(cat "$FAKE/k5-feed/latest.json")"
release 0.47.6-rc.1
run -- beta 0.47.6-rc.1 --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "releases on GitHub" && [ ! -s "$LOG" ] \
    && ok "brand k2: beta: exit 0, no call" || { bad "brand k2: beta (exit $RC)"; show "$OUT"; }
run "${K5[@]}" -- beta 0.47.6-rc.1 --repo "$REPO" --dry-run
[ "$RC" -eq 0 ] && [ ! -d "$FAKE/$B" ] && ! grep -q 'release create\|release upload' "$LOG" && printf '%s' "$OUT" | grep -q "\[dry\] would put v0.47.6-rc.1's own" \
    && ok "beta --dry-run of an rc: accepted, nothing made or uploaded" || { bad "beta --dry-run (exit $RC)"; show "$OUT"; }
run "${K5[@]}" -- beta 0.47.6-rc.1 --repo "$REPO"
[ "$RC" -eq 0 ] && ok "beta 0.47.6-rc.1: exit 0" || { bad "beta rc.1: exit $RC"; show "$OUT"; }
[ "$(cat "$FAKE/$B.flags" 2>/dev/null)" = " --prerelease --latest=false" ] && ok "$B is made a prerelease, never Latest" || { bad "$B flags"; show "$(cat "$LOG")"; }
cmp -s "$FAKE/v0.47.6-rc.1/latest.json" "$FAKE/$B/latest.json" && cmp -s "$FAKE/v0.47.6-rc.1/daemon-latest.json" "$FAKE/$B/daemon-latest.json" \
    && ok "$B carries the rc's own manifests, byte for byte" || bad "$B's manifests are not the rc's own"
grep -qF "$GH/v0.47.6-rc.1/K5.app.tar.gz" "$FAKE/$B/latest.json" && ! grep -q 'dl.k5.dev' "$FAKE/$B/latest.json" "$FAKE/$B/daemon-latest.json" \
    && ok "  (GitHub download URLs: an rc's files are only on GitHub)" || bad "$B's URLs were rewritten"
[ "$(puts)" = 0 ] && ! grep -q '^curl ' "$LOG" && ok "an rc uploads nothing to dl.k5.dev (no curl at all)" || { bad "curl during beta"; show "$(cat "$LOG")"; }
[ "$(cat "$FAKE/k5-feed/latest.json")" = "$k5feed_before" ] && ! grep -q 'release [a-z]* k5-feed \|k2-feed\|releases/latest' "$LOG" \
    && ok "an rc moves nothing else: k5-feed, k2-feed and releases/latest untouched" || { bad "beta touched another feed"; show "$(cat "$LOG")"; }
! grep -q '^successor ' "$LOG" && ok "no successor-note gate (only K5 installs read $B)" || { bad "beta asked for the note"; show "$(cat "$LOG")"; }
[ ! -e "$FAKE/v0.47.6-rc.1/release-complete.json" ] && ok "no release-complete.json for an rc" || bad "release-complete.json written for an rc"
run "${K5[@]}" -- beta 0.47.6-rc.1 --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "already carries v0.47.6-rc.1" && ! grep -q 'release upload' "$LOG" \
    && ok "the same rc again: nothing changed" || { bad "same rc again (exit $RC)"; show "$OUT"; }
echo '{"version":"0.47.6-rc.1","stale":true}' >"$FAKE/$B/daemon-latest.json"
run "${K5[@]}" -- beta 0.47.6-rc.1 --repo "$REPO"
[ "$RC" -eq 0 ] && cmp -s "$FAKE/v0.47.6-rc.1/daemon-latest.json" "$FAKE/$B/daemon-latest.json" \
    && ok "the same version with a half-put file: put up again (repair)" || { bad "repair (exit $RC)"; show "$OUT"; }
release 0.47.6-rc.9; release 0.47.6-rc.10
run "${K5[@]}" -- beta 0.47.6-rc.9 --repo "$REPO"
run "${K5[@]}" -- beta 0.47.6-rc.10 --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(bver)" = 0.47.6-rc.10 ] && ok "rc.10 goes up over rc.9 (rc numbers order numerically)" || { bad "rc.10 over rc.9 (exit $RC)"; show "$OUT"; }
run "${K5[@]}" -- beta 0.47.6-rc.9 --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "already names v0.47.6-rc.10" && [ "$(bver)" = 0.47.6-rc.10 ] && ! grep -q 'release upload' "$LOG" \
    && ok "never backwards: rc.9 after rc.10 changes nothing" || { bad "went backwards (exit $RC)"; show "$OUT"; }
release 0.47.6
run "${K5[@]}" -- beta 0.47.6 --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(bver)" = 0.47.6 ] && cmp -s "$FAKE/v0.47.6/latest.json" "$FAKE/$B/latest.json" \
    && ok "a release moves $B over its rcs (beta users move onto it)" || { bad "final over rc (exit $RC)"; show "$OUT"; }
run "${K5[@]}" -- beta 0.47.6-rc.10 --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(bver)" = 0.47.6 ] && ! grep -q 'release upload' "$LOG" \
    && ok "an rc of a release already on $B changes nothing (the release is above its rcs)" || { bad "rc over its release (exit $RC)"; show "$OUT"; }
run "${K5[@]}" -- beta 0.47.6-rc.10 --repo "$REPO" --rollback
[ "$RC" -eq 0 ] && [ "$(bver)" = 0.47.6-rc.10 ] && printf '%s' "$OUT" | grep -q "rolling $B back from v0.47.6 to v0.47.6-rc.10" \
    && ok "--rollback pulls a bad release off $B" || { bad "beta --rollback (exit $RC)"; show "$OUT"; }
echo '{"version":"not-a-version"}' >"$FAKE/$B/latest.json"
run "${K5[@]}" -- beta 0.47.6 --repo "$REPO"
refused "an unreadable $B version is never overwritten without --rollback" "not a version this script can order"
grep -q not-a-version "$FAKE/$B/latest.json" && ok "  ($B unchanged)" || bad "$B overwritten"
run "${K5[@]}" -- beta 0.47.6 --repo "$REPO" --rollback
[ "$RC" -eq 0 ] && [ "$(bver)" = 0.47.6 ] && ok "  (--rollback replaces it)" || { bad "unreadable --rollback (exit $RC)"; show "$OUT"; }
release 0.46.20
run "${K5[@]}" -- beta 0.46.20 --repo "$REPO"
refused "a K2 version never goes onto $B" "is a K2 version"
run "${K5[@]}" -- beta 0.47.6-beta.1 --repo "$REPO"
refused "only x.y.z or x.y.z-rc.N" "not a version"
release 0.47.7-rc.1
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["version"]="0.47.7"; json.dump(m,open(sys.argv[1],"w"))' "$FAKE/v0.47.7-rc.1/daemon-latest.json"
run "${K5[@]}" -- beta 0.47.7-rc.1 --repo "$REPO"
refused "a release whose manifest names another version is refused" "names '0.47.7'"
[ "$(bver)" = 0.47.6 ] && ok "  ($B unchanged)" || bad "$B moved to a bad release"
run "${K5[@]}" -- beta 0.47.6 --repo "Someone/Else"
refused "beta: only the release repo" "is not the release repo"
release 0.47.3
run "${K5[@]}" -- beta 0.47.3 --repo "$REPO"
[ "$RC" -eq 5 ] && ! grep -q '^gh ' "$LOG" && [ "$(bver)" = 0.47.6 ] \
    && ok "beta 0.47.3 (deferred legs): exit 5, no gh call, $B unchanged" || { bad "beta deferred: exit $RC"; show "$OUT"; }
for verb in "dl 0.47.6-rc.1" "github 0.47.6-rc.1" "complete 0.47.6-rc.1 --commit $COMMIT" "files 0.47.6-rc.1"; do
    # shellcheck disable=SC2086
    run "${K5[@]}" "${TOK[@]}" -- $verb --repo "$REPO"
    [ "$RC" -eq 1 ] && printf '%s' "$OUT" | grep -q "never carry one" && printf '%s' "$OUT" | grep -qF "k5-feed.sh beta 0.47.6-rc.1" \
        && [ "$(puts)" = 0 ] && ! grep -q 'release upload\|release create' "$LOG" \
        && ok "$verb: an rc is refused (it moves only the beta feed), nothing moved" || { bad "$verb: exit $RC"; show "$OUT"; }
done

echo "== dl bounded parallelism (K5_DL_JOBS) =="
run "${K5[@]}" "${TOK[@]}" K5_DL_JOBS=0 -- dl "$V" --repo "$REPO"
refused "K5_DL_JOBS=0 is refused loudly" "K5_DL_JOBS must be a positive integer"
mkdir -p "$WORK/par-put" "$WORK/par-get"
cat >"$STUBS/curl.par" <<'EOF'
#!/usr/bin/env bash
# Wraps the stub curl with a 2-worker rendezvous on PUT and GET to prove
# xargs -P runs transfers concurrently (would time out if serial).
method=GET; url=""
for ((i=1; i<=$#; i++)); do
    arg="${!i}"
    if [ "$arg" = "-X" ]; then j=$((i+1)); method="${!j}"; fi
    case "$arg" in https://*) url="$arg" ;; esac
done
if [ "$method" = PUT ] && [[ "$url" == */download/v* ]]; then
    case "${url##*/}" in
        K5.app.tar.gz)
            : >"$PAR_PUT/a"
            for _ in $(seq 1 50); do [ -e "$PAR_PUT/b" ] && break; sleep 0.1; done
            [ -e "$PAR_PUT/b" ] || { echo "PUT was not parallel" >&2; exit 99; } ;;
        K5_${V}_aarch64.dmg)
            : >"$PAR_PUT/b"
            for _ in $(seq 1 50); do [ -e "$PAR_PUT/a" ] && break; sleep 0.1; done
            [ -e "$PAR_PUT/a" ] || { echo "PUT was not parallel" >&2; exit 99; } ;;
    esac
elif [ "$method" = GET ] && [[ "$url" == */download/v* ]]; then
    case "${url##*/}" in
        K5.app.tar.gz)
            : >"$PAR_GET/a"
            for _ in $(seq 1 50); do [ -e "$PAR_GET/b" ] && break; sleep 0.1; done
            [ -e "$PAR_GET/b" ] || { echo "GET was not parallel" >&2; exit 99; } ;;
        K5_${V}_aarch64.dmg)
            : >"$PAR_GET/b"
            for _ in $(seq 1 50); do [ -e "$PAR_GET/a" ] && break; sleep 0.1; done
            [ -e "$PAR_GET/a" ] || { echo "GET was not parallel" >&2; exit 99; } ;;
    esac
fi
exec "$REAL_STUB_CURL" "$@"
EOF
chmod +x "$STUBS/curl.par"
mkdir -p "$WORK/par-stubs"
ln -sf "$STUBS/gh" "$WORK/par-stubs/gh"
ln -sf "$STUBS/successor" "$WORK/par-stubs/successor"
ln -sf "$STUBS/curl.par" "$WORK/par-stubs/curl"
rm -rf "$WEB"; mkdir -p "$WEB"
release "$V"
set +e
OUT="$(env PATH="$WORK/par-stubs:$PATH" REAL_STUB_CURL="$STUBS/curl" PAR_PUT="$WORK/par-put" PAR_GET="$WORK/par-get" V="$V" \
    CALL_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" WEB_ROOT="$WEB" \
    DL_API="https://api.dl.test/feeds/k5" K5_DL_API="https://api.dl.test/feeds/k5" DL_TOKEN="tok-123" \
    DL_DOWN="$WORK/dl.down" SIGNED_REQUIRED="$WORK/signed.required" K5_DL_BACKOFF=0 K5_DL_PACE_MS=0 \
    K2_UPDATER_SRC_ROOT="$KEYTREE" K5_FEED_SUCCESSOR_SCRIPT="$STUBS/successor" NOTE_STATE="$WORK/note.live" \
    K2_BRAND_DIR=brand/k5 K5_DL_TOKEN_FILE="$WORK/token" \
    bash "$R/scripts/k5-feed.sh" dl "$V" --repo "$REPO" 2>&1)"
RC=$?
set -e
[ "$RC" -eq 0 ] && ok "dl runs versioned PUTs and GET read-backs concurrently (rendezvous barrier passed) while pointers stay last" \
    || { bad "dl parallel rendezvous (exit $RC)"; show "$OUT"; }

echo "== dl under k2dl's rate limit: 429 + Retry-After, and pacing =="
# k2dl answers 429 (Retry-After) past its per-IP limits. Each of the app
# archive's PUT and read-back GET is refused 3 times first: put and fetch
# must try again (fetch used to fail at the first 429), and wait the
# Retry-After (1 s; the backoff is 0 here, so only Retry-After can space them).
mkdir -p "$WORK/throttle"
rm -rf "$WEB"; mkdir -p "$WEB"; release "$V"
: >"$WORK/times.log"
run "${K5[@]}" "${TOK[@]}" THROTTLE_N=3 THROTTLE_RA=1 THROTTLE_STATE="$WORK/throttle" TIME_LOG="$WORK/times.log" \
    'THROTTLE_MATCH=*/K5.app.tar.gz' -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "429 three times on a PUT and a GET: tried again, dl went through" || { bad "throttled dl: exit $RC"; show "$OUT"; }
[ "$(grep -c '^curl PUT https://api.dl.test/feeds/k5/download/v0.47.0/K5.app.tar.gz$' "$LOG")" = 4 ] \
    && [ "$(grep -c '^curl GET https://dl.k5.dev/k5/releases/download/v0.47.0/K5.app.tar.gz$' "$LOG")" -ge 4 ] \
    && ok "  (the PUT and the GET each 3 x 429 then 200)" || { bad "throttled tries"; show "$(cat "$LOG")"; }
python3 -I - "$WORK/times.log" <<'PY' && ok "  (each retry waited the Retry-After: >= 1 s apart)" || bad "Retry-After not honoured"
import sys
by = {}
for line in open(sys.argv[1]):
    t, m, u = line.split()
    if u.endswith("/K5.app.tar.gz") and "/v0.47.0/" in u:
        by.setdefault(m, []).append(float(t))
assert set(by) == {"PUT", "GET"}, by
for m, ts in by.items():
    gaps = [b - a for a, b in zip(ts[:4], ts[1:4])]
    assert len(gaps) == 3 and min(gaps) >= 0.95, (m, gaps)
PY
# Pacing: K5_DL_PACE_MS between the starts of all k2dl requests, PUTs and
# read-backs together, across the parallel workers.
rm -rf "$WEB"; mkdir -p "$WEB"; release "$V"
: >"$WORK/times.log"
run "${K5[@]}" "${TOK[@]}" K5_DL_PACE_MS=300 K5_DL_JOBS=4 TIME_LOG="$WORK/times.log" -- dl "$V" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "paced dl: exit 0" || { bad "paced dl: exit $RC"; show "$OUT"; }
# Checked loosely (the stand-in's start times jitter with process spawns
# and machine load): the whole run spans >= (n-1) x 250 ms, and no 3
# requests start within 300 ms, half the paced 600 ms (unpaced, the 4
# workers start several at once).
python3 -I - "$WORK/times.log" <<'PY' && ok "  (k2dl requests paced ~300 ms apart, PUT and GET: span, no 3 within 300 ms)" || bad "not paced"
import sys
ts = sorted(float(l.split()[0]) for l in open(sys.argv[1]) if "dl.k5.dev/" in l or "api.dl.test/" in l)
n = len(ts)
assert n >= 20, n
assert ts[-1] - ts[0] >= (n - 1) * 0.25, (n, ts[-1] - ts[0])
tight = [round(ts[i + 2] - ts[i], 3) for i in range(n - 2) if ts[i + 2] - ts[i] < 0.3]
assert not tight, tight
PY
run "${K5[@]}" "${TOK[@]}" K5_DL_PACE_MS=fast -- dl "$V" --repo "$REPO"
refused "a K5_DL_PACE_MS that isn't a number is refused" "K5_DL_PACE_MS must be"

echo ""
echo "k5-feed: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
