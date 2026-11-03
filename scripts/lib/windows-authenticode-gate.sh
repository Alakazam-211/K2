#!/usr/bin/env bash
# windows-authenticode-gate.sh — the release Mac's check of a signed Windows installer
# (prd-windows-authenticode-and-omarchy-listing-v1 §4.6). Sourced by
# scripts/windows-nsis-build.sh; the tests source it too. bash 3.2-safe. Sets no shell
# options.
#
#   k2_ac_publisher                       print the publisher (scripts/k2sign/policy)
#   k2_ac_gate <setup.exe> <roots.pem>    check the installer and every PE inside it
#
# Each must be signed, its signature whole, by exactly the policy's publisher, with a
# timestamp, chained to <roots.pem>. Any other result prints why, naming the file, and
# returns 1, and the installer never reaches a release. Reads the file through
# scripts/k2sign/authenticode.py, the same reader the signer uses.
#
# This is an alarm, not a control: it runs as the release user, who could change it.
# The control is the signer's own check of each file it signs.
#
# Needs 7zz on PATH (brew install sevenzip) to read inside the installer. Missing is a
# failure, not a skip.

_K2_AC_GATE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_K2_AC_POLICY="$_K2_AC_GATE_DIR/../k2sign/policy"
_K2_AC_READER="$_K2_AC_GATE_DIR/../k2sign/authenticode.py"

# The one line in scripts/k2sign/policy that names the publisher.
k2_ac_publisher() {
    local v
    v="$(sed -n 's/^[[:space:]]*ac\.subject_o[[:space:]]*=[[:space:]]*\(.*[^[:space:]]\)[[:space:]]*$/\1/p' "${K2_AC_POLICY_FILE:-$_K2_AC_POLICY}")"
    [ -n "$v" ] || { echo "no ac.subject_o in scripts/k2sign/policy" >&2; return 1; }
    printf '%s\n' "$v"
}

# One file's problem, or nothing. Exit 0 means it holds.
_k2_ac_check_one() { # <file> <label> <publisher> <roots>
    python3 -I - "$_K2_AC_READER" "$1" "$2" "$3" "$4" <<'PY'
import json, subprocess, sys
reader, path, label, publisher, roots = sys.argv[1:6]
p = subprocess.run([sys.executable, "-I", reader, "facts", path, "--roots", roots], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
if p.returncode == 3:
    sys.exit("%s is not a Windows executable" % label)
if p.returncode != 0:
    sys.exit("%s: could not read its signature (%s)" % (label, p.stderr.decode(errors="replace").strip()))
f = json.loads(p.stdout)
if not f["signed"]:
    sys.exit("%s is not Authenticode-signed" % label)
if f["problems"]:
    sys.exit("%s: %s" % (label, f["problems"][0]))
if f["subject_o"] != publisher:
    sys.exit("%s is signed by O=%s, expected O=%s" % (label, f["subject_o"], publisher))
if not f["timestamp"]:
    sys.exit("%s has no timestamp countersignature" % label)
PY
}

k2_ac_gate() {
    local setup="$1" roots="$2" publisher name work list f rel n=0 bad=0
    publisher="$(k2_ac_publisher)" || return 1
    name="$(basename "$setup")"
    if ! _k2_ac_check_one "$setup" "$name" "$publisher" "$roots"; then
        return 1
    fi
    if ! command -v 7zz >/dev/null; then
        echo "7zz is not installed (brew install sevenzip): can't check the files inside $name" >&2
        return 1
    fi
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-ac-gate.XXXXXX")" || return 1
    if ! 7zz x -y -bso0 -bsp0 -o"$work" "$setup" >/dev/null 2>"$work.err"; then
        echo "7zz could not read $name: $(tail -1 "$work.err")" >&2
        rm -rf "$work" "$work.err"
        return 1
    fi
    rm -f "$work.err"
    list="$work.list"
    find "$work" -type f \( -iname '*.exe' -o -iname '*.dll' \) | LC_ALL=C sort > "$list"
    while IFS= read -r f; do
        rel="${f#"$work"/}"
        n=$((n + 1))
        if ! _k2_ac_check_one "$f" "$rel inside the installer" "$publisher" "$roots"; then
            bad=$((bad + 1))
        fi
    done < "$list"
    rm -rf "$work" "$list"
    if [ "$bad" -ne 0 ]; then
        return 1
    fi
    # An installer with no programs in it means 7zz read something else.
    if [ "$n" -lt "${K2_AC_GATE_MIN_FILES:-3}" ]; then
        echo "only $n programs found inside $name: expected at least ${K2_AC_GATE_MIN_FILES:-3} (k2.exe, k2-daemon.exe, frpc.exe)" >&2
        return 1
    fi
    echo "  $name and the $n programs inside it are signed by O=$publisher, timestamped, chained."
}
