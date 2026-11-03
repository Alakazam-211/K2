#!/usr/bin/env bash
# windows-authenticode-gate.sh — the release Mac's check of a signed Windows installer
# (prd-windows-authenticode-and-omarchy-listing-v1 §4.6). Sourced by
# scripts/windows-nsis-build.sh and release.sh; the tests source it too. bash 3.2-safe.
# Sets no shell options.
#
#   k2_ac_publisher                                  print the publisher (scripts/k2sign/policy)
#   k2_ac_7zz                                        print the path of the pinned 7-Zip
#   k2_ac_gate <setup.exe> <roots.pem> <status.json> check the installer and all of it
#
# <status.json> is `k2sign status <version>`. What's checked, and the alarm for a
# signature that didn't ship, are in windows-authenticode-gate.py. Any failure prints why,
# naming the file, and returns 1, and the installer never reaches a release.
#
# This is an alarm, not a control: it runs as the release user, who could change it.
# The control is the signer's own check of each file it signs.
#
# 7-Zip comes from ip7z's release, pinned by sha256, into ~/.k2-release-tools. Not from
# PATH: what it extracts decides what gets checked.

_K2_AC_GATE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_K2_AC_POLICY="$_K2_AC_GATE_DIR/../k2sign/policy"
_K2_AC_READER="$_K2_AC_GATE_DIR/../k2sign/authenticode.py"
_K2_AC_7Z_URL="https://github.com/ip7z/7zip/releases/download/26.05/7z2605-mac.tar.xz"
_K2_AC_7Z_TAR_SHA256="12ef6830317743cfd3f0ab1724bde43fcc270d8b6d8564f8c12c2a2b7f993570"

# The one line in scripts/k2sign/policy that names the publisher.
k2_ac_publisher() {
    local v
    v="$(sed -n 's/^[[:space:]]*ac\.subject_o[[:space:]]*=[[:space:]]*\(.*[^[:space:]]\)[[:space:]]*$/\1/p' "${K2_AC_POLICY_FILE:-$_K2_AC_POLICY}")"
    [ -n "$v" ] || { echo "no ac.subject_o in scripts/k2sign/policy" >&2; return 1; }
    printf '%s\n' "$v"
}

_k2_ac_sha256() { /usr/bin/shasum -a 256 "$1" | /usr/bin/awk '{print $1}'; }

# Prints the path. Fetches the pinned release the first time; the tarball stays next
# to the binary and is re-checked on every use, as is the binary against it.
k2_ac_7zz() {
    if [ -n "${K2_AC_7ZZ:-}" ]; then
        printf '%s\n' "$K2_AC_7ZZ"
        return 0
    fi
    local d="$HOME/.k2-release-tools/7z2605" tar work
    tar="$d/7z.tar.xz"
    mkdir -p "$d" || return 1
    if [ ! -s "$tar" ] || [ "$(_k2_ac_sha256 "$tar")" != "$_K2_AC_7Z_TAR_SHA256" ]; then
        /usr/bin/curl -fsSL --proto '=https' --tlsv1.2 -o "$tar" "$_K2_AC_7Z_URL" \
            || { echo "could not download $_K2_AC_7Z_URL" >&2; return 1; }
    fi
    if [ "$(_k2_ac_sha256 "$tar")" != "$_K2_AC_7Z_TAR_SHA256" ]; then
        echo "pin mismatch: 7z.tar.xz is not the pinned $_K2_AC_7Z_TAR_SHA256" >&2
        rm -f "$tar"
        return 1
    fi
    # Always from the checked tarball, so a changed binary can't survive.
    work="$(mktemp -d "$d/x.XXXXXX")" || return 1
    /usr/bin/tar -xJf "$tar" -C "$work" 7zz || { rm -rf "$work"; echo "could not unpack 7zz" >&2; return 1; }
    mv -f "$work/7zz" "$d/7zz" && chmod 0755 "$d/7zz"
    rm -rf "$work"
    printf '%s\n' "$d/7zz"
}

k2_ac_gate() {
    local setup="$1" roots="$2" status="$3" publisher zz work rc=0 name
    [ -s "$status" ] || { echo "no signer status at $status: can't tell what this session signed" >&2; return 1; }
    publisher="$(k2_ac_publisher)" || return 1
    zz="$(k2_ac_7zz)" || return 1
    name="$(basename "$setup")"
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-ac-gate.XXXXXX")" || return 1
    if ! "$zz" x -y -bso0 -bsp0 -o"$work/unpacked" "$setup" >/dev/null 2>"$work/7z.err"; then
        echo "7zz could not read $name: $(tail -1 "$work/7z.err")" >&2
        rm -rf "$work"
        return 1
    fi
    python3 -I "$_K2_AC_GATE_DIR/windows-authenticode-gate.py" "$_K2_AC_READER" "$setup" "$work/unpacked" "$publisher" "$roots" "$status" || rc=$?
    rm -rf "$work"
    return "$rc"
}
