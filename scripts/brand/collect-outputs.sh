#!/usr/bin/env bash
# What a brand's k5 binary prints, one file per command line, for the
# output judges (scripts/brand/output-judges.py).
#
#   bash scripts/brand/collect-outputs.sh <k5-cli binary> <brand folder> <out folder>
#
# Runs the binary under the brand's command name (a link named after it,
# so argv[0] is real) over every help and study form it answers: the
# forms of crates/k5-cli/src/help_native.txt and src/help_captured.txt,
# `study <topic>` for every cli/text/study page, and the bare command,
# --help, help, study, --schema and --version. Each form's stdout and
# stderr go to <out>/<form>.out and .err (the words joined by `+`).
#
# A scratch machine: a scratch HOME and, in it, the brand's own home
# folder (its [machine] home, else the default brand's: the folder the
# binary was built to read) with an owner token and a port on disk, a stub
# daemon on that port that answers every request with 200 and `{}`, stdin
# closed, and a PATH of one folder: the brand's link
# and the tools the binary's prelude check looks for before it prints a
# page (cat, dirname and sed: crates/k5-cli/src/offline.rs `need`), and
# nothing else, so no python3 and no bash. Without those tools every page
# would go to the shell. A form the binary hands to the shell CLI then
# stops with its no-Python line (exit 69) and runs nothing, or, in a build
# with no shell CLI (the brand file's cli.no_bash), with its refusal
# (exit 70) before that: either way its output is
# not the binary's, so it is left out of the corpus and listed in
# <out>/../fell-through.txt (a partner build comes only from a tag where
# none falls through: scripts/brand/ceiling-zero-gate.sh).
#
# Every form must print. The only forms allowed to fall through are the
# rows of scripts/brand/collect-outputs-unprinted.txt, each named with its
# reason; the binary must answer exactly the forms less those rows. Any
# other form that falls through, or a row whose form prints or is no
# longer a form, fails the run (exit 1). A token planted outside the
# brand's home makes most pages fall through, so it fails here.
#
# Runs the CLI: on K2 Compute only, never on a developer's machine.
set -euo pipefail

[ $# = 3 ] || { echo "usage: collect-outputs.sh <k5-cli binary> <brand folder> <out folder>" >&2; exit 2; }
BIN="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
BRAND="$2"
OUT="$3"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ -x "$BIN" ] || { echo "collect-outputs: no binary at $BIN" >&2; exit 2; }
TIMEOUT="$(command -v timeout)" || { echo "collect-outputs: needs timeout (GNU coreutils)" >&2; exit 2; }

# The brand's command and its home folder, by the brand lint's reader. The
# home is the brand's [machine] home, else the default brand's (brand/k2),
# as the build reads it (crates/k2-brand).
values="$(python3 -B - "$ROOT/scripts/brand" "$BRAND" "$ROOT/brand/k2" <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
import lint
doc = lint.read_doc(sys.argv[2])
has_home, home = lint.field_value(doc, "machine.home")
if not has_home:
    home = lint.field_value(lint.read_doc(sys.argv[3]), "machine.home")[1]
bad = lint.shape_problem("home", home, False) if isinstance(home, str) else "a string"
if bad:
    sys.exit(f"collect-outputs: the brand's machine.home {home!r} is not {bad}")
print(doc["cli"]["name"])
print(home)
PY
)"
name="$(printf '%s\n' "$values" | sed -n 1p)"
khome="$(printf '%s\n' "$values" | sed -n 2p)"
[[ "$name" =~ ^[a-z][a-z0-9]{1,11}$ ]] || { echo "collect-outputs: the brand's command $name is not a command name" >&2; exit 2; }
[[ "$khome" =~ ^\.[a-z][a-z0-9-]*$ ]] || { echo "collect-outputs: the brand's home $khome is not a home folder's name" >&2; exit 2; }
UNPRINTED="$ROOT/scripts/brand/collect-outputs-unprinted.txt"
[ -f "$UNPRINTED" ] || { echo "collect-outputs: no $UNPRINTED" >&2; exit 2; }

S="$(mktemp -d)"
stub_pid=""
cleanup() { [ -n "$stub_pid" ] && kill "$stub_pid" 2>/dev/null; rm -rf "$S"; }
trap cleanup EXIT
# Where the token and the port go: the brand's own home, in the scratch HOME.
token_dir="$S/home/$khome"
mkdir -p "$token_dir" "$S/proj/.k2" "$S/tmp" "$S/bin" "$OUT"
ln -s "$BIN" "$S/bin/$name"

