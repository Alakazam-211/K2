#!/usr/bin/env bash
# The readers of a daemon-latest.json in shell take the manifest's own
# version and artifacts, never those of the successor note at its end (K2's
# feed carries one; it has a "version" and "platforms" of its own), whatever
# the order of the keys and the line breaks.
#
# The readers: scripts/install-daemon.sh, scripts/provision-k2-server.sh and
# cli/src/daemon-install.sh (`k2 daemon install`). Each carries the same
# function; this test holds them equal and runs each in sh, bash and dash
# (where it exists) with every awk on this machine. Then the installer and
# `k2 daemon install` dry-run against the fixture. The k5 command's reader
# gets the same fixture in its own unit tests
# (crates/k5-cli/src/families/daemon/install.rs).
#
# Hermetic: a temp HOME, file:// manifests, dry runs only. Loud.
# Run with: bash tests/packaging/daemon-feed-version.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
FEED="$SCRIPT_DIR/fixtures/daemon-latest-successor.json"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got $(printf %q "$2"), want $(printf %q "$3"))"; fi; }

WORK="$(mktemp -d -t k2-feed-version-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

echo "== one function, three copies =="
# body <file> <function>: the function, under one name.
body() { sed -n "/^$2() {/,/^}/p" "$ROOT/$1" | sed "1s/^$2()/manifest_string()/"; }
body scripts/install-daemon.sh manifest_string >"$WORK/install-daemon.sh"
body scripts/provision-k2-server.sh manifest_string >"$WORK/provision-k2-server.sh"
body cli/src/daemon-install.sh _daemon_manifest_string >"$WORK/k2-daemon-install.sh"
[ -s "$WORK/install-daemon.sh" ] && ok "install-daemon.sh carries it" || bad "install-daemon.sh has no manifest_string"
for c in provision-k2-server k2-daemon-install; do
    cmp -s "$WORK/install-daemon.sh" "$WORK/$c.sh" && ok "$c: the same function" || bad "$c: not install-daemon.sh's function"
done

echo "== the cases =="
cat >"$WORK/cases.py" <<'EOP'
import json, os, sys
feed = open(sys.argv[1], encoding="utf-8").read()
out = sys.argv[2]
d = json.loads(feed)
note_first = {"successor": d["successor"]}
note_first.update(d)
cases = [
    ("the feed, many lines", "0.46.21", feed),
    ("the feed, one line", "0.46.21", feed.replace("\n", " ")),
    ("the feed, no spaces", "0.46.21", json.dumps(d, separators=(",", ":"))),
    ("the note first, many lines", "0.46.21", json.dumps(note_first, indent=2)),
    ("the note first, one line", "0.46.21", json.dumps(note_first)),
    ("CRLF", "0.46.21", feed.replace("\n", "\r\n")),
    ("a version named in a text", "1.2.3",
     '{"notes":"say \\"version\\": \\"9.9.9\\" }{","artifacts":{"version":"8.8.8"},"version" : "1.2.3"}'),
    ("a value that is the word", "1.2.3", '{"x":"version","y":["version","7.7.7"],"version":"1.2.3"}'),
    ("none at the top level", "", '{"successor":{"version":"2.0.0"}}'),
    ("not a string", "", '{"version":5,"successor":{"version":"2.0.0"}}'),
    ("an empty file", "", ""),
]
for i, (name, want, text) in enumerate(cases):
    base = os.path.join(out, "%02d" % i)
    open(base + ".json", "w", encoding="utf-8", newline="").write(text)
    open(base + ".want", "w").write(want)
    open(base + ".name", "w").write(name)
    open(base + ".full", "w").write("1" if "successor" in text and want == "0.46.21" else "")
EOP
mkdir "$WORK/cases"
python3 -I "$WORK/cases.py" "$FEED" "$WORK/cases"

