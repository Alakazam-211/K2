#!/usr/bin/env bash
# cross-toolchain.sh — the hash-pinned toolchain for the Linux aarch64
# release build cross-compiled on an x86_64 node (scripts/ci/build-linux-
# bins.sh). Sourced; sets no shell options. Every function returns non-zero
# and says why on failure; nothing here is trusted unless its sha256 is the
# one scripts/ci/cross-pins.sh pins (Steward, 11-11: a build tool that
# produces something we sign is hash-pinned).
#
#   k2_cross_fetch <url> <sha256> <out>     download, then refuse other bytes
#   k2_cross_toolchain <host-arch> <dir>    zig from its release tarball and
#                                           cargo-zigbuild built from its
#                                           crates.io source (--locked), both
#                                           checked against the pins; puts
#                                           both first on PATH and sets
#                                           K2_CROSS_ZIG_TARBALL_SHA256,
#                                           K2_CROSS_ZIGBUILD_CRATE_SHA256
#                                           (what build-info.json records)
#
# Needs curl, tar with xz, and cargo (the job's pinned Rust).

_k2_cross_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi
}

# _k2_cross_is_readonly_trusted <cache_root> <exe_path>
# Returns 0 ONLY when <exe_path> (under <cache_root>) is provably read-only to
# jobs (fail-closed):
#   - current euid != 0 (root can always write)
#   - dirname(cache_root) (e.g. <node_home>/toolchains), cache_root, every
#     intermediate directory down to exe_path, and exe_path itself:
#       * exist and are NOT symlinks (no symlink swap)
#       * are NOT owned by the running job's euid (job cannot chmod u+w)
#       * have NO group-write or world-write bits ((mode & 0o022) == 0)
#       * fail os.access(p, os.W_OK) (catches ACLs as well as POSIX bits)
#   - cache_root through exe_path all share one non-job owner UID (e.g. k2node)
#   - intermediate entries are dirs; exe_path is a regular executable file
#
# This prevents any job-writable or job-owned cache from planting a binary that
# a later L2/V2 release job would execute. On tenant-walled K2 Compute nodes,
# <node_home>/toolchains is owned by k2node/_k2node (0755) while jobs run as
# k2t-<slot> (different UID, read-only).
_k2_cross_is_readonly_trusted() {
    local cache_root="$1" exe_path="$2"
    command -v python3 >/dev/null 2>&1 || return 1
    python3 -I - "$cache_root" "$exe_path" <<'PY'
import os, stat, sys

cache_root = os.path.abspath(sys.argv[1])
exe_path = os.path.abspath(sys.argv[2])
euid = os.geteuid()
if euid == 0:
    sys.exit(1)

rel = os.path.relpath(exe_path, cache_root)
if rel == "." or rel.startswith("..") or os.path.isabs(rel):
    sys.exit(1)

def check_one(path, expect_dir, expected_uid=None):
    try:
        st = os.lstat(path)
    except OSError:
        sys.exit(1)
    if stat.S_ISLNK(st.st_mode):
        sys.exit(1)
    if expect_dir:
        if not stat.S_ISDIR(st.st_mode):
            sys.exit(1)
    else:
        if not stat.S_ISREG(st.st_mode) or not os.access(path, os.X_OK):
            sys.exit(1)
    if st.st_uid == euid:
        sys.exit(1)
    if expected_uid is not None and st.st_uid != expected_uid:
        sys.exit(1)
    if (st.st_mode & 0o022) != 0:
        sys.exit(1)
    if os.access(path, os.W_OK):
        sys.exit(1)
    return st.st_uid

# Parent of cache_root (e.g. <node_home>/toolchains) must also be non-writable
# to the job so cache_root itself cannot be renamed/swapped.
parent = os.path.dirname(cache_root)
if parent and parent != cache_root:
    check_one(parent, expect_dir=True)

owner_uid = check_one(cache_root, expect_dir=True)
parts = rel.split(os.sep)
cur = cache_root
for i, part in enumerate(parts):
    cur = os.path.join(cur, part)
    is_last = (i == len(parts) - 1)
    check_one(cur, expect_dir=not is_last, expected_uid=owner_uid)
PY
}

