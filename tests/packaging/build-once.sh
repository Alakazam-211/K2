#!/usr/bin/env bash
# Stubbed test for the macOS sidecar build (scripts/lib/build-binaries.sh,
# release.sh Step 2) and the Step 8.5 standalone daemon
# (k2_build_standalone_macos_daemon): every sidecar comes from ONE cargo
# call, and the standalone rebuild uses the exact same package set, so it
# reuses every compiled crate and only k2-daemon relinks. The k5 command's
# program is the one other call: thin for the app's arch (arm64 or x86_64,
# R1 A-V1), in its own target dir (target/k5-cli, A-V3), checked to carry
# cli/k2's version. Stub `bun`, `cargo`, `rustup` and `codesign` on PATH,
# and scripts/fetch-dfn3.sh in the stub project; nothing compiles,
# downloads, signs or touches ~/.k2.
# Runs on macOS and Linux. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stub="$work/stub"
proj="$work/proj"
mkdir -p "$stub" "$proj/cli" "$proj/scripts"
# Some Linux hosts have sha256sum but no shasum (the test and
# k2_check_bundled_dfn3 call `shasum -a 256`): the same digest line from
# sha256sum, for this whole test.
if ! command -v shasum >/dev/null 2>&1; then
    mkdir -p "$work/tools"
    cat > "$work/tools/shasum" <<'EOF'
#!/usr/bin/env bash
[ "${1:-}" = -a ] && [ "${2:-}" = 256 ] || { echo "stub shasum: only -a 256" >&2; exit 1; }
shift 2
exec sha256sum "$@"
EOF
    chmod +x "$work/tools/shasum"
    export PATH="$work/tools:$PATH"
fi
# The script the k5 program's version comes from (its build.rs reads it).
printf '#!/bin/bash\nK2_CLI_VERSION="9.8.7"\n' > "$proj/cli/k2"
# scripts/fetch-dfn3.sh stand-in: Step 2 runs it first, and
# k2_check_bundled_dfn3 reads its DFN3_WEIGHTS_SHA256 pin. Like the real
# one it stages the four files in src-tauri/dfn3/ beside itself, from a few
# local bytes (never a download), and the pin is those bytes' sha256.
dfn3_weights="stand-in DeepFilterNet3 weights"
dfn3_sha="$(printf '%s' "$dfn3_weights" | shasum -a 256 | cut -d' ' -f1)"
cat > "$proj/scripts/fetch-dfn3.sh" <<EOF
#!/bin/bash
set -euo pipefail
DFN3_WEIGHTS_SHA256="$dfn3_sha"
[ \$# -eq 0 ] || { echo "stub fetch-dfn3: unexpected: \$*" >&2; exit 2; }
stage="\$(cd "\$(dirname "\$0")/.." && pwd)/src-tauri/dfn3"
mkdir -p "\$stage"
printf '%s' "$dfn3_weights" > "\$stage/dfn3_ll.nnef.tar"
for f in NOTICE LICENSE-MIT LICENSE-APACHE; do printf 'stand-in %s\n' "\$f" > "\$stage/\$f"; done
echo "fetch-dfn3: staged (stand-in)"
EOF
chmod +x "$proj/scripts/fetch-dfn3.sh"
export CALLS="$work/cargo-calls"
: > "$CALLS"

# cargo: record each call (argv + the embed env), then play cargo: every
# --bin NAME lands in <target>/release/NAME; k2-daemon carries the sha256
# of $K2_PTYD_EMBED and of $K2_EXPORT_EMBED when set (what build.rs embeds).
cat > "$stub/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\tembed=%s\texport=%s\n' "$*" "${K2_PTYD_EMBED:-}" "${K2_EXPORT_EMBED:-}" >> "$CALLS"
printf 'target=%s jobs=%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" >> "$CALLS.env"
case " $* " in
    *" -p k2-embed "*) ;;
    *) printf 'cargo %s\n' "${CARGO_ENCODED_RUSTFLAGS:-none}" | tr '\037' '|' >> "$CALLS.rf" ;;
esac
# Parallel proof: the tauri build must already be running while we build
# (STUB_MEET=1); in the serial order it never is, so this times out.
if [ "${STUB_MEET:-0}" = 1 ]; then
    case " $* " in
        *" -p k2-embed "*) ;;
        *)
            case " $* " in
                *" -p k5-cli "*) : > "$MEET/k5cli" ;;
                *) : > "$MEET/cargo" ;;
            esac
            i=0; while [ ! -e "$MEET/tauri" ]; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "stub cargo: tauri build never ran beside me" >&2; exit 1; }; sleep 0.1; done
            ;;
    esac
fi
[ "${STUB_CARGO_FAIL:-0}" = 1 ] && { echo "stub cargo: failing on purpose" >&2; exit 101; }
# --target T (any number): each lands in <target>/T/release, as cargo's.
outs=()
targets=()
prev=""
for a in "$@"; do
    if [ "$prev" = "--target" ]; then
        outs+=("${CARGO_TARGET_DIR:-target}/$a/release")
        targets+=("$a")
    fi
    prev="$a"
done
if [ "${#outs[@]}" -eq 0 ]; then
    outs=("${CARGO_TARGET_DIR:-target}/release")
    targets=("")
fi
for idx in "${!outs[@]}"; do
    out="${outs[$idx]}"
    tgt="${targets[$idx]}"
    mkdir -p "$out"
    prev=""
    for a in "$@"; do
        if [ "$prev" = "--bin" ]; then
            if [ "$a" = k2-embed-pack ]; then
                cat > "$out/$a" <<'PACK'
#!/usr/bin/env bash
set -euo pipefail
sub="$1"; shift
daemon="" ptyd="" exp="" out=""
while [ $# -gt 0 ]; do
    case "$1" in
        --daemon) daemon="$2"; shift 2 ;;
        --ptyd) ptyd="$2"; shift 2 ;;
        --export) exp="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --require-codesign) shift ;;
        *) exit 2 ;;
    esac
done
if [ "$sub" = pack ]; then
    cat "$daemon" > "$out"
    printf '\n# ' >> "$out"
    shasum -a 256 "$ptyd" | cut -d' ' -f1 >> "$out"
    shasum -a 256 "$exp" | cut -d' ' -f1 >> "$out"
    chmod +x "$out"
    echo "k2-embed-pack: packed $daemon -> $out"
elif [ "$sub" = check-header ]; then
    [ -f "$daemon" ] || exit 1
    if [ "${STUB_HEADER_PAD_FAIL:-0}" = 1 ]; then
        echo "k2-embed-pack: error: check-header $daemon failed: not enough Mach-O header padding before first section: need 840 bytes, have 768 bytes (link k2-daemon with -Wl,-headerpad,400)" >&2
        exit 65
    fi
    echo "k2-embed-pack: header-pad ok $daemon (available=4096B needed=840B slack=3256B)"
elif [ "$sub" = verify ]; then
    grep -q "$(shasum -a 256 "$ptyd" | cut -d' ' -f1)" "$daemon"
    grep -q "$(shasum -a 256 "$exp" | cut -d' ' -f1)" "$daemon"
    echo "k2-embed-pack: verified $daemon"
else
    exit 2
fi
PACK
                chmod +x "$out/$a"
                prev="$a"
                continue
            fi
            if [ "$a" = k5-cli ]; then
                # Real 64-bit little-endian thin Mach-O header so check-k5-cli.py
                # validates the arch slice directly (no lipo).
                python3 - "$out/$a" "$tgt" <<'PY'
