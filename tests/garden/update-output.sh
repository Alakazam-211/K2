#!/usr/bin/env bash
# Tests for scripts/brand/check-update-output.sh with stand-in binaries
# for brand/xy (feed host updates.example.invalid):
# - one that names the feed's host in each error line passes;
# - the bite: one that says "couldn't reach GitHub" fails, naming GitHub;
# - the bite for no curl: one that answers the other forms but, with no
#   curl on PATH, does what a hand-off to brand k5's shell CLI would (asks
#   GitHub) fails;
# - one that hands every form to a shell CLI (exit 70) fails;
# - the bite for help: one whose usage says "the newest K2 release on
#   GitHub" (the shell's and the captured page) fails;
# - an ours brand is refused (exit 2).
# Runs stand-in programs only: no CLI build, no cargo. Needs GNU timeout.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$HERE/scripts/brand/check-update-output.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }

# fake <file> <what it calls the host> [<what it calls it with no curl>
# [<its usage's line about the newest release>]]: a stand-in update family.
fake() {
    cat > "$1" <<EOF
#!/bin/sh
case " \$* " in *" -h "*|*" --help "*)
    echo "Usage: \$(basename "\$0") update [--app|--cli [--check]|--list]"
    echo "${4:-Show this CLI's version and the newest Globex Desk release on Globex Desk's update feed ($2).}"
    exit 0 ;;
esac
if ! command -v curl > /dev/null 2>&1; then
    echo "Error: couldn't ask ${3:-$2}: curl isn't on PATH" >&2
    exit 1
fi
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
case "$out" in *"ok: 9 forms (4 of them help), each naming updates.example.invalid, none naming GitHub"*) ;; *) die "no ok line: $out" ;; esac
pass=$((pass + 1))

fake "$T/github" GitHub
rc=0
out="$(bash "$CHECK" "$T/github" "$HERE/brand/xy" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "the GitHub stand-in exited $rc, not 1: $out"
case "$out" in *"update names GitHub"*) ;; *) die "the GitHub stand-in's failure does not say it names GitHub: $out" ;; esac
pass=$((pass + 1))

fake "$T/nocurl-github" updates.example.invalid GitHub
rc=0
out="$(bash "$CHECK" "$T/nocurl-github" "$HERE/brand/xy" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "the no-curl GitHub stand-in exited $rc, not 1: $out"
case "$out" in *"update names GitHub"*) ;; *) die "the no-curl GitHub stand-in's failure does not say it names GitHub: $out" ;; esac
case "$out" in *"update --list names GitHub"*) ;; *) die "the no-curl list form is not caught: $out" ;; esac
case "$out" in *"check-update-output: app (exit 1): Error: couldn't reach updates.example.invalid"*) ;; *) die "the forms with curl should pass: $out" ;; esac
pass=$((pass + 1))

fake "$T/help-github" updates.example.invalid updates.example.invalid "Show this CLI's version and the newest K2 release on GitHub,"
rc=0
out="$(bash "$CHECK" "$T/help-github" "$HERE/brand/xy" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "the GitHub usage stand-in exited $rc, not 1: $out"
case "$out" in *"update --help: not the feed's usage"*) ;; *) die "the GitHub usage is not caught: $out" ;; esac
case "$out" in *"update -h names GitHub or K2"*) ;; *) die "the GitHub usage's words are not named: $out" ;; esac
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
