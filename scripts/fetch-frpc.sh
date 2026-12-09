#!/bin/bash
# fetch-frpc.sh — stage the `frpc` tunnel client as a Tauri externalBin
# (sidecar) so `tauri build` bundles it with the app. On macOS the
# bundler signs it with our Developer ID + hardened runtime and
# notarization covers it; a binary shipped INSIDE the notarized app
# (and re-staged by our own process at runtime) runs cleanly on a fresh
# HOST machine with ZERO manual setup — no `brew install frpc`, and no
# Gatekeeper quarantine block (which is what bites a network-downloaded
# binary). On Linux the deb/rpm/AppImage bundles install it next to the
# app binary the same way.
#
# frp (fatedier/frp) is licensed under Apache-2.0:
#   https://github.com/fatedier/frp/blob/master/LICENSE
# We redistribute the unmodified `frpc` client binary under that license.
#
# Tauri's externalBin convention requires the file be suffixed with the
# Rust target triple, e.g. `frpc-aarch64-apple-darwin`. The bundler
# strips the suffix when copying into the app (-> just `frpc`).
#
# Sources, in order of precedence:
#   1. FRPC_SRC=/path/to/frpc          — explicit override, any platform.
#   2. macOS triples: a known-good frpc already staged at ~/.k2/bin/frpc
#      (historical maintainer-box flow, unchanged).
#   3. Linux triples: download the pinned frp release archive straight
#      from GitHub, verify it against the release's sha256 checksum
#      manifest, and extract `frpc`.
#   4. x86_64-pc-windows-msvc: the same pinned, checksum-verified
#      download of frp's windows_amd64 zip (needs `unzip`; run it on a
#      Mac or Linux box and copy the result to the Windows build box),
#      staged as `frpc-x86_64-pc-windows-msvc.exe`.
#   5. x86_64-apple-darwin (the Intel Mac's own app, 0.47.0): frp's
#      darwin_amd64 archive (or FRPC_ARCHIVE_SRC=<that archive>), checked
#      against the sha256 pinned HERE (FRP_DARWIN_AMD64_SHA256). The frpc
#      inside must be a thin x86_64 Mach-O (no universal file in the Intel
#      app) with the sha256 pinned here (FRP_DARWIN_AMD64_FRPC_SHA256).
#      FRPC_SRC is refused for this triple unless it is that same file.
#
# The staged binary lands in src-tauri/binaries/ (gitignored — a ~14MB
# binary must NOT bloat the repo).
set -euo pipefail

# Pinned frp release for the download path. MUST match the version of
# the maintainer-staged macOS binary (frpc-aarch64-apple-darwin reports
# 0.61.1 via `frpc -v`) so every platform ships the same frp.
FRP_VERSION="0.61.1"

# The darwin_amd64 archive's sha256 (frp's own frp_sha256_checksums.txt for
# v0.61.1, read 2026-12-03). A FRP_VERSION bump changes it too.
FRP_DARWIN_AMD64_SHA256="403a0ee5e92f083a863d984b7af1e9d70ba2aaa28e87f42f1fe085adf76b8491"
# The frpc inside that archive, its own sha256 (extracted 2026-12-03 from the
# archive above). The staged file is held to this, every run: never to a
# hash file this script wrote, and never to FRPC_SRC.
FRP_DARWIN_AMD64_FRPC_SHA256="e4b91421eba6108848ede6ffaf4d64ff1e6dff226a023f9f292829d666f9d916"
# The windows_amd64 frpc.exe inside frp_0.61.1_windows_amd64.zip (matches
# scripts/k2sign/policy ac.pinned.frpc). Short-circuits repeated calls when
# release.sh Step 1.6c pre-fetches frpc.exe before backgrounding AX41.
FRP_WINDOWS_AMD64_FRPC_SHA256="d9a8cf8bc61bd5c8d57a2a4801316a18291f76d45dc5fd8aaf425bd91b57159d"