import struct, sys
dest, tgt = sys.argv[1], sys.argv[2]
types = {"aarch64-apple-darwin": (0x0100000C, 0), "x86_64-apple-darwin": (0x01000007, 3)}
cpu, sub = types.get(tgt, (0x0100000C, 0))
open(dest, "wb").write(b"\xcf\xfa\xed\xfe" + struct.pack("<II", cpu, sub) + b"\x00" * 20 + b"bin k5-cli ")
PY
                v="${STUB_K5_VERSION:-$(sed -n 's/^K2_CLI_VERSION="\(.*\)"$/\1/p' cli/k2)}"
                printf 'K5_CLI_VERSION=%s\0' "$v" >> "$out/$a"
                # STUB_LEAK_K5=1: a k5-cli that kept the builder's home.
                [ "${STUB_LEAK_K5:-0}" = 1 ] && printf '\0/home/%s/.cargo/registry/src/y-1.0/src/lib.rs\0' "$(id -un)" >> "$out/$a"
            else
                if [ "$a" = k2-daemon ]; then
                    printf '#!/bin/sh\n# bin %s\nexit 0\n' "$a" > "$out/$a"
                else
                    printf 'bin %s ' "$a" > "$out/$a"
                fi
                if [ "$a" = k2-daemon ] && [ -n "${K2_PTYD_EMBED:-}" ]; then
                    shasum -a 256 "$K2_PTYD_EMBED" | cut -d' ' -f1 >> "$out/$a"
                fi
                if [ "$a" = k2-daemon ] && [ -n "${K2_EXPORT_EMBED:-}" ]; then
                    shasum -a 256 "$K2_EXPORT_EMBED" | cut -d' ' -f1 >> "$out/$a"
                fi
                # STUB_LEAK=1: a binary that kept the builder's home (no path maps).
                [ "${STUB_LEAK:-0}" = 1 ] && [ "$a" = k2-node ] && printf '\0/home/%s/.cargo/registry/src/x-1.0/src/lib.rs\0' "$(id -un)" >> "$out/$a"
            fi
            chmod +x "$out/$a"
        fi
        prev="$a"
    done
done
EOF
# lipo -create -output DEST SLICE...: a real universal Mach-O header over
# the slices (cputype from the slice's target folder), so
# scripts/lib/check-k5-cli.py reads it as it reads the real one.
cat > "$stub/lipo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [ "$1" = -thin ] && [ "$3" = -output ]; then
    arch="$2" dest="$4" uni="$5"
    python3 - "$arch" "$dest" "$uni" <<'PY'
import struct, sys
arch, dest, uni = sys.argv[1], sys.argv[2], sys.argv[3]
want = {"arm64": 0x0100000C, "x86_64": 0x01000007}[arch]
b = open(uni, "rb").read()
assert b[:4] == b"\xca\xfe\xba\xbe"
n = struct.unpack(">I", b[4:8])[0]
for i in range(n):
    t, _, off, sz, _ = struct.unpack(">IIIII", b[8 + 20*i : 8 + 20*(i+1)])
    if t == want:
        open(dest, "wb").write(b[off : off + sz])
        sys.exit(0)
sys.exit(f"no {arch} slice in {uni}")
PY
    exit 0
fi
[ "$1" = -create ] && [ "$2" = -output ] || { echo "stub lipo: unexpected: $*" >&2; exit 1; }
dest="$3"; shift 3
python3 - "$dest" "$@" <<'PY'
import struct, sys
dest, slices = sys.argv[1], sys.argv[2:]
types = {"aarch64-apple-darwin": 0x0100000C, "x86_64-apple-darwin": 0x01000007}
# Thin Mach-O 64-bit little-endian header: magic 0xFEEDFACF + cputype + cpusubtype (3 = X86_64_ALL, 0 = ARM64_ALL) + 20 zero bytes.
subtypes = {"aarch64-apple-darwin": 0, "x86_64-apple-darwin": 3}
blobs = [(types[next(t for t in types if "/" + t + "/" in p)],
          b"\xcf\xfa\xed\xfe" + struct.pack("<II", types[next(t for t in types if "/" + t + "/" in p)], subtypes[next(t for t in types if "/" + t + "/" in p)]) + b"\x00"*20 + open(p, "rb").read())
         for p in slices]
head = b"\xca\xfe\xba\xbe" + struct.pack(">I", len(blobs))
off = 8 + 20 * len(blobs)
body = b""
for t, b in blobs:
    head += struct.pack(">IIIII", t, 0, off + len(body), len(b), 0)
    body += b
open(dest, "wb").write(head + body)
PY
EOF
# rustup target list --installed: both Mac targets (STUB_NO_ARM=1 / STUB_NO_X86=1
# drop the corresponding target).
cat > "$stub/rustup" <<'EOF'
#!/usr/bin/env bash
[ "$*" = "target list --installed" ] || { echo "stub rustup: unexpected: $*" >&2; exit 1; }
[ "${STUB_NO_ARM:-0}" = 1 ] || echo aarch64-apple-darwin
[ "${STUB_NO_X86:-0}" = 1 ] || echo x86_64-apple-darwin
echo aarch64-unknown-linux-gnu
EOF
# bun run tauri build --bundles app [--target T] [--config FILE|JSON]...
cat > "$stub/bun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
name=K2
target=""
orig="$*"
[ "${1:-} ${2:-} ${3:-}" = "run tauri build" ] || { echo "stub bun: unexpected: $*" >&2; exit 1; }
shift 3
saw_bundles=0
while [ $# -gt 0 ]; do
    case "$1" in
        --bundles)
            [ "${2:-}" = app ] || { echo "stub bun: expected --bundles app, got ${2:-}" >&2; exit 1; }
            saw_bundles=1; shift 2 ;;
        --target)
            target="${2:-}"; shift 2 ;;
        --config)
            cfg="${2:-}"; shift 2
            if [ -s "$cfg" ]; then
                pn="$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1])).get("productName", ""))' "$cfg")"
                [ -n "$pn" ] && name="$pn"
            elif [[ "$cfg" == "{"* ]]; then
                python3 -I -c 'import json, sys; json.loads(sys.argv[1])' "$cfg"
            else
                echo "stub bun: bad --config $cfg" >&2; exit 1
            fi ;;
        *) echo "stub bun: unexpected arg: $1 (in $orig)" >&2; exit 1 ;;
    esac
done
[ "$saw_bundles" = 1 ] || { echo "stub bun: missing --bundles app in $orig" >&2; exit 1; }
printf '%s\n' "$orig" > "$MEET/tauri.args"
if [ "${APPLE_SIGNING_IDENTITY+set}" = "set" ]; then
    printf 'SET:%s\n' "$APPLE_SIGNING_IDENTITY" > "$MEET/tauri.signing_identity"
else
    printf 'UNSET\n' > "$MEET/tauri.signing_identity"
fi
[ ! -f src-tauri/Info.plist ] || cp src-tauri/Info.plist "$MEET/plist-at-build"
printf 'tauri target=%s jobs=%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" >> "$CALLS.env"
printf 'tauri %s\n' "${CARGO_ENCODED_RUSTFLAGS:-none}" | tr '\037' '|' >> "$CALLS.rf"
echo $$ > "$MEET/tauri.pid"
if [ "${STUB_MEET:-0}" = 1 ]; then
    : > "$MEET/tauri"
    i=0; while [ ! -e "$MEET/cargo" ]; do i=$((i + 1)); [ "$i" -lt 100 ] || { echo "stub bun: the sidecar build never ran beside me" >&2; exit 1; }; sleep 0.1; done