k2_cross_fetch() {
    local url="$1" want="$2" out="$3" got
    case "$want" in
        [0-9a-f][0-9a-f]*) [ "${#want}" = 64 ] || { echo "FATAL: k2_cross_fetch: the pinned sha256 for $url is not 64 hex" >&2; return 1; } ;;
        *) echo "FATAL: k2_cross_fetch: no pinned sha256 for $url" >&2; return 1 ;;
    esac
    rm -f "$out"
    curl -fsSL --retry 3 --retry-delay 5 -o "$out" "$url" || { echo "FATAL: could not download $url" >&2; rm -f "$out"; return 1; }
    got="$(_k2_cross_sha256 "$out")"
    if [ "$got" != "$want" ]; then
        echo "FATAL: $url has sha256 $got, scripts/ci/cross-pins.sh pins $want: not used" >&2
        rm -f "$out"
        return 1
    fi
    echo "  verified $(basename "$out"): sha256 $got (pinned)"
}

k2_cross_toolchain() {
    local host="$1" dir="$2" zsha zurl zdir crate src zbbin cache_root rustc_v zb_key
    local zig_cached_tar zb_cached_crate zb_cached_bin
    case "$host" in
        x86_64) zsha="${K2_CROSS_ZIG_SHA256_X86_64:-}" ;;
        aarch64) zsha="${K2_CROSS_ZIG_SHA256_AARCH64:-}" ;;
        *) echo "FATAL: k2_cross_toolchain: no zig pin for a $host host" >&2; return 1 ;;
    esac
    [ -n "${K2_CROSS_ZIG:-}" ] && [ -n "${K2_CROSS_ZIGBUILD:-}" ] && [ -n "${K2_CROSS_ZIGBUILD_CRATE_SHA256:-}" ] \
        || { echo "FATAL: k2_cross_toolchain: scripts/ci/cross-pins.sh not sourced (no versions or hashes)" >&2; return 1; }
    command -v curl >/dev/null 2>&1 || { echo "FATAL: the aarch64 cross build needs curl" >&2; return 1; }
    command -v xz >/dev/null 2>&1 || { echo "FATAL: the aarch64 cross build needs xz (zig's tarball is .tar.xz)" >&2; return 1; }
    mkdir -p "$dir" || return 1

    # Optional cache root: explicit K2_CROSS_CACHE_DIR / K2_CROSS_DIR, or the
    # node-owned read-only toolchain store beside RUSTUP_HOME
    # (<node_home>/toolchains/k2-cross) — zero extra --env in the compute plan.
    #
    # Security invariants (fail-closed):
    #   1. Archives (zig .tar.xz, cargo-zigbuild .crate) are ALWAYS sha256-
    #      verified against scripts/ci/cross-pins.sh before use.
    #   2. Unpacked zig folders are NEVER reused from cache; zig is always
    #      unpacked fresh into the job's private $dir from the sha256-verified
    #      .tar.xz so every binary and stdlib file is covered by the pin.
    #   3. A prebuilt cargo-zigbuild binary in cache_root is ONLY executed when
    #      _k2_cross_is_readonly_trusted proves the cache dir, its parent, and
    #      the binary are read-only to jobs (different owner UID, mode & 022 ==
    #      0, no symlinks, !W_OK). Jobs never write executables to cache_root.
    cache_root="${K2_CROSS_CACHE_DIR:-${K2_CROSS_DIR:-}}"
    if [ -z "$cache_root" ] && [ -n "${RUSTUP_HOME:-}" ]; then
        local rhome="${RUSTUP_HOME%/}"
        cache_root="${rhome%/rustup}/k2-cross"
    fi
    rustc_v="$(rustc -V 2>/dev/null | awk '{print $2}' | tr -cd 'A-Za-z0-9._-')"
    [ -n "$rustc_v" ] || rustc_v="unknown"
    zb_key="cargo-zigbuild-${K2_CROSS_ZIGBUILD}-${K2_CROSS_ZIGBUILD_CRATE_SHA256:0:16}-${host}-${rustc_v}"

    # ── zig: pinned release tarball (never reuse unpacked zig folder from cache) ──
    zurl="https://ziglang.org/download/$K2_CROSS_ZIG/zig-$host-linux-$K2_CROSS_ZIG.tar.xz"
    zdir=""
    zig_cached_tar="${cache_root:+$cache_root/zig-$host-linux-$K2_CROSS_ZIG.tar.xz}"
    if [ -n "$cache_root" ] && [ -f "$zig_cached_tar" ] && [ "$(_k2_cross_sha256 "$zig_cached_tar")" = "$zsha" ]; then
        echo "  reused cached zig tarball (sha256 $zsha verified); unpacking into private job dir..."
        tar -xJf "$zig_cached_tar" -C "$dir" || { echo "FATAL: could not unpack cached zig" >&2; return 1; }
        zdir="$dir/zig-$host-linux-$K2_CROSS_ZIG"
    fi

    # ── cargo-zigbuild: reuse prebuilt binary ONLY from a proven read-only store ──
    zbbin=""
    zb_cached_crate="${cache_root:+$cache_root/cargo-zigbuild-$K2_CROSS_ZIGBUILD.crate}"
    zb_cached_bin="${cache_root:+$cache_root/$zb_key/bin}"
    if [ -n "$cache_root" ] && [ -f "$zb_cached_crate" ] \
        && [ "$(_k2_cross_sha256 "$zb_cached_crate")" = "$K2_CROSS_ZIGBUILD_CRATE_SHA256" ] \
        && [ -x "$zb_cached_bin/cargo-zigbuild" ]; then
        if _k2_cross_is_readonly_trusted "$cache_root" "$zb_cached_bin/cargo-zigbuild"; then
            if [ "$("$zb_cached_bin/cargo-zigbuild" --version 2>/dev/null | awk '{print $2}')" = "$K2_CROSS_ZIGBUILD" ]; then
                zbbin="$zb_cached_bin"
                echo "  reused read-only node-owned cargo-zigbuild $K2_CROSS_ZIGBUILD ($zb_key; crate sha256 + owner/mode verified)"
            fi
        else
            echo "  ignoring cached cargo-zigbuild ($zb_cached_bin): cache is not read-only to jobs (owner/mode check failed); building from pinned crate"
        fi
    fi

    # When both zig and cargo-zigbuild miss cache, overlap zig fetch+unpack with
    # cargo-zigbuild fetch+build to shave cold-miss wall time.
    local zpid="" zrc=0
    if [ -z "$zdir" ]; then
        zdir="$dir/zig-$host-linux-$K2_CROSS_ZIG"
        (
            k2_cross_fetch "$zurl" "$zsha" "$dir/zig.tar.xz" || exit 1
            tar -xJf "$dir/zig.tar.xz" -C "$dir" || { echo "FATAL: could not unpack zig" >&2; exit 1; }
            if [ -n "$cache_root" ] && [ -d "$cache_root" ] && [ -w "$cache_root" ]; then
                cp "$dir/zig.tar.xz" "$zig_cached_tar.tmp.$$" 2>/dev/null \
                    && mv -f "$zig_cached_tar.tmp.$$" "$zig_cached_tar" 2>/dev/null || rm -f "$zig_cached_tar.tmp.$$"
            fi
        ) &
        zpid=$!
    fi

    if [ -z "$zbbin" ]; then
        crate="$dir/cargo-zigbuild-$K2_CROSS_ZIGBUILD.crate"
        if [ -n "$cache_root" ] && [ -f "$zb_cached_crate" ] \
            && [ "$(_k2_cross_sha256 "$zb_cached_crate")" = "$K2_CROSS_ZIGBUILD_CRATE_SHA256" ]; then
            cp "$zb_cached_crate" "$crate" || return 1
            echo "  reused cached $(basename "$crate"): sha256 $K2_CROSS_ZIGBUILD_CRATE_SHA256 (pinned)"
        else
            k2_cross_fetch "https://static.crates.io/crates/cargo-zigbuild/cargo-zigbuild-$K2_CROSS_ZIGBUILD.crate" \
                "$K2_CROSS_ZIGBUILD_CRATE_SHA256" "$crate" || {
                [ -n "$zpid" ] && { kill "$zpid" 2>/dev/null || true; wait "$zpid" 2>/dev/null || true; }
                return 1
            }
        fi
        tar -xzf "$crate" -C "$dir" || {
            [ -n "$zpid" ] && { kill "$zpid" 2>/dev/null || true; wait "$zpid" 2>/dev/null || true; }
            echo "FATAL: could not unpack the cargo-zigbuild crate" >&2; return 1
        }
        src="$dir/cargo-zigbuild-$K2_CROSS_ZIGBUILD"
        if [ ! -f "$src/Cargo.lock" ]; then
            [ -n "$zpid" ] && { kill "$zpid" 2>/dev/null || true; wait "$zpid" 2>/dev/null || true; }
            echo "FATAL: the cargo-zigbuild crate has no Cargo.lock (--locked needs it)" >&2; return 1
        fi
        echo "  building cargo-zigbuild $K2_CROSS_ZIGBUILD from its pinned source (--locked)..."
        if ! env -u RUSTFLAGS CARGO_TARGET_DIR="$dir/zb-target" \
            cargo install --path "$src" --locked --root "$dir/zb" --quiet; then
            [ -n "$zpid" ] && { kill "$zpid" 2>/dev/null || true; wait "$zpid" 2>/dev/null || true; }
            echo "FATAL: building cargo-zigbuild from source failed" >&2; return 1
        fi
        zbbin="$dir/zb/bin"
        if [ "$("$zbbin/cargo-zigbuild" --version | awk '{print $2}')" != "$K2_CROSS_ZIGBUILD" ]; then
            [ -n "$zpid" ] && { kill "$zpid" 2>/dev/null || true; wait "$zpid" 2>/dev/null || true; }
            echo "FATAL: the built cargo-zigbuild doesn't say $K2_CROSS_ZIGBUILD" >&2; return 1
        fi
        # Only ever cache the sha256-pinned source archive (verified against
        # cross-pins.sh on every read); jobs never write executables to cache.
        if [ -n "$cache_root" ] && [ -d "$cache_root" ] && [ -w "$cache_root" ]; then
            cp "$crate" "$zb_cached_crate.tmp.$$" 2>/dev/null \
                && mv -f "$zb_cached_crate.tmp.$$" "$zb_cached_crate" 2>/dev/null || rm -f "$zb_cached_crate.tmp.$$"
        fi
    fi

    if [ -n "$zpid" ]; then
        wait "$zpid" || zrc=$?
        [ "$zrc" = 0 ] || return "$zrc"
    fi
    [ -x "$zdir/zig" ] || { echo "FATAL: no zig in $zdir" >&2; return 1; }
    [ "$("$zdir/zig" version)" = "$K2_CROSS_ZIG" ] || { echo "FATAL: the pinned tarball's zig says $("$zdir/zig" version), not $K2_CROSS_ZIG" >&2; return 1; }

    export PATH="$zdir:$zbbin:$PATH"
    K2_CROSS_ZIG_TARBALL_SHA256="$zsha"
    export K2_CROSS_ZIG_TARBALL_SHA256 K2_CROSS_ZIGBUILD_CRATE_SHA256
}
