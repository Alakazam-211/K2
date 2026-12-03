#!/usr/bin/env bash
# fetch-frpc.sh's Intel Mac path (0.47.0): the x86_64 app's frpc is frp's
# darwin_amd64 build, staged only when the archive has the sha256 the
# script pins, and only as a thin x86_64 Mach-O. The arm64 path (the
# maintainer-staged binary) is unchanged and not run here.
#
# Bites: an archive one byte off is refused and nothing is staged; the
# triple comes from TAURI_ENV_TARGET_TRIPLE (what `tauri build --target
# x86_64-apple-darwin` sets for beforeBuildCommand); a staged file changed
# afterwards is replaced, not trusted (held to the frpc sha256 pinned in the
# script, never to a hash file beside it); FRPC_SRC for the Intel triple is
# refused unless it is the pinned frpc; a FRPC_TARGET_TRIPLE still wins.
#
# Needs a Mac (lipo) and the archive: FRP_DARWIN_AMD64_ARCHIVE=<path>, else
# it is downloaded once from frp's release (the test fails without it).
#
# Run with: bash tests/packaging/fetch-frpc-darwin-x64.sh
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  PASS: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; }

command -v lipo >/dev/null 2>&1 || { echo "FAIL: this test needs lipo (a Mac)"; exit 1; }

work="$(mktemp -d -t k2-fetch-frpc)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/tree/scripts" "$work/tree/src-tauri"
cp "$ROOT/scripts/fetch-frpc.sh" "$work/tree/scripts/"
dest="$work/tree/src-tauri/binaries/frpc-x86_64-apple-darwin"
pin="$(sed -n 's/^FRP_DARWIN_AMD64_SHA256="\([0-9a-f]\{64\}\)"$/\1/p' "$ROOT/scripts/fetch-frpc.sh")"
ver="$(sed -n 's/^FRP_VERSION="\(.*\)"$/\1/p' "$ROOT/scripts/fetch-frpc.sh")"
[ -n "$pin" ] && [ -n "$ver" ] || { echo "FAIL: fetch-frpc.sh pins no darwin_amd64 sha256 or version"; exit 1; }

archive="${FRP_DARWIN_AMD64_ARCHIVE:-}"
if [ -z "$archive" ]; then
    archive="$work/frp_${ver}_darwin_amd64.tar.gz"
    curl -fsSL --retry 3 -o "$archive" "https://github.com/fatedier/frp/releases/download/v${ver}/frp_${ver}_darwin_amd64.tar.gz" \
        || { echo "FAIL: could not download frp ${ver} darwin_amd64 (set FRP_DARWIN_AMD64_ARCHIVE)"; exit 1; }
fi
[ "$(shasum -a 256 < "$archive" | awk '{ print $1 }')" = "$pin" ] || { echo "FAIL: $archive is not the pinned archive"; exit 1; }

run() { (cd "$work/tree" && env -u FRPC_SRC -u FRPC_TARGET_TRIPLE -u TAURI_ENV_TARGET_TRIPLE "$@" bash scripts/fetch-frpc.sh) > "$work/out" 2>&1; }

echo "A tampered archive:"
cp "$archive" "$work/tampered.tar.gz"
printf 'x' >> "$work/tampered.tar.gz"
if ! run FRPC_ARCHIVE_SRC="$work/tampered.tar.gz" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin \
    && grep -qF "pinned $pin; refusing" "$work/out" && [ ! -e "$dest" ]; then
    ok "an archive one byte off is refused, nothing staged"
else
    bad "tampered archive" "$(cat "$work/out")"
fi

echo "The pinned archive, triple from tauri build:"
if run FRPC_ARCHIVE_SRC="$archive" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin && [ -x "$dest" ]; then
    ok "staged as frpc-x86_64-apple-darwin"
else
    bad "staging the pinned archive" "$(cat "$work/out")"
fi
if [ "$(lipo -archs "$dest" 2>/dev/null)" = x86_64 ]; then ok "a thin x86_64 Mach-O"; else bad "thin x86_64" "$(lipo -archs "$dest" 2>&1)"; fi
if [ ! -e "$work/tree/src-tauri/binaries/frpc-aarch64-apple-darwin" ]; then ok "the arm64 name is untouched"; else bad "arm64 name written"; fi
if run FRPC_ARCHIVE_SRC="$archive" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin && grep -q "nothing to do" "$work/out"; then
    ok "a second run keeps the checked file"