fi
[ -z "${STUB_TAURI_SLEEP:-}" ] || sleep "$STUB_TAURI_SLEEP"
[ "${STUB_TAURI_FAIL:-0}" = 1 ] && { echo "stub bun: failing on purpose"; exit 1; }
t="${CARGO_TARGET_DIR:-target}"
out_base="$t/release"
[ -n "$target" ] && out_base="$t/$target/release"
mkdir -p "$out_base/bundle/macos/$name.app/Contents/MacOS"
printf 'app' > "$out_base/bundle/macos/$name.app/Contents/MacOS/k2"
mkdir -p "$out_base/bundle/macos/$name.app/Contents/Resources/dfn3"
cp src-tauri/dfn3/* "$out_base/bundle/macos/$name.app/Contents/Resources/dfn3/"
echo "tauri: Finished release"
EOF
# codesign: the nested k2-ptyd and k2-export are validly signed
# (dev.k2.app.ptyd, dev.k2.app.export).
cat > "$stub/codesign" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    --verify) exit 0 ;;
    -s) exit 0 ;;
    -dv) case "$2" in *k2-export) echo "Identifier=dev.k2.app.export" >&2 ;; *) echo "Identifier=dev.k2.app.ptyd" >&2 ;; esac; exit 0 ;;
esac
exit 1
EOF
chmod +x "$stub/cargo" "$stub/bun" "$stub/codesign" "$stub/lipo" "$stub/rustup"
# Off macOS there is no plutil: lint the generated Info.plist with plistlib.
if ! command -v plutil >/dev/null 2>&1; then
    cat > "$stub/plutil" <<'EOF'
#!/usr/bin/env bash
[ "$1" = -lint ] || { echo "stub plutil: only -lint" >&2; exit 1; }
python3 -c 'import plistlib, sys; plistlib.load(open(sys.argv[1], "rb"))' "$2"
EOF
    chmod +x "$stub/plutil"
fi

export MEET="$work/meet"
mkdir -p "$MEET"
# build-binaries.sh with the macOS-only checks stubbed (run_step2 and the
# brand's set -e caller below source it).
cat > "$work/step2-stubs.sh" <<EOF
# shellcheck source=scripts/lib/build-binaries.sh
source "$ROOT/scripts/lib/build-binaries.sh"
EOF
cat >> "$work/step2-stubs.sh" <<'EOF'
# plutil is macOS-only; the helper's layout is checked below instead.
k2_daemon_helper_verify() { [ -x "$(k2_daemon_helper_exe "$1")" ]; }
k2_screen_helper_verify() { [ -x "$(k2_screen_helper_exe "$1")" ]; }
assert_daemon_oauth_not_placeholder() { [ -x "$1" ]; }
# The notices step (its own test: tests/packaging/third-party-
# notices.sh): recorded, with the app it was given.
k2_check_bundled_notices() { printf '%s\n' "$1" > "$MEET/notices"; }
# The handover helper (brand k5's alone; its own checks need plutil and
# its own test): recorded.
k5_handover_assemble() { printf '%s\n' "$1" > "$MEET/handover"; }
k5_handover_verify() { [ -f "$MEET/handover" ]; }
EOF
# The brand's values: the real scripts/brand-values.mjs (node resolves the
# link, so it reads this repo's brand folders and tauri.conf.json), and the
# tracked src-tauri/Info.plist the brand build writes and must put back.
ln -s "$ROOT/scripts/brand-values.mjs" "$proj/scripts/brand-values.mjs"
mkdir -p "$proj/src-tauri"
cp "$ROOT/src-tauri/Info.plist" "$proj/src-tauri/Info.plist"
cp "$ROOT/src-tauri/Info.plist" "$work/Info.plist.tracked"
# run_step2 LOG [VAR=value...]: k2_build_mac_binaries in $proj with stubs.
run_step2() {
    local log="$1"; shift
    rm -f "$MEET"/*
    (
        cd "$proj"
        export PROJECT_DIR="$ROOT" PATH="$stub:$PATH"
        unset CARGO_TARGET_DIR SDKROOT CARGO_BUILD_JOBS K2_BRAND_DIR
        for kv in "$@"; do export "${kv?}"; done
        # shellcheck source=/dev/null
        source "$work/step2-stubs.sh"
        # A caller's EXIT trap (release.sh has one): the brand build puts
        # its own in front and gives this one back.
        trap 'echo ran > "$MEET/caller-trap"' EXIT
        rc=0
        k2_build_mac_binaries "target/release/bundle/macos/${STEP2_APP:-K2.app}" || rc=$?
        trap -p EXIT > "$MEET/trap-after"
        exit "$rc"
    ) > "$log" 2>&1
}

echo "Step 2 (k2_build_mac_binaries):"
# A stale bundle from an older build must not survive.
mkdir -p "$proj/target/release/bundle/macos/K2.app/Contents/MacOS"
printf 'stale' > "$proj/target/release/bundle/macos/K2.app/Contents/MacOS/stale-file"
run_step2 "$work/step2.log" STUB_MEET=1 K2_MAC_TAURI_JOBS=3 K2_MAC_SIDECAR_JOBS=7 APPLE_SIGNING_IDENTITY="Developer ID Application: Test" \
    && pass "k2_build_mac_binaries succeeds" || fail "k2_build_mac_binaries" "$(cat "$work/step2.log")"
pass_or() { if eval "$1"; then pass "$2"; else fail "$2" "$3"; fi; }
pass_or '[ "$(cat "$MEET/tauri.signing_identity" 2>/dev/null)" = "UNSET" ]' \
    "R3b: APPLE_SIGNING_IDENTITY is unset during parallel tauri build (no redundant Tauri codesign pass)" \
    "got: $(cat "$MEET/tauri.signing_identity" 2>/dev/null)"
pass_or '[ -e "$MEET/tauri" ] && [ -e "$MEET/cargo" ] && [ -e "$MEET/k5cli" ]' "tauri build, sidecars, and k5-cli all run at the same time" "$(cat "$work/step2.log")"
pass_or 'grep -qx "tauri target=$proj/target/tauri jobs=3" "$CALLS.env"' \
    "tauri build gets its own target dir (target/tauri) and K2_MAC_TAURI_JOBS" "$(cat "$CALLS.env")"
pass_or 'grep -qx "target= jobs=7" "$CALLS.env"' \
    "the sidecars keep target/ (Step 8.5 reuses it) with K2_MAC_SIDECAR_JOBS" "$(cat "$CALLS.env")"
pass_or 'grep -qx "target=$proj/target/k5-cli jobs=3" "$CALLS.env"' \
    "k5-cli gets its own target dir (target/k5-cli, A-V3) with K2_MAC_K5_CLI_JOBS" "$(cat "$CALLS.env")"
pass_or '[ ! -e "$proj/target/release/bundle/dmg" ] && [ ! -e "$proj/target/tauri/release/bundle" ] && [ ! -e "$proj/target/release/bundle/macos/K2.app/Contents/MacOS/stale-file" ]' \
    "the fresh tauri bundle replaces target/release/bundle (--bundles app: no throwaway DMG, stale bundle gone)" "$(ls -R "$proj/target" | head -30)"
pass_or 'grep -q "^  \[tauri\] tauri: Finished release" "$work/step2.log"' "tauri's output is prefixed [tauri]" "$(cat "$work/step2.log")"
pass_or '[ "$(cat "$MEET/notices" 2>/dev/null)" = "target/release/bundle/macos/K2.app" ]' \
    "Step 2 checks the app's third-party notices (k2_check_bundled_notices) once the bundle is in place" "$(cat "$MEET/notices" 2>/dev/null)"
# The release path maps (scripts/lib/build-paths.sh) reach both builds, the
# same flags, $HOME first and the checkout after it.
# Every cargo call (the sidecars, then k5-cli) runs under the same maps.
rf_cargo="$(sed -n 's/^cargo //p' "$CALLS.rf" | sort -u)"
rf_tauri="$(sed -n 's/^tauri //p' "$CALLS.rf")"
pass_or '[ -n "$rf_cargo" ] && [ "$rf_cargo" = "$rf_tauri" ] && [[ "$rf_cargo" == "--remap-path-prefix=$HOME=/home|"* ]] && [[ "$rf_cargo" == *"|--remap-path-prefix=$proj=/k2|"* ]]' \
    "the sidecar, k5-cli and tauri builds all run under the path maps (\$HOME first, the checkout after)" "$(cat "$CALLS.rf")"
pass_or 'grep -q "^  no builder paths in [0-9]* file(s)" "$work/step2.log"' "Step 2 checks the whole app for build paths" "$(cat "$work/step2.log")"

want="build --release -p k2-daemon --bin k2-daemon --bin k2-power-helper -p k2-ptyd --bin k2-ptyd -p k2-export --bin k2-export -p k2-deckrender --bin k2-deckrender -p k2-scenerender --bin k2-scenerender -p k2-node --bin k2-node -p k2-menubar --bin k2-menubar -p k2-deskd --bin k2-deskd -p k5-handover --bin k5-handover"
want_k5="build --release -p k5-cli --bin k5-cli --target aarch64-apple-darwin"
want_ep="build --release -p k2-embed --bin k2-embed-pack"
[ "$(wc -l < "$CALLS" | tr -d ' ')" = 3 ] && pass "one cargo call builds every sidecar, one k5-cli, one host k2-embed-pack (early header-pad check)" \
    || fail "cargo calls" "$(cat "$CALLS")"
grep -qxF "$want	embed=	export=" "$CALLS" && pass "the sidecar call is K2_MAC_SIDECAR_CARGO_ARGS, release, no embed" \
    || fail "step 2 argv" "got: $(cat "$CALLS")"
grep -qxF "$want_k5	embed=	export=" "$CALLS" && pass "k5-cli runs in parallel, release, thin arm64 target only (R1 A-V1)" \
    || fail "k5-cli argv" "got: $(cat "$CALLS")"
grep -qxF "$want_ep	embed=	export=" "$CALLS" && grep -q "k2-embed-pack: header-pad ok " "$work/step2.log" \
    && pass "Step 2 runs k2-embed-pack check-header right after linking k2-daemon" \
    || fail "step 2 header-pad check" "$(cat "$CALLS"; cat "$work/step2.log")"
app="$proj/target/release/bundle/macos/K2.app"
helper="$app/Contents/Helpers/K2 Daemon.app/Contents/MacOS"
ok=1
for f in "$helper/k2-daemon" "$helper/k2-ptyd" "$helper/k2-export" "$helper/k2-deckrender" "$helper/k2-scenerender" "$app/Contents/MacOS/k2-power-helper" \
    "$app/Contents/MacOS/k2-node" "$app/Contents/MacOS/k2-menubar" "$app/Contents/MacOS/k5-cli" \
    "$app/Contents/Helpers/K2 Screen.app/Contents/MacOS/k2-deskd"; do
    [ -x "$f" ] || { ok=0; echo "        missing: $f" >&2; }
done
[ "$ok" = 1 ] && pass "every sidecar is in K2.app (daemon + ptyd + export + deckrender + scenerender nested, K2 Screen and k5-cli beside)" || fail "bundle" "see missing files above"
python3 -I "$ROOT/scripts/lib/check-k5-cli.py" "$app/Contents/MacOS/k5-cli" "$proj/cli/k2" macos-arm64 >/dev/null \
    && pass "the bundled k5-cli is thin arm64 (R1 A-V1), carrying cli/k2's version" \
    || fail "bundled k5-cli" "$(python3 -I "$ROOT/scripts/lib/check-k5-cli.py" "$app/Contents/MacOS/k5-cli" "$proj/cli/k2" macos-arm64 2>&1)"
[ ! -L "$app/Contents/MacOS/k5" ] && [ ! -e "$app/Contents/MacOS/k5" ] && [ ! -L "$app/Contents/MacOS/k2" ] \
    && pass "the build links nothing to k5-cli (only the owner's switch does)" || fail "links" "$(ls -l "$app/Contents/MacOS")"
grep -q "bin k2-ptyd" "$helper/k2-ptyd" && grep -q "bin k2-daemon" "$helper/k2-daemon" \
    && pass "the nested binaries are the ones that call built" || fail "nested bytes" "$(cat "$helper/k2-daemon")"

echo "Step 8.5 (k2_build_standalone_macos_daemon — R4 Mach-O pack default + cargo fallback):"
: > "$CALLS"
: > "$CALLS.rf"
mkdir -p "$proj/scripts"
cp "$ROOT/scripts/linux-ptyd-embed.sh" "$proj/scripts/"
head -c 4096 /dev/urandom > "$helper/k2-ptyd"
sha="$(shasum -a 256 "$helper/k2-ptyd" | cut -d' ' -f1)"
head -c 4096 /dev/urandom > "$helper/k2-export"
esha="$(shasum -a 256 "$helper/k2-export" | cut -d' ' -f1)"
(
    export PATH="$stub:$PATH"
    unset CARGO_TARGET_DIR SDKROOT
    # shellcheck source=scripts/macos-daemon-helper-app.sh
    source "$ROOT/scripts/macos-daemon-helper-app.sh"
    k2_build_standalone_macos_daemon "$app" "$work/standalone" "$proj" > "$work/step85.log" 2>&1
) && pass "the standalone Mach-O pack succeeds" || fail "standalone" "$(cat "$work/step85.log")"
[ "$(wc -l < "$CALLS" | tr -d ' ')" = 1 ] && [ "$(cut -f1 "$CALLS")" = "build --release -p k2-embed --bin k2-embed-pack" ] \
    && pass "default macho mode builds only host k2-embed-pack (zero 2nd k2-daemon compile)" \
    || fail "standalone macho argv" "got: $(cat "$CALLS")"
grep -q "$sha" "$work/standalone" && grep -q "$esha" "$work/standalone" \
    && pass "packed standalone daemon carries both signed k2-ptyd and k2-export sha256s" || fail "embed" "$(cat "$work/step85.log")"
grep -q "^  no builder paths in 1 file(s)" "$work/step85.log" && pass "and its daemon is checked for build paths" || fail "standalone check" "$(cat "$work/step85.log")"

# Legacy cargo fallback (K2_STANDALONE_EMBED_MODE=cargo) still reuses Step 2's package set and path maps.
: > "$CALLS"
: > "$CALLS.rf"
(
    export PATH="$stub:$PATH" K2_STANDALONE_EMBED_MODE=cargo
    unset CARGO_TARGET_DIR SDKROOT
    # shellcheck source=scripts/macos-daemon-helper-app.sh
    source "$ROOT/scripts/macos-daemon-helper-app.sh"
    k2_build_standalone_macos_daemon "$app" "$work/standalone-cargo" "$proj" > "$work/step85-cargo.log" 2>&1
) && pass "the legacy cargo fallback succeeds" || fail "standalone cargo" "$(cat "$work/step85-cargo.log")"
[ "$(wc -l < "$CALLS" | tr -d ' ')" = 1 ] && [ "$(cut -f1 "$CALLS")" = "$want" ] \
    && pass "the legacy cargo fallback uses Step 2's exact package set (k2-core is reused)" \
    || fail "standalone argv" "want: $want / got: $(cat "$CALLS")"
[ "$(cut -f2 "$CALLS")" = "embed=$helper/k2-ptyd" ] && grep -q "$sha" "$work/standalone-cargo" \
    && pass "cargo fallback embeds the signed nested k2-ptyd" || fail "embed" "$(cat "$CALLS")"
[ "$(cut -f3 "$CALLS")" = "export=$helper/k2-export" ] && grep -q "$esha" "$work/standalone-cargo" \
    && pass "and the signed nested k2-export" || fail "export embed" "$(cat "$CALLS")"
[ "$(sed -n 's/^cargo //p' "$CALLS.rf")" = "$rf_cargo" ] \
    && pass "the legacy cargo fallback runs under Step 2's exact path maps" || fail "standalone maps" "step 2: $rf_cargo / 8.5: $(cat "$CALLS.rf")"

echo "Step 2 failures and the serial order:"
: > "$CALLS"; : > "$CALLS.env"
t0=$(date +%s)
if run_step2 "$work/fail1.log" STUB_CARGO_FAIL=1 STUB_TAURI_SLEEP=30; then
    fail "a failed sidecar build fails Step 2" "$(cat "$work/fail1.log")"
else
    pass "a failed sidecar build fails Step 2"
fi
tp="$(cat "$MEET/tauri.pid" 2>/dev/null || echo none)"
pass_or '[ $(( $(date +%s) - t0 )) -lt 20 ] && ! kill -0 "$tp" 2>/dev/null && grep -q "the tauri build was stopped" "$work/fail1.log"' \
    "and stops the tauri build at once (no 30 s wait, no process left)" "pid $tp; $(cat "$work/fail1.log")"
if run_step2 "$work/leak.log" STUB_LEAK=1; then
    fail "a sidecar holding \$HOME fails Step 2" "$(cat "$work/leak.log")"
else
    pass_or 'grep -qF "FATAL: target/release/bundle/macos/K2.app/Contents/MacOS/k2-node holds the builder" "$work/leak.log" && grep -qF "/.cargo/registry/src/x-1.0/src/lib.rs" "$work/leak.log"' \
        "a sidecar holding \$HOME fails Step 2, before signing, naming the file and the string" "$(cat "$work/leak.log")"
fi
if run_step2 "$work/leak-k5.log" STUB_LEAK_K5=1; then
    fail "a k5-cli holding \$HOME fails Step 2" "$(cat "$work/leak-k5.log")"
else
    pass_or 'grep -qF "FATAL: target/release/bundle/macos/K2.app/Contents/MacOS/k5-cli holds the builder" "$work/leak-k5.log"' \
        "a k5-cli holding \$HOME fails Step 2: the build-path check runs after it is in the bundle" "$(cat "$work/leak-k5.log")"
fi
: > "$CALLS"
if run_step2 "$work/fail-arm.log" STUB_NO_ARM=1; then
    fail "a Mac without the arm64 target fails Step 2" "$(cat "$work/fail-arm.log")"
else
    pass_or 'grep -q "rustup target add aarch64-apple-darwin" "$work/fail-arm.log" && ! grep -q -- "-p k5-cli" "$CALLS"' \
        "a Mac without the arm64 target fails Step 2 before building k5-cli, and says how to fix it" "$(cat "$work/fail-arm.log")"
fi
# Step 2 (arm64 thin k5-cli) does NOT require x86_64-apple-darwin.
run_step2 "$work/arm-no-x86.log" STUB_NO_X86=1 \
    && pass "Step 2 (thin arm64 k5-cli) succeeds without x86_64-apple-darwin installed" \
    || fail "Step 2 without x86_64" "$(cat "$work/arm-no-x86.log")"
if run_step2 "$work/fail-k5v.log" STUB_K5_VERSION=1.2.3; then
    fail "a k5-cli of another version fails Step 2" "$(cat "$work/fail-k5v.log")"
else
    pass_or 'grep -q "carries version 1.2.3, the script 9.8.7" "$work/fail-k5v.log"' \
        "a k5-cli whose mark isn't cli/k2's version fails Step 2" "$(cat "$work/fail-k5v.log")"
fi
if run_step2 "$work/fail-headerpad.log" STUB_HEADER_PAD_FAIL=1; then
    fail "a k2-daemon without Mach-O header padding fails Step 2" "$(cat "$work/fail-headerpad.log")"
else
    pass_or 'grep -q "failed Mach-O header-pad check (exit 65)" "$work/fail-headerpad.log" && grep -q -- "-Wl,-headerpad,400" "$work/fail-headerpad.log" && grep -q "K2_STANDALONE_EMBED_MODE=cargo" "$work/fail-headerpad.log"' \
        "a k2-daemon without header padding fails Step 2 early (before bundling/signing) with -Wl,-headerpad,400 and cargo hint" "$(cat "$work/fail-headerpad.log")"
fi
: > "$CALLS"
run_step2 "$work/cargo-mode-skip-pad.log" K2_STANDALONE_EMBED_MODE=cargo STUB_HEADER_PAD_FAIL=1 \
    && pass_or 'grep -q "Skipping Mach-O header-pad check (K2_STANDALONE_EMBED_MODE=cargo)" "$work/cargo-mode-skip-pad.log" && ! grep -q "k2-embed-pack" "$CALLS"' \
        "Step 2 skips header-pad check cleanly when K2_STANDALONE_EMBED_MODE=cargo" "$(cat "$work/cargo-mode-skip-pad.log"; cat "$CALLS")" \
    || fail "Step 2 with K2_STANDALONE_EMBED_MODE=cargo" "$(cat "$work/cargo-mode-skip-pad.log")"
if run_step2 "$work/fail2.log" STUB_TAURI_FAIL=1; then
    fail "a failed tauri build fails Step 2" "$(cat "$work/fail2.log")"
else
    pass_or 'grep -q "FATAL: tauri build failed" "$work/fail2.log"' "a failed tauri build fails Step 2" "$(cat "$work/fail2.log")"
fi
: > "$CALLS"; : > "$CALLS.env"
rm -rf "$proj/target"
run_step2 "$work/serial.log" K2_MAC_BUILD_PARALLEL=0 \
    && pass "K2_MAC_BUILD_PARALLEL=0 still builds" || fail "serial build" "$(cat "$work/serial.log")"
pass_or 'grep -qx "tauri target= jobs=" "$CALLS.env" && [ -x "$proj/target/release/bundle/macos/K2.app/Contents/MacOS/k2-node" ] && [ -x "$proj/target/release/bundle/macos/K2.app/Contents/MacOS/k5-cli" ] && [ ! -e "$proj/target/tauri" ]' \
    "K2_MAC_BUILD_PARALLEL=0 is the old order: one target dir, cargo's own job count" "$(cat "$CALLS.env")"
# k2_mac_build_jobs with a fake core count (sysctl stubbed as a function).
jobs_for() (
    unset K2_MAC_TAURI_JOBS K2_MAC_SIDECAR_JOBS
    ncpu="$1"
    sysctl() { echo "$ncpu"; }
    # shellcheck source=scripts/lib/build-binaries.sh
    source "$ROOT/scripts/lib/build-binaries.sh" >/dev/null 2>&1
    k2_mac_build_jobs
    echo "$K2_MAC_TAURI_JOBS+$K2_MAC_SIDECAR_JOBS"
)
pass_or '[ "$(jobs_for 10)" = "3+7" ] && [ "$(jobs_for 18)" = "6+12" ] && [ "$(jobs_for 4)" = "2+2" ]' \
    "job split: a third of the cores to tauri, the rest to the sidecars (10 cores: 3+7)" "10:$(jobs_for 10) 18:$(jobs_for 18) 4:$(jobs_for 4)"

echo "The brand's app (K2_BRAND_DIR):"
tracked="$work/Info.plist.tracked"
overlay="$proj/target/brand/tauri.mac.json"
# Brand k2, every run above: tauri got no argument (the stub refuses any
# other), saw the tracked Info.plist, and nothing was written for a brand.
pass_or '[ "$(cat "$MEET/tauri.args")" = "run tauri build --bundles app" ] && cmp -s "$MEET/plist-at-build" "$tracked" && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand" ]' \
    "brand k2 (no K2_BRAND_DIR): tauri build gets --bundles app only, Info.plist untouched, no brand files" "$(cat "$MEET/tauri.args" 2>/dev/null; ls "$proj/target" 2>/dev/null)"
pass_or '[ "$(cat "$MEET/trap-after")" = "trap -- '"'"'echo ran > \"\$MEET/caller-trap\"'"'"' EXIT" ] && [ "$(cat "$MEET/caller-trap")" = ran ]' \
    "brand k2 leaves the caller's EXIT trap as it was" "$(cat "$MEET/trap-after" 2>/dev/null)"
: > "$CALLS"; : > "$CALLS.env"
rm -rf "$proj/target"
run_step2 "$work/brand-k2.log" K2_BRAND_DIR=brand/k2 \
    && pass_or '[ "$(cat "$MEET/tauri.args")" = "run tauri build --bundles app" ] && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand/tauri.mac.json" ] && [ -d "$proj/target/release/bundle/macos/K2.app" ]' \
        "K2_BRAND_DIR=brand/k2 builds K2.app exactly as with none: no --config, Info.plist untouched" "$(cat "$MEET/tauri.args"; cat "$work/brand-k2.log")" \
    || fail "K2_BRAND_DIR=brand/k2 builds" "$(cat "$work/brand-k2.log")"

# Brand k5: what the overlay must carry, from the real brand-values.
k5_plist="$(cd "$ROOT" && K2_BRAND_DIR=brand/k5 node scripts/brand-values.mjs info-plist)"
k5_overlay_ok() {
    python3 -I - "$overlay" "$ROOT/src-tauri/tauri.conf.json" <<'PY'
import json, sys
o = json.load(open(sys.argv[1])); base = json.load(open(sys.argv[2]))
assert o["productName"] == "K5" and o["identifier"] == "dev.k5.app", (o["productName"], o["identifier"])
assert o["plugins"]["updater"]["endpoints"] == ["https://dl.k5.dev/k5/releases/latest/download/latest.json"], o["plugins"]
# The overlay's windows replace the base's whole (a merge patch): every
# window keeps every macOS key of K2's; only the title is the brand's.
bw, ow = base["app"]["windows"], o["app"]["windows"]
assert len(bw) == len(ow)
for b, w in zip(bw, ow):
    assert w["title"] == "K5" + b["title"][b["title"].index(" | "):], w["title"]
    assert {k: v for k, v in b.items() if k != "title"} == {k: v for k, v in w.items() if k != "title"}, (b, w)
# Under bundle.macOS only the disk image's background is the brand's (a
# merge patch: the entitlements, the minimum system and the DMG window's
# size and positions stay K2's). bundle.icon is K5's own set
# (brand/k5 [look] icons): the base list's files, from brand/k5/icons
# (paths from src-tauri, as the base's), plus icon.ico for Windows.
assert o["bundle"].get("macOS") == {"dmg": {"background": "../brand/k5/icons/dmg-background.png"}}, o["bundle"].get("macOS")
assert base["bundle"]["macOS"]["dmg"]["background"] == "icons/dmg-background.png", base["bundle"]["macOS"]
want = ["../brand/k5/icons/" + p.split("/", 1)[1] for p in base["bundle"]["icon"]] + ["../brand/k5/icons/icon.ico"]
assert o["bundle"]["icon"] == want, (o["bundle"].get("icon"), want)
PY
}
: > "$CALLS"; : > "$CALLS.env"
rm -rf "$proj/target"
run_step2 "$work/k5.log" K2_BRAND_DIR=brand/k5 STEP2_APP=K5.app STUB_MEET=1 \
    && pass "K2_BRAND_DIR=brand/k5 builds (both builds at once)" || fail "brand k5 build" "$(cat "$work/k5.log")"
pass_or '[ "$(cat "$MEET/tauri.args")" = "run tauri build --bundles app --config $overlay" ]' \
    "brand k5: tauri build gets --bundles app --config target/brand/tauri.mac.json, nothing else" "$(cat "$MEET/tauri.args" 2>/dev/null)"
pass_or 'k5_overlay_ok' "brand k5's overlay: K5, dev.k5.app, K5's feed, K5's icons; K2's window keys (titleBarStyle, hiddenTitle, decorations...) kept" "$(k5_overlay_ok 2>&1)"
pass_or '[ "$(cat "$MEET/plist-at-build")" = "$k5_plist" ] && grep -q "<string>K5 uses your microphone" "$MEET/plist-at-build"' \
    "brand k5: tauri saw K5's Info.plist usage strings" "$(cat "$MEET/plist-at-build" 2>/dev/null)"
pass_or 'cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand/Info.plist.saved" ]' \
    "brand k5: src-tauri/Info.plist is the tracked file again afterwards, no copy left" "$(diff "$tracked" "$proj/src-tauri/Info.plist")"
pass_or '[ -x "$proj/target/release/bundle/macos/K5.app/Contents/MacOS/k5-cli" ] && [ ! -e "$proj/target/release/bundle/macos/K2.app" ] && [ "$(cat "$MEET/handover")" = target/release/bundle/macos/K5.app ]' \
    "brand k5: the bundle is K5.app, its sidecars and the handover helper in it" "$(ls -R "$proj/target/release/bundle/macos" | head -20)"
pass_or '[ "$(cat "$MEET/trap-after")" = "trap -- '"'"'echo ran > \"\$MEET/caller-trap\"'"'"' EXIT" ] && [ "$(cat "$MEET/caller-trap")" = ran ]' \
    "brand k5 gives the caller's EXIT trap back after the build" "$(cat "$MEET/trap-after" 2>/dev/null)"
rm -rf "$proj/target"
run_step2 "$work/k5-serial.log" K2_BRAND_DIR=brand/k5 STEP2_APP=K5.app K2_MAC_BUILD_PARALLEL=0 \
    && pass_or '[ "$(cat "$MEET/tauri.args")" = "run tauri build --bundles app --config $overlay" ] && [ "$(cat "$MEET/plist-at-build")" = "$k5_plist" ] && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ -d "$proj/target/release/bundle/macos/K5.app" ]' \
        "brand k5, K2_MAC_BUILD_PARALLEL=0: the same overlay and Info.plist, put back" "$(cat "$MEET/tauri.args"; cat "$work/k5-serial.log")" \
    || fail "brand k5 serial build" "$(cat "$work/k5-serial.log")"
if run_step2 "$work/k5-fail.log" K2_BRAND_DIR=brand/k5 STEP2_APP=K5.app STUB_TAURI_FAIL=1; then
    fail "a failed brand k5 tauri build fails Step 2" "$(cat "$work/k5-fail.log")"
else
    pass_or 'grep -q "FATAL: tauri build failed" "$work/k5-fail.log" && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand/Info.plist.saved" ] && [ "$(cat "$MEET/caller-trap")" = ran ]' \
        "a failed brand k5 tauri build fails Step 2 and still puts Info.plist back" "$(cat "$work/k5-fail.log")"
fi
# release.sh calls Step 2 plainly under set -e: a failure exits the script
# from inside the build; the EXIT trap puts Info.plist back, then runs the
# caller's own trap with the failing status.
rm -f "$MEET"/*
cat > "$work/errexit.sh" <<EOF
#!/bin/bash
set -euo pipefail
cd "$proj"
export PROJECT_DIR="$ROOT" PATH="$stub:\$PATH" K2_BRAND_DIR=brand/k5 STUB_CARGO_FAIL=1
unset CARGO_TARGET_DIR SDKROOT CARGO_BUILD_JOBS
source "$work/step2-stubs.sh"
trap 'echo "rc=\$?" > "\$MEET/caller-trap"' EXIT
k2_build_mac_binaries target/release/bundle/macos/K5.app
echo reached > "\$MEET/after"
EOF
erc=0
bash "$work/errexit.sh" > "$work/errexit.log" 2>&1 || erc=$?
pass_or '[ "$erc" = 1 ] && [ ! -e "$MEET/after" ] && [ "$(cat "$MEET/caller-trap")" = rc=1 ] && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand/Info.plist.saved" ] && grep -q "Info.plist put back" "$work/errexit.log"' \
    "under set -e a failed brand k5 build exits, puts Info.plist back, then runs the caller's trap (rc 1)" "erc=$erc; $(cat "$MEET/caller-trap" 2>/dev/null); $(cat "$work/errexit.log")"
# A run killed outright (no trap): its K5 Info.plist and its copy are left;
# the next brand build puts the tracked file back first.
(cd "$ROOT" && K2_BRAND_DIR=brand/k5 node scripts/brand-values.mjs info-plist) > "$proj/src-tauri/Info.plist"
mkdir -p "$proj/target/brand"
cp "$tracked" "$proj/target/brand/Info.plist.saved"
run_step2 "$work/k5-heal.log" K2_BRAND_DIR=brand/k5 STEP2_APP=K5.app \
    && pass_or '[ "$(cat "$MEET/plist-at-build")" = "$k5_plist" ] && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && grep -q "earlier run" "$work/k5-heal.log"' \
        "after a killed brand run, the next one restores the tracked Info.plist (not the K5 one) at the end" "$(diff "$tracked" "$proj/src-tauri/Info.plist"; cat "$work/k5-heal.log")" \
    || fail "brand k5 after a killed run" "$(cat "$work/k5-heal.log")"
# A killed brand k5 run, then a brand k2 build in the same checkout (no
# K2_BRAND_DIR, then brand/k2): K2.app is bundled with K2's usage strings,
# the tracked file back before tauri runs, the copy gone.
for k2dir in "" brand/k2; do
    (cd "$ROOT" && K2_BRAND_DIR=brand/k5 node scripts/brand-values.mjs info-plist) > "$proj/src-tauri/Info.plist"
    mkdir -p "$proj/target/brand"
    cp "$tracked" "$proj/target/brand/Info.plist.saved"
    k2env=STEP2_APP=K2.app
    [ -z "$k2dir" ] || k2env="K2_BRAND_DIR=$k2dir"
    run_step2 "$work/k2-heal.log" "$k2env" \
        && pass_or '[ "$(cat "$MEET/tauri.args")" = "run tauri build --bundles app" ] && cmp -s "$MEET/plist-at-build" "$tracked" && cmp -s "$proj/src-tauri/Info.plist" "$tracked" && [ ! -e "$proj/target/brand/Info.plist.saved" ] && grep -q "earlier run" "$work/k2-heal.log"' \
            "brand k2 (${k2dir:-no K2_BRAND_DIR}) after a killed brand k5 run: tauri sees the tracked Info.plist (K2's strings), copy gone" "$(diff "$tracked" "$MEET/plist-at-build"; cat "$work/k2-heal.log")" \
        || fail "brand k2 (${k2dir:-no K2_BRAND_DIR}) after a killed brand k5 run" "$(cat "$work/k2-heal.log")"
done

echo "R1 + R3b: Intel skip-frontend & thin x86_64 parallel k5-cli:"
# Missing out/renderer/index.html refuses K2_MAC_SKIP_FRONTEND_BUILD=1 loudly.
rm -rf "$proj/out"
if run_step2 "$work/skip-fe-miss.log" K2_MAC_SKIP_FRONTEND_BUILD=1; then
    fail "K2_MAC_SKIP_FRONTEND_BUILD=1 without out/renderer/index.html should fail"
else
    pass_or 'grep -q "out/renderer/index.html is missing" "$work/skip-fe-miss.log"' \
        "K2_MAC_SKIP_FRONTEND_BUILD=1 fails loudly when out/renderer/index.html is missing" "$(cat "$work/skip-fe-miss.log")"
fi
# With out/renderer/index.html + target/brand-shell/k5/k2:
# Intel cross-build skips duplicate vite:build (passes beforeBuildCommand override
# keeping ./scripts/fetch-frpc.sh) and builds thin x86_64 k5-cli ONLY in parallel
# in target/k5-cli (never rebuilds arm64 or runs lipo).
mkdir -p "$proj/out/renderer" "$proj/target/brand-shell/k5"
printf '<html></html>\n' > "$proj/out/renderer/index.html"
printf '#!/bin/sh\n' > "$proj/target/brand-shell/k5/k2"
: > "$CALLS"; : > "$CALLS.env"
(
    # A caller with no EXIT trap of its own: bash 5's `trap -p` still prints
    # this script's in a subshell, so the build would give that one back and
    # it would remove $work under the checks below.
    trap - EXIT
    set -euo pipefail
    cd "$proj"
    export PROJECT_DIR="$ROOT" PATH="$stub:$PATH" K2_BRAND_DIR=brand/k5
    export K2_MAC_TARGET=x86_64-apple-darwin K2_MAC_SKIP_FRONTEND_BUILD=1 STUB_MEET=1
    unset CARGO_TARGET_DIR SDKROOT CARGO_BUILD_JOBS
    source "$work/step2-stubs.sh"
    k2_build_mac_binaries "target/x86_64-apple-darwin/release/bundle/macos/K5.app"
) > "$work/r3b-intel.log" 2>&1 \
    && pass "Intel cross-build with K2_MAC_SKIP_FRONTEND_BUILD=1 + parallel thin x86_64 k5-cli succeeds" \
    || fail "Intel cross-build" "$(cat "$work/r3b-intel.log")"
pass_or 'grep -qF -- "--config {\"build\":{\"beforeBuildCommand\":\"./scripts/fetch-frpc.sh\"}}" "$MEET/tauri.args"' \
    "R3b: Intel tauri build overrides beforeBuildCommand to ./scripts/fetch-frpc.sh only (skips duplicate vite:build)" "$(cat "$MEET/tauri.args" 2>/dev/null)"
want_k5_x64="build --release -p k5-cli --bin k5-cli --target x86_64-apple-darwin"
pass_or '[ "$(wc -l < "$CALLS" | tr -d " ")" = 3 ] && grep -qxF "$want_k5_x64	embed=	export=" "$CALLS" && grep -qxF "$want_ep	embed=	export=" "$CALLS" && ! grep -q "aarch64-apple-darwin" "$CALLS"' \
    "R1 A-V1 + R4: Intel cross-build builds thin x86_64 k5-cli only (never arm64 or lipo) plus host k2-embed-pack check-header" "$(cat "$CALLS")"
pass_or 'grep -q "^target=$proj/target/k5-cli " "$CALLS.env"' \
    "R1 A-V3: Intel k5-cli runs in its own target/k5-cli dir in parallel with sidecars" "$(cat "$CALLS.env")"
pass_or 'python3 -I "$ROOT/scripts/lib/check-k5-cli.py" "$proj/target/x86_64-apple-darwin/release/bundle/macos/K5.app/Contents/MacOS/k5-cli" "$proj/cli/k2" macos-x86_64 >/dev/null' \
    "R1 A-V1: thin x86_64 k5-cli is bundled in Intel K5.app and passes check-k5-cli.py macos-x86_64" "$(ls -la "$proj/target/x86_64-apple-darwin/release/bundle/macos/K5.app/Contents/MacOS" 2>/dev/null)"
# Missing x86_64 target fails Intel cross-build before building k5-cli.
: > "$CALLS"
if (
    # No EXIT trap of its own either (as the Intel build's above, af93cfc15f):
    # on bash 5 the build would give back this script's and remove $work.
    trap - EXIT
    set -euo pipefail
    cd "$proj"
    export PROJECT_DIR="$ROOT" PATH="$stub:$PATH" K2_BRAND_DIR=brand/k5
    export K2_MAC_TARGET=x86_64-apple-darwin K2_MAC_SKIP_FRONTEND_BUILD=1 STUB_NO_X86=1
    unset CARGO_TARGET_DIR SDKROOT CARGO_BUILD_JOBS
    source "$work/step2-stubs.sh"
    k2_build_mac_binaries "target/x86_64-apple-darwin/release/bundle/macos/K5.app"
) > "$work/fail-intel-x86.log" 2>&1; then
    fail "Intel cross-build without x86_64 target should fail" "$(cat "$work/fail-intel-x86.log")"
else
    pass_or 'grep -q "rustup target add x86_64-apple-darwin" "$work/fail-intel-x86.log" && ! grep -q -- "-p k5-cli" "$CALLS"' \
        "Intel cross-build without x86_64 target fails before building k5-cli" "$(cat "$work/fail-intel-x86.log")"
fi

# Serial path also unsets APPLE_SIGNING_IDENTITY during tauri build.
run_step2 "$work/r3b-serial-sign.log" K2_MAC_BUILD_PARALLEL=0 APPLE_SIGNING_IDENTITY="Developer ID Application: Test" \
    && pass_or '[ "$(cat "$MEET/tauri.signing_identity" 2>/dev/null)" = "UNSET" ]' \
        "R3b: APPLE_SIGNING_IDENTITY is unset during serial tauri build" \
        "got: $(cat "$MEET/tauri.signing_identity" 2>/dev/null)" \
    || fail "R3b serial tauri build" "$(cat "$work/r3b-serial-sign.log")"

grep -q 'k2_path_mapped bun run tauri build --bundles app ${K2_MAC_TARGET_ARGS\[@\]+"${K2_MAC_TARGET_ARGS\[@\]}"} ${K2_MAC_BRAND_ARGS\[@\]+"${K2_MAC_BRAND_ARGS\[@\]}"} ${K2_MAC_FRONTEND_ARGS\[@\]+"${K2_MAC_FRONTEND_ARGS\[@\]}"} ||' "$ROOT/scripts/lib/build-binaries.sh" \
    && grep -q '${K2_MAC_TARGET_ARGS\[@\]+"${K2_MAC_TARGET_ARGS\[@\]}"} ${K2_MAC_BRAND_ARGS\[@\]+"${K2_MAC_BRAND_ARGS\[@\]}"} ${K2_MAC_FRONTEND_ARGS\[@\]+"${K2_MAC_FRONTEND_ARGS\[@\]}"} 2>&1' "$ROOT/scripts/lib/build-binaries.sh" \
    && [ "$(grep -v '^[[:space:]]*#' "$ROOT/scripts/lib/build-binaries.sh" | grep -c 'bun run tauri build')" = 2 ] \
    && pass "both tauri builds (serial and parallel; the Intel app's too) carry --bundles app, brand, and frontend-skip arguments" || fail "build-binaries.sh" "a tauri build missing expected args"

echo "No second list:"
n="$(grep -c 'cargo build --release' "$ROOT/scripts/lib/build-binaries.sh")"
[ "$n" = 2 ] && grep -q 'cargo build --release "${K2_MAC_SIDECAR_CARGO_ARGS\[@\]}"' "$ROOT/scripts/lib/build-binaries.sh" \
    && grep -q 'cargo build --release -p k5-cli --bin k5-cli "${args\[@\]}"' "$ROOT/scripts/lib/build-binaries.sh" \
    && pass "build-binaries.sh has two cargo builds: the shared array and the k5 program" || fail "build-binaries.sh" "$n cargo build lines"
grep -q 'cargo build --release "${K2_MAC_SIDECAR_CARGO_ARGS\[@\]}"' "$ROOT/scripts/macos-daemon-helper-app.sh" \
    && ! grep -q 'cargo build --release -p k2-daemon' "$ROOT/scripts/macos-daemon-helper-app.sh" \
    && pass "the standalone daemon builds from the shared array" || fail "helper" "own package list in macos-daemon-helper-app.sh"
grep -q '^k2_build_mac_binaries "target/release/bundle/macos/${K2RN_APP}"$' "$ROOT/scripts/release.sh" \
    && pass "release.sh Step 2 calls k2_build_mac_binaries" || fail "release.sh" "Step 2 no longer calls k2_build_mac_binaries"
for s in build-binaries.sh; do bash -n "$ROOT/scripts/lib/$s" && pass "bash -n $s" || fail "bash -n $s" syntax; done
for s in macos-daemon-helper-app.sh macos-screen-helper-app.sh measure-clean-build.sh; do bash -n "$ROOT/scripts/$s" && pass "bash -n $s" || fail "bash -n $s" syntax; done

echo ""
echo "build-once: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