# The tools the binary's prelude check needs on PATH (offline.rs `need`).
PRELUDE_TOOLS="cat dirname sed"
for tool in $PRELUDE_TOOLS; do
    at="$(command -v "$tool" || true)"
    case "$at" in
        /*) ln -s "$at" "$S/bin/$tool" ;;
        *) echo "collect-outputs: needs $tool on this machine's PATH (the binary's prelude check looks for it); found none" >&2; exit 2 ;;
    esac
done
# Only the link and those tools: no python3 and no bash, so a form the
# binary hands to the shell shows as exit 69 (70 in a no-bash build).
for f in "$S/bin"/*; do
    case " $name $PRELUDE_TOOLS " in
        *" $(basename "$f") "*) ;;
        *) echo "collect-outputs: $f should not be on the corpus PATH" >&2; exit 2 ;;
    esac
done

# The stub daemon: 200 and `{}` for every request; it writes its port.
python3 - "$S/port" <<'PY' &
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        body = b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = answer
    def log_message(self, *a):
        pass
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(sys.argv[1] + ".tmp", "w") as f:
    f.write(str(s.server_address[1]))
import os
os.rename(sys.argv[1] + ".tmp", sys.argv[1])
s.serve_forever()
PY
stub_pid=$!
for _ in $(seq 1 100); do [ -s "$S/port" ] && break; sleep 0.1; done
[ -s "$S/port" ] || { echo "collect-outputs: the stub daemon did not start" >&2; exit 1; }
# The token and the port go in the brand's own home: in any other folder
# the binary finds neither and hands its pages to the shell.
printf 'owner-tok-7171\n' > "$token_dir/heartbeat.token"
printf '%s\n' "$(cat "$S/port")" > "$token_dir/heartbeat.port"
echo "collect-outputs: the token and the port are in ~/${token_dir#"$S/home/"} (the brand's home: ~/$khome)"

# The forms, one per line, words separated by single spaces.
forms="$S/forms"
{
    printf '%s\n' "" "--help" "help" "study" "--schema" "--version"
    grep -v '^#' "$ROOT/crates/k5-cli/src/help_native.txt" | grep -v '^$' | cut -d'|' -f1
    grep -E '^[FCMZ]	' "$ROOT/crates/k5-cli/src/help_captured.txt" | cut -f2
    for f in "$ROOT"/cli/text/study/*.txt; do
        t="$(basename "$f" .txt)"
        case "$t" in _*) ;; *) printf 'study %s\n' "$t" ;; esac
    done
} | awk '!seen[$0]++' > "$forms"

fell="$(dirname "$OUT")/fell-through.txt"
: > "$fell"
n=0
while IFS= read -r form; do
    file="$(printf '%s' "${form:-_bare}" | tr ' /' '+_' | tr -c 'A-Za-z0-9._+=-' '_')"
    read -r -a words <<< "$form"
    rc=0
    (cd "$S/proj" && env -i PATH="$S/bin" HOME="$S/home" TMPDIR="$S/tmp" LANG=C.UTF-8 \
        "$TIMEOUT" 20 "$S/bin/$name" ${words[@]+"${words[@]}"} \
        < /dev/null > "$OUT/$file.out" 2> "$OUT/$file.err") || rc=$?
    if [ "$rc" = 69 ] || [ "$rc" = 70 ]; then
        printf '%s\n' "$form" >> "$fell"
        rm -f "$OUT/$file.out" "$OUT/$file.err"
    elif [ "$rc" = 124 ] || [ "$rc" = 137 ]; then
        echo "collect-outputs: $name $form ran past 20 s" >&2
        exit 1
    fi
    n=$((n + 1))
done < "$forms"
kept="$(find "$OUT" -name '*.out' | wc -l | tr -d ' ')"
echo "collect-outputs: $n forms, $kept printed by the binary, $(wc -l < "$fell" | tr -d ' ') fell through (listed in $fell)"

# The named exceptions: <form><TAB><reason>, one row each.
allowed="$S/unprinted"
: > "$allowed"
bad=0
while IFS=$'\t' read -r form reason; do
    case "$form" in '#'*|'') continue ;; esac
    if [ -z "${reason//[[:space:]]/}" ]; then
        echo "collect-outputs: $UNPRINTED: '$form' has no reason (<form><TAB><reason>)" >&2
        bad=1
    elif ! grep -qxF -- "$form" "$forms"; then
        echo "collect-outputs: $UNPRINTED: '$form' is not a form any more; take its row out" >&2
        bad=1
    elif grep -qxF -- "$form" "$allowed"; then
        echo "collect-outputs: $UNPRINTED: '$form' is named twice" >&2
        bad=1
    fi
    printf '%s\n' "$form" >> "$allowed"
done < "$UNPRINTED"
n_allowed="$(sort -u "$allowed" | grep -c . || true)"
expected=$((n - n_allowed))
echo "collect-outputs: the binary answered $kept of $n forms itself; expected $expected ($n forms less $n_allowed named in $(basename "$UNPRINTED"))"
unnamed=0
while IFS= read -r form; do
    grep -qxF -- "$form" "$allowed" && continue
    unnamed=$((unnamed + 1))
    [ "$unnamed" -gt 20 ] || echo "collect-outputs: '$name $form' fell through to the shell and is not named in $UNPRINTED" >&2
done < "$fell"
if [ "$unnamed" -gt 0 ]; then
    [ "$unnamed" -le 20 ] || echo "collect-outputs: and $((unnamed - 20)) more forms like those (all in $fell)" >&2
    bad=1
fi
while IFS= read -r form; do
    grep -qxF -- "$form" "$fell" || { echo "collect-outputs: '$name $form' printed, but $UNPRINTED still names it; take its row out" >&2; bad=1; }
done < <(sort -u "$allowed")
if [ "$kept" != "$expected" ]; then
    echo "collect-outputs: FAILED: the binary answered $kept forms, not the $expected expected" >&2
    bad=1
fi
[ "$bad" = 0 ] || exit 1