# Resolve the Rust target triple. Explicit FRPC_TARGET_TRIPLE wins; then
# the triple `tauri build` is building for (it sets TAURI_ENV_TARGET_TRIPLE
# for beforeBuildCommand: `--target x86_64-apple-darwin` gives the Intel
# app's frpc); otherwise detect Linux hosts, and default to
# aarch64-apple-darwin (Apple Silicon, the historical default) everywhere
# else.
TRIPLE="${FRPC_TARGET_TRIPLE:-${TAURI_ENV_TARGET_TRIPLE:-}}"
if [ -z "$TRIPLE" ]; then
    case "$(uname -s)" in
        Linux)
            case "$(uname -m)" in
                x86_64)          TRIPLE="x86_64-unknown-linux-gnu" ;;
                aarch64 | arm64) TRIPLE="aarch64-unknown-linux-gnu" ;;
                *)
                    echo "fetch-frpc: FATAL — unsupported Linux arch $(uname -m)" >&2
                    echo "  Set FRPC_TARGET_TRIPLE + FRPC_SRC explicitly." >&2
                    exit 1
                    ;;
            esac
            ;;
        *)
            TRIPLE="aarch64-apple-darwin"
            ;;
    esac
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
DEST_DIR="$PROJECT_DIR/src-tauri/binaries"
DEST="$DEST_DIR/frpc-${TRIPLE}"
case "$TRIPLE" in
    *-windows-*) DEST="${DEST}.exe" ;;
esac
mkdir -p "$DEST_DIR"

# ── Path A: copy a local frpc (explicit FRPC_SRC, or the macOS default) ──
stage_from_local() {
    local src="$1"
    if [ ! -x "$src" ]; then
        echo "fetch-frpc: FATAL — no executable frpc at $src" >&2
        echo "  Set FRPC_SRC=/path/to/frpc, or place a working frpc client" >&2
        echo "  (fatedier/frp v0.61+, Apache-2.0) at ~/.k2/bin/frpc." >&2
        exit 1
    fi
    cp "$src" "$DEST"
    chmod +x "$DEST"
    echo "fetch-frpc: staged $src -> $DEST"
}

# ── Path B: download the pinned frp release from GitHub (Linux) ────────
stage_from_github() {
    local frp_arch
    case "$TRIPLE" in
        x86_64-unknown-linux-gnu)  frp_arch="amd64" ;;
        aarch64-unknown-linux-gnu) frp_arch="arm64" ;;
        x86_64-pc-windows-msvc)    stage_windows_from_github; return ;;
        *)
            echo "fetch-frpc: FATAL — no frp release mapping for triple $TRIPLE" >&2
            echo "  Set FRPC_SRC=/path/to/frpc to stage a local binary instead." >&2
            exit 1
            ;;
    esac

    # Short-circuit: already staged at the pinned version? Skip the
    # network round-trip (beforeBuildCommand runs this on every build).
    if [ -x "$DEST" ]; then
        local have
        have="$("$DEST" -v 2>/dev/null || true)"
        if [ "$have" = "$FRP_VERSION" ]; then
            echo "fetch-frpc: $DEST already staged at frp v$FRP_VERSION — nothing to do"
            return 0
        fi
    fi

    local base="https://github.com/fatedier/frp/releases/download/v${FRP_VERSION}"
    local dirname="frp_${FRP_VERSION}_linux_${frp_arch}"
    local archive="${dirname}.tar.gz"
    local tmp
    tmp="$(mktemp -d)"
    # NB: expand now — `local tmp` is out of scope when the EXIT trap runs.
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" EXIT

    echo "fetch-frpc: downloading $base/$archive"
    curl -fsSL --retry 3 -o "$tmp/$archive" "$base/$archive"
    curl -fsSL --retry 3 -o "$tmp/frp_sha256_checksums.txt" "$base/frp_sha256_checksums.txt"

    # Verify the archive against the release's checksum manifest.
    (
        cd "$tmp"
        grep " ${archive}\$" frp_sha256_checksums.txt > checksum.expected
        if command -v sha256sum >/dev/null 2>&1; then
            sha256sum -c checksum.expected
        else
            shasum -a 256 -c checksum.expected # macOS fallback
        fi
    )

    tar -xzf "$tmp/$archive" -C "$tmp" "${dirname}/frpc"

    # Size sanity: a real frpc is ~10-15MB; anything tiny is an error
    # page / truncated download that checksum failure should have
    # caught, but belt-and-suspenders before we bless it as a sidecar.
    local size
    size=$(wc -c < "$tmp/${dirname}/frpc")
    if [ "$size" -lt 4000000 ]; then
        echo "fetch-frpc: FATAL — extracted frpc is only ${size} bytes; refusing" >&2
        exit 1
    fi

    install -m 0755 "$tmp/${dirname}/frpc" "$DEST"
    echo "fetch-frpc: staged frp v$FRP_VERSION (${frp_arch}) -> $DEST (${size} bytes)"
}

