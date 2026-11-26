#!/usr/bin/env bash
# Tests for scripts/brand/check-update-output.sh with stand-in binaries
# for brand/xy (feed host updates.example.invalid):
# - one that names the feed's host in each error line passes;
# - the bite: one that says "couldn't reach GitHub" fails, naming GitHub;
# - one that hands every form to a shell CLI (exit 70) fails;
# - an ours brand is refused (exit 2).
# Runs stand-in programs only: no CLI build, no cargo. Needs GNU timeout.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$HERE/scripts/brand/check-update-output.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }

# fake <file> <what it calls the host>: a stand-in update family.
fake() {
    cat > "$1" <<EOF
#!/bin/sh
if ! mktemp -d "\${TMPDIR:-/tmp}/k2-update.XXXXXX" > /dev/null 2>&1; then
    echo "Error: couldn't make a temp file to ask $2" >&2
    exit 1
fi
case "\$*" in *--list*) ;; *) echo "Checking for app updates..." ;; esac
echo "Error: couldn't reach $2 (curl exit 6: Could not resolve host: updates.example.invalid)" >&2
exit 1
EOF
    chmod +x "$1"
}

fake "$T/good" updates.example.invalid
out="$(bash "$CHECK" "$T/good" "$HERE/brand/xy" 2>&1)" || die "the host-naming stand-in failed: $out"
case "$out" in *"ok: 3 forms, each naming updates.example.invalid, none naming GitHub"*) ;; *) die "no ok line: $out" ;; esac
pass=$((pass + 1))

fake "$T/github" GitHub
rc=0
out="$(bash "$CHECK" "$T/github" "$HERE/brand/xy" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "the GitHub stand-in exited $rc, not 1: $out"
case "$out" in *"update names GitHub"*) ;; *) die "the GitHub stand-in's failure does not say it names GitHub: $out" ;; esac
pass=$((pass + 1))

printf '#!/bin/sh\necho "no shell CLI in this build" >&2\nexit 70\n' > "$T/fell"
chmod +x "$T/fell"
rc=0
out="$(bash "$CHECK" "$T/fell" "$HERE/brand/xy" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "the fall-through stand-in exited $rc, not 1: $out"
case "$out" in *"fell through to a shell CLI (exit 70)"*) ;; *) die "no fall-through line: $out" ;; esac
pass=$((pass + 1))

rc=0
out="$(bash "$CHECK" "$T/good" "$HERE/brand/k2" 2>&1)" || rc=$?
[ "$rc" = 2 ] || die "brand/k2 exited $rc, not 2: $out"
pass=$((pass + 1))

echo "update-output tests: $pass passed"
