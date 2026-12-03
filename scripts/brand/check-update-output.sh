#!/usr/bin/env bash
# A brand whose releases are not on GitHub (one that isn't ours, or brand k5
# on dl.k5.dev): its update family names the host it asked (its
# own app feed's), never GitHub.
#
#   bash scripts/brand/check-update-output.sh <binary> <brand folder>
#
# Runs, in a scratch HOME (the brand's own home folder in it, no settings),
# stdin closed, with a PATH of the brand's link and a few tools:
#   update, update --list   a stand-in curl that can't resolve the host
#                           (curl's own line on stderr, exit 6)
#   update (mktemp fails)   a stand-in mktemp that fails
#   update, update --list   no curl on PATH at all: answered here, never
#     (no curl)             handed to a shell CLI (brand k5 carries one,
#                           whose update asks K2's GitHub releases)
# Each form must answer with its own error line, naming the feed's host
# (so the binary answered it: nothing fell through to a shell CLI), and no
# form's output may contain "GitHub". One line per form, then a summary;
# exit 1 on a failure, 2 on a usage error (brand k2 or k5-preview among them:
# their releases are on GitHub, which they ask on purpose).
#
# Runs the binary: on K2 Compute (or CI), with GNU timeout. No cargo.
set -euo pipefail
[ $# = 2 ] || { echo "usage: check-update-output.sh <binary> <brand folder>" >&2; exit 2; }
BIN="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
BRAND="$2"
[ -x "$BIN" ] || { echo "check-update-output: $1 is not a program" >&2; exit 2; }
[ -f "$BRAND/brand.toml" ] || { echo "check-update-output: no $BRAND/brand.toml" >&2; exit 2; }
TIMEOUT="$(command -v timeout)" || { echo "check-update-output: needs timeout (GNU coreutils)" >&2; exit 2; }

values="$(python3 -I - "$BRAND/brand.toml" <<'PY'
import sys, tomllib, urllib.parse
with open(sys.argv[1], "rb") as f:
    doc = tomllib.load(f)
if doc.get("id") in ("k2", "k5-preview"):
    sys.exit("check-update-output: the brand's releases are on GitHub, which it asks on purpose (brand k5 has its own feed on dl.k5.dev and is checked)")
feed = doc.get("package", {}).get("update_feed", "")
host = urllib.parse.urlsplit(feed).hostname or ""
if not host:
    sys.exit("check-update-output: the brand has no app feed ([package] update_feed)")
print(doc["cli"]["name"])
print(doc.get("machine", {}).get("home", ".k2"))
print(host)
PY
)" || exit 2
name="$(printf '%s\n' "$values" | sed -n 1p)"
khome="$(printf '%s\n' "$values" | sed -n 2p)"
host="$(printf '%s\n' "$values" | sed -n 3p)"

S="$(mktemp -d)"
trap 'rm -rf "$S"' EXIT
mkdir -p "$S/home/$khome" "$S/tmp" "$S/bin" "$S/bin-nomktemp" "$S/bin-nocurl"
for b in "$S/bin" "$S/bin-nomktemp"; do
    ln -s "$BIN" "$b/$name"
    for tool in cat dirname sed python3; do
        at="$(command -v "$tool")" || { echo "check-update-output: needs $tool on PATH" >&2; exit 2; }
        ln -s "$at" "$b/$tool"
    done
    printf '#!/bin/sh\necho "curl: (6) Could not resolve host: %s" >&2\nexit 6\n' "$host" > "$b/curl"
    chmod +x "$b/curl"