else
    bad "second run" "$(cat "$work/out")"
fi

echo "A staged file changed afterwards:"
printf 'not frpc' > "$dest"
if run FRPC_ARCHIVE_SRC="$archive" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin && ! grep -q "nothing to do" "$work/out" \
    && [ "$(lipo -archs "$dest" 2>/dev/null)" = x86_64 ]; then
    ok "it is replaced from the archive, not trusted"
else
    bad "changed staged file" "$(cat "$work/out")"
fi

echo "The staged file is held to the frpc pin, never to a hash file beside it (Steward 12-03):"
if grep -q '^FRP_DARWIN_AMD64_FRPC_SHA256="[0-9a-f]\{64\}"$' "$ROOT/scripts/fetch-frpc.sh"; then ok "fetch-frpc.sh pins the extracted frpc's own sha256"; else bad "no frpc pin"; fi
frpc_pin="$(sed -n 's/^FRP_DARWIN_AMD64_FRPC_SHA256="\([0-9a-f]\{64\}\)"$/\1/p' "$ROOT/scripts/fetch-frpc.sh")"
if [ "$(shasum -a 256 < "$dest" | awk '{ print $1 }')" = "$frpc_pin" ]; then ok "the staged frpc has the pinned sha256"; else bad "staged frpc sha256"; fi
# Swap in another thin x86_64 program and write hash files that agree with it
# (what the old 'already staged' check trusted): replaced, not kept.
printf 'int main(void){return 0;}\n' > "$work/p.c"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$work/other-x64" "$work/p.c" || { echo "FAIL: cc x86_64"; exit 1; }
cp "$work/other-x64" "$dest"
shasum -a 256 < "$dest" | awk '{ print $1 }' > "$dest.sha256"
printf '%s\n' "$pin" > "$dest.archive-sha256"
if run FRPC_ARCHIVE_SRC="$archive" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin && ! grep -q "nothing to do" "$work/out" \
    && [ "$(shasum -a 256 < "$dest" | awk '{ print $1 }')" = "$frpc_pin" ] && [ ! -e "$dest.sha256" ] && [ ! -e "$dest.archive-sha256" ]; then
    ok "another x86_64 program with matching hash files: replaced from the archive"
else
    bad "swapped staged file" "$(cat "$work/out")"
fi
if ! run FRPC_SRC="$work/other-x64" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin \
    && grep -qF "is not the pinned frp v$ver darwin_amd64 frpc" "$work/out" \
    && [ "$(shasum -a 256 < "$dest" | awk '{ print $1 }')" = "$frpc_pin" ]; then
    ok "FRPC_SRC for the Intel app: another program is refused, the staged frpc kept"
else
    bad "FRPC_SRC other program" "$(cat "$work/out")"
fi
tar -xzf "$archive" -C "$work" "frp_${ver}_darwin_amd64/frpc"
rm -f "$dest"
if run FRPC_SRC="$work/frp_${ver}_darwin_amd64/frpc" TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin \
    && [ "$(shasum -a 256 < "$dest" | awk '{ print $1 }')" = "$frpc_pin" ]; then
    ok "FRPC_SRC that is the pinned frpc: staged"
else
    bad "FRPC_SRC pinned frpc" "$(cat "$work/out")"
fi

echo "FRPC_TARGET_TRIPLE wins over tauri's triple:"
rm -f "$dest"
if run FRPC_ARCHIVE_SRC="$archive" FRPC_TARGET_TRIPLE=x86_64-apple-darwin TAURI_ENV_TARGET_TRIPLE=aarch64-apple-darwin \
    && [ -x "$dest" ]; then
    ok "FRPC_TARGET_TRIPLE=x86_64-apple-darwin stages the Intel frpc"
else
    bad "FRPC_TARGET_TRIPLE" "$(cat "$work/out")"
fi

echo ""
echo "fetch-frpc-darwin-x64: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