# ── Path D: the Intel Mac (x86_64-apple-darwin), pinned here ───────────
# The arm64 path stays the maintainer-staged binary (Path A); the Intel
# app's frpc is frp's darwin_amd64 build, checked against the sha256 this
# script pins (taken from frp's own checksum file), and only a thin x86_64
# Mach-O is staged.
frpc_x64_pinned() { # <file>: it is the pinned darwin_amd64 frpc
    [ -f "$1" ] && [ ! -L "$1" ] && [ "$(shasum -a 256 < "$1" | awk '{ print $1 }')" = "$FRP_DARWIN_AMD64_FRPC_SHA256" ]
}
stage_darwin_x64_from_release() {
    # Held to the pin in this script, never to a hash file beside it.
    rm -f "$DEST.archive-sha256" "$DEST.sha256"
    if frpc_x64_pinned "$DEST" && [ -x "$DEST" ]; then
        echo "fetch-frpc: $DEST already staged from frp v$FRP_VERSION darwin_amd64 (pinned sha256) — nothing to do"
        return 0
    fi
    rm -f "$DEST"
    local base="https://github.com/fatedier/frp/releases/download/v${FRP_VERSION}"
    local dirname="frp_${FRP_VERSION}_darwin_amd64"
    local archive="${dirname}.tar.gz"
    local tmp got size archs
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" EXIT
    # FRPC_ARCHIVE_SRC: a copy of the archive already here (a box without
    # internet, the packaging test); checked against the pin all the same.
    if [ -n "${FRPC_ARCHIVE_SRC:-}" ]; then
        cp "$FRPC_ARCHIVE_SRC" "$tmp/$archive"
    else
        echo "fetch-frpc: downloading $base/$archive"
        curl -fsSL --retry 3 -o "$tmp/$archive" "$base/$archive"
    fi
    got="$(shasum -a 256 < "$tmp/$archive" | awk '{ print $1 }')"
    if [ "$got" != "$FRP_DARWIN_AMD64_SHA256" ]; then
        echo "fetch-frpc: FATAL — $archive is sha256 $got, pinned $FRP_DARWIN_AMD64_SHA256; refusing" >&2
        exit 1
    fi
    tar -xzf "$tmp/$archive" -C "$tmp" "${dirname}/frpc"
    size=$(wc -c < "$tmp/${dirname}/frpc")
    if [ "$size" -lt 4000000 ]; then
        echo "fetch-frpc: FATAL — extracted frpc is only ${size} bytes; refusing" >&2
        exit 1
    fi
    archs="$(lipo -archs "$tmp/${dirname}/frpc" 2>/dev/null || true)"
    if [ "$archs" != x86_64 ]; then
        echo "fetch-frpc: FATAL — $archive's frpc is '${archs:-not a Mach-O}', not a thin x86_64 Mach-O; refusing" >&2
        exit 1
    fi
    if ! frpc_x64_pinned "$tmp/${dirname}/frpc"; then
        echo "fetch-frpc: FATAL — $archive's frpc is not the pinned frpc (sha256 $FRP_DARWIN_AMD64_FRPC_SHA256); refusing" >&2
        exit 1
    fi
    install -m 0755 "$tmp/${dirname}/frpc" "$DEST"
    frpc_x64_pinned "$DEST" || { echo "fetch-frpc: FATAL — $DEST changed while it was staged; refusing" >&2; rm -f "$DEST"; exit 1; }
    echo "fetch-frpc: staged frp v$FRP_VERSION (darwin amd64, pinned sha256) -> $DEST (${size} bytes)"
}