# one <function file> <json file> <name> [<member>]: what it prints.
cat >"$WORK/one.sh" <<'EOS'
f="$1"; j="$2"; shift 2
. "$f"
manifest_string "$(cat "$j")" "$@"
EOS
AWKS="$(command -v awk)"
for a in gawk mawk original-awk; do if command -v "$a" >/dev/null 2>&1; then AWKS="$AWKS $(command -v "$a")"; fi; done
if command -v busybox >/dev/null 2>&1; then
    printf '#!/bin/sh\nexec busybox awk "$@"\n' >"$WORK/busybox-awk"
    chmod +x "$WORK/busybox-awk"
    AWKS="$AWKS $WORK/busybox-awk"
fi
for fn in install-daemon provision-k2-server k2-daemon-install; do
    for shell in sh bash dash; do
        command -v "$shell" >/dev/null 2>&1 || continue
        for awk in $AWKS; do
            rm -rf "$WORK/path"
            mkdir "$WORK/path"
            ln -s "$awk" "$WORK/path/awk"
            wrong=""
            for j in "$WORK"/cases/*.json; do
                b="${j%.json}"
                got="$(PATH="$WORK/path:$PATH" "$shell" "$WORK/one.sh" "$WORK/$fn.sh" "$j" version 2>&1)" || got="(exit $?)"
                [ "$got" = "$(cat "$b.want")" ] || wrong="$wrong; $(cat "$b.name"): got '$got'"
                [ -n "$(cat "$b.full")" ] || continue
                while read -r platform field want; do
                    got="$(PATH="$WORK/path:$PATH" "$shell" "$WORK/one.sh" "$WORK/$fn.sh" "$j" "$platform" "$field" 2>&1)" || got="(exit $?)"
                    [ "$got" = "$want" ] || wrong="$wrong; $(cat "$b.name"), $platform $field: got '$got'"
                done <<'EOF2'
linux-x86_64 url https://feed.example.invalid/v0.46.21/k2-daemon-linux-x86_64
linux-x86_64 sig2 https://feed.example.invalid/v0.46.21/k2-daemon-linux-x86_64.sig2
linux-x86_64 sha256 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
linux-aarch64 sha256 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
darwin-aarch64 url
windows-x86_64 url
EOF2
            done
            [ -z "$wrong" ] && ok "$fn, $shell, $(basename "$awk"): all cases" || bad "$fn, $shell, $(basename "$awk")$wrong"
        done
    done
done

echo "== dry runs from the feed =="
mkdir -p "$WORK/home/.k2" "$WORK/stubs"
printf '#!/bin/sh\ncase "${1:-}" in -s) echo Linux ;; -m) echo x86_64 ;; *) echo Linux ;; esac\n' >"$WORK/stubs/uname"
printf '#!/bin/sh\necho "stub curl: refusing $*" >&2\nexit 22\n' >"$WORK/stubs/curl"
chmod +x "$WORK/stubs/uname" "$WORK/stubs/curl"
for name in 00 01 03; do
    cp "$WORK/cases/$name.json" "$WORK/daemon-latest.json"
    what="$(cat "$WORK/cases/$name.name")"
    for label in install-daemon.sh "k2 daemon install"; do
        if [ "$label" = install-daemon.sh ]; then
            set -- sh "$ROOT/scripts/install-daemon.sh"
        else
            set -- bash "$ROOT/cli/k2" daemon install
        fi
        rc=0
        out="$(env -i HOME="$WORK/home" PATH="$WORK/stubs:$PATH" TMPDIR="$WORK" "$@" \
            --dry-run --no-service --manifest-url "file://$WORK/daemon-latest.json" 2>&1)" || rc=$?
        eq "$label, $what: exit 0" "$rc" 0
        case "$out" in
            *0.46.21*) ok "$label, $what: 0.46.21" ;;
            *) bad "$label, $what: no 0.46.21"; printf '%s\n' "$out" | sed 's/^/      | /' >&2 ;;
        esac
        case "$out" in
            *next.example.invalid* | *0.47.5* | *eeeeeeee*) bad "$label, $what: reads the note"; printf '%s\n' "$out" | sed 's/^/      | /' >&2 ;;
            *) ok "$label, $what: nothing from the note" ;;
        esac
    done
done

echo
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