done
ln -s "$(command -v mktemp)" "$S/bin/mktemp"
printf '#!/bin/sh\necho "mktemp: failed to create directory via template" >&2\nexit 1\n' > "$S/bin-nomktemp/mktemp"
chmod +x "$S/bin-nomktemp/mktemp"
# No curl: the brand's link, mktemp and the same few tools, and a bash so a
# hand-off to the shell CLI would run (and be caught naming GitHub).
ln -s "$BIN" "$S/bin-nocurl/$name"
for tool in cat dirname sed python3 mktemp bash; do
    at="$(command -v "$tool")" || { echo "check-update-output: needs $tool on PATH" >&2; exit 2; }
    ln -s "$at" "$S/bin-nocurl/$tool"
done

fail=0
# run <label> <path folder> <want on stderr> <words...>
run() {
    local label="$1" path="$2" want="$3" rc=0
    shift 3
    (cd "$S/tmp" && env -i PATH="$path" HOME="$S/home" TMPDIR="$S/tmp" LANG=C.UTF-8 \
        "$TIMEOUT" 20 "$path/$name" "$@" < /dev/null > "$S/$label.out" 2> "$S/$label.err") || rc=$?
    if [ "$rc" = 69 ] || [ "$rc" = 70 ]; then
        echo "check-update-output: $name $* fell through to a shell CLI (exit $rc)" >&2
        fail=1
    elif ! grep -qxF "$want" "$S/$label.err"; then
        echo "check-update-output: $name $* did not print \"$want\" (exit $rc):" >&2
        sed 's/^/  /' "$S/$label.out" "$S/$label.err" >&2
        fail=1
    fi
    if grep -q GitHub "$S/$label.out" "$S/$label.err"; then
        echo "check-update-output: $name $* names GitHub:" >&2
        grep -h GitHub "$S/$label.out" "$S/$label.err" | sed 's/^/  /' >&2
        fail=1
    fi
    echo "check-update-output: $label (exit $rc): $(head -n 1 "$S/$label.err")"
}
unreach="Error: couldn't reach $host (curl exit 6: Could not resolve host: $host)"
run app "$S/bin" "$unreach" update
run list "$S/bin" "$unreach" update --list
run mktemp "$S/bin-nomktemp" "Error: couldn't make a temp file to ask $host" update
run nocurl "$S/bin-nocurl" "Error: couldn't ask $host: curl isn't on PATH" update
run nocurl-list "$S/bin-nocurl" "Error: couldn't ask $host: curl isn't on PATH" update --list
# Help: the family's own usage, on stdout, exit 0, naming the feed's host
# (the shell's and the captured page say "the newest K2 release on GitHub").
for words in "update --help" "update -h" "update --app --help" "update --list -h"; do
    label="help-${words// /_}"
    rc=0
    # shellcheck disable=SC2086 # the words split on purpose
    (cd "$S/tmp" && env -i PATH="$S/bin" HOME="$S/home" TMPDIR="$S/tmp" LANG=C.UTF-8 \
        "$TIMEOUT" 20 "$S/bin/$name" $words < /dev/null > "$S/$label.out" 2> "$S/$label.err") || rc=$?
    if [ "$rc" != 0 ] || ! grep -qF "update feed ($host)" "$S/$label.out" \
        || ! head -n 1 "$S/$label.out" | grep -qxF "Usage: $name update [--app|--cli [--check]|--list]"; then
        echo "check-update-output: $name $words: not the feed's usage (exit $rc):" >&2
        sed 's/^/  /' "$S/$label.out" "$S/$label.err" >&2
        fail=1
    fi
    if grep -q -e GitHub -e K2 "$S/$label.out" "$S/$label.err"; then
        echo "check-update-output: $name $words names GitHub or K2:" >&2
        grep -h -e GitHub -e K2 "$S/$label.out" "$S/$label.err" | sed 's/^/  /' >&2
        fail=1
    fi
    echo "check-update-output: $label (exit $rc): $(head -n 1 "$S/$label.out")"
done
if [ "$fail" = 0 ]; then
    echo "check-update-output: ok: 9 forms (4 of them help), each naming $host, none naming GitHub"
else
    echo "check-update-output: FAILED" >&2
fi
exit "$fail"