# ── Path C: the pinned frp Windows zip (x86_64), checksum-verified ──────
# Never executed here (a .exe on a Mac/Linux box); the size check and the
# release's sha256 manifest are what bless it.
frpc_win_x64_pinned() { # <file>: it is the pinned windows_amd64 frpc.exe
    local got=""
    [ -f "$1" ] && [ ! -L "$1" ] || return 1
    if command -v sha256sum >/dev/null 2>&1; then
        got="$(sha256sum "$1" | awk '{ print $1 }')"
    else
        got="$(shasum -a 256 < "$1" | awk '{ print $1 }')"
    fi
    [ "$got" = "$FRP_WINDOWS_AMD64_FRPC_SHA256" ]
}
stage_windows_from_github() {
    if frpc_win_x64_pinned "$DEST"; then
        echo "fetch-frpc: $DEST already staged from frp v$FRP_VERSION windows_amd64 (pinned sha256) — nothing to do"
        return 0
    fi
    command -v unzip >/dev/null 2>&1 || { echo "fetch-frpc: FATAL — unzip is needed for the Windows zip" >&2; exit 1; }
    local base="https://github.com/fatedier/frp/releases/download/v${FRP_VERSION}"
    local dirname="frp_${FRP_VERSION}_windows_amd64"
    local archive="${dirname}.zip"
    local tmp
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" EXIT
    echo "fetch-frpc: downloading $base/$archive"
    curl -fsSL --retry 3 -o "$tmp/$archive" "$base/$archive"
    curl -fsSL --retry 3 -o "$tmp/frp_sha256_checksums.txt" "$base/frp_sha256_checksums.txt"
    (
        cd "$tmp"
        grep " ${archive}\$" frp_sha256_checksums.txt > checksum.expected
        if command -v sha256sum >/dev/null 2>&1; then
            sha256sum -c checksum.expected
        else
            shasum -a 256 -c checksum.expected
        fi
    )
    unzip -q -o "$tmp/$archive" "${dirname}/frpc.exe" -d "$tmp"
    local size
    size=$(wc -c < "$tmp/${dirname}/frpc.exe")
    if [ "$size" -lt 4000000 ]; then
        echo "fetch-frpc: FATAL — extracted frpc.exe is only ${size} bytes; refusing" >&2
        exit 1
    fi
    frpc_win_x64_pinned "$tmp/${dirname}/frpc.exe" \
        || { echo "fetch-frpc: FATAL — extracted frpc.exe sha256 does not match pin $FRP_WINDOWS_AMD64_FRPC_SHA256" >&2; exit 1; }
    cp "$tmp/${dirname}/frpc.exe" "$DEST"
    echo "fetch-frpc: staged frp v$FRP_VERSION (windows amd64, pinned sha256) -> $DEST (${size} bytes)"
}

if [ -n "${FRPC_SRC:-}" ] && [ "$TRIPLE" = x86_64-apple-darwin ]; then
    # The Intel app's frpc is the pinned one, whoever offers it.
    frpc_x64_pinned "$FRPC_SRC" || { echo "fetch-frpc: FATAL — FRPC_SRC=$FRPC_SRC is not the pinned frp v$FRP_VERSION darwin_amd64 frpc (sha256 $FRP_DARWIN_AMD64_FRPC_SHA256); refusing" >&2; exit 1; }
    mkdir -p "$(dirname "$DEST")"
    rm -f "$DEST" "$DEST.archive-sha256" "$DEST.sha256"
    install -m 0755 "$FRPC_SRC" "$DEST"
    frpc_x64_pinned "$DEST" || { echo "fetch-frpc: FATAL — $DEST changed while it was staged; refusing" >&2; rm -f "$DEST"; exit 1; }
    echo "fetch-frpc: staged the pinned darwin_amd64 frpc from FRPC_SRC -> $DEST"
elif [ -n "${FRPC_SRC:-}" ]; then
    stage_from_local "$FRPC_SRC"
else
    case "$TRIPLE" in
        x86_64-apple-darwin) stage_darwin_x64_from_release ;;
        *-apple-darwin) stage_from_local "$HOME/.k2/bin/frpc" ;;
        *-linux-gnu)    stage_from_github ;;
        x86_64-pc-windows-msvc) stage_windows_from_github ;;
        *)
            echo "fetch-frpc: FATAL — no source strategy for triple $TRIPLE (set FRPC_SRC)" >&2
            exit 1
            ;;
    esac
fi

case "$TRIPLE" in
    *-windows-*) exit 0 ;; # can't run a .exe here; checksum + size checked
    # An x86_64 Mach-O on Apple silicon runs only under Rosetta: the pinned
    # sha256 and the thin x86_64 check above are what bless it there.
    x86_64-apple-darwin) [ "$(uname -m)" = x86_64 ] || exit 0 ;;
esac
"$DEST" --version 2>/dev/null \
    && echo "fetch-frpc: sidecar reports version OK" \
    || echo "fetch-frpc: warning — could not read --version (continuing)"
