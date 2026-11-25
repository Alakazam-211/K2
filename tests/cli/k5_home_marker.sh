#!/usr/bin/env bash
# The shell CLI's twin of the K5 takeover marker reader (_k5_home_owner in
# cli/src/prelude.sh) gives every answer of the shared table
# (crates/k2-client/src/takeover_marker_table.txt), the table the Rust
# reader's tests run too. Then: the home the CLI reads when ~/.k2 is
# missing beside a ~/.k5, and `k2 daemon start` refusing (exit 77) on a
# home K5 owns, before any service call. No daemon is needed.
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"
TABLE="$PROJECT_ROOT/crates/k2-client/src/takeover_marker_table.txt"
command -v python3 >/dev/null || { echo "FAIL: python3 is needed to read the marker" >&2; exit 1; }

T="$(cd "$(mktemp -d -t k2-k5-marker-XXXXXX)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }
ok() { pass=$((pass + 1)); }

fn="$(sed -n '/^_k5_home_owner()/,/^}/p' "$K2_CLI")"
[ -n "$fn" ] || die "no _k5_home_owner in cli/k2"
[ "$(grep -c '^_k5_home_owner()' "$K2_CLI")" = 1 ] || die "_k5_home_owner is defined more than once"
eval "$fn"

esc() { python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1])[1:-1])' "$1"; }

n=0
while IFS= read -r line; do
    case "$line" in ''|'#'*) continue ;; esac
    name="${line%% | *}"; rest="${line#* | }"
    kind="${rest%% | *}"; rest="${rest#* | }"
    want="${rest##* | }"; body="${rest% | *}"
    n=$((n + 1))
    s="$T/row$n"; mkdir -p "$s/bin" "$s/home"
    me="$s/bin/k2-daemon"; other="$s/bin/k5-daemon"; gone="$s/moved-away/K5.app/k5-daemon"
    printf me > "$me"; printf other > "$other"
    h="$s/home"; folder=""
    case "$kind" in
        k2dir) mkdir -p "$h/.k2"; folder="$h/.k2" ;;
        'k2->k5') mkdir -p "$h/.k5"; ln -s .k5 "$h/.k2"; folder="$h/.k5" ;;
        'k2->data') mkdir -p "$h/data"; ln -s data "$h/.k2"; folder="$h/data" ;;
        k5only) mkdir -p "$h/.k5"; folder="$h/.k5" ;;
        both) mkdir -p "$h/.k2" "$h/.k5"; folder="$h/.k5" ;;
        none) ;;
        dangling) ln -s nowhere "$h/.k2" ;;
        *) die "$name: unknown layout $kind" ;;
    esac
    f="$folder/takeover.json"
    case "$body" in
        @none) ;;
        @empty) : > "$f" ;;
        @notjson) printf 'marker = k5-home-takeover\n' > "$f" ;;
        @bom) printf '\357\273\277{"marker":"k5-home-takeover","v":1,"owner":{"binary":"%s"}}' "$(esc "$other")" > "$f" ;;
        @big) python3 -I -c '
import json, sys
head = "{\"marker\":\"k5-home-takeover\",\"v\":1,\"owner\":{\"binary\":%s},\"pad\":\"" % json.dumps(sys.argv[1])
s = head + "x" * (4998 - len(head)) + "\"}"
assert len(s) == 5000
open(sys.argv[2], "w").write(s)' "$other" "$f" ;;
        *) b="${body//\$SELF/$(esc "$me")}"; b="${b//\$OTHER/$(esc "$other")}"; b="${b//\$GONE/$(esc "$gone")}"; printf '%s' "$b" > "$f" ;;
    esac
    before="$(cd "$s" && find . -exec ls -ld {} + | sort)"
    got="$(_k5_home_owner "$h" "$me" 0.46.19)"
    [ "$got" = "$want" ] || die "$name: the CLI answers '$got', the table says '$want'"
    [ "$(cd "$s" && find . -exec ls -ld {} + | sort)" = "$before" ] || die "$name: the CLI's reader changed the home"
    ok
done < "$TABLE"
[ "$n" -ge 30 ] || die "the table has only $n rows"

# The home the CLI reads: ~/.k5 when ~/.k2 has no entry (as k2_home()).
home_of() { # home_of <user home>: the CLI's K2_HOME there
    HOME="$1" bash -c 'eval "$(sed -n "/^K2_HOME=\"\${HOME}\/.k2\"$/,/^fi$/p" "$1")"; printf %s "$K2_HOME"' _ "$K2_CLI"
}
h="$T/homes/k5only"; mkdir -p "$h/.k5"
[ "$(home_of "$h")" = "$h/.k5" ] || die "no ~/.k2 beside ~/.k5: the CLI reads $(home_of "$h")"
ok
h="$T/homes/k2"; mkdir -p "$h/.k2" "$h/.k5"
[ "$(home_of "$h")" = "$h/.k2" ] || die "a real ~/.k2: the CLI reads $(home_of "$h")"
ok
h="$T/homes/none"; mkdir -p "$h"
[ "$(home_of "$h")" = "$h/.k2so" ] || die "neither: the CLI reads $(home_of "$h") (it fell back to ~/.k2so before)"
ok
[ ! -e "$h/.k2" ] && [ ! -e "$h/.k5" ] || die "reading the home made a folder"
ok

# `k2 daemon start` on a home K5 owns: exit 77, its one line, no service call.
h="$T/owned"; mkdir -p "$h/.k5" "$h/fakebin"; ln -s .k5 "$h/.k2"
printf '{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/Applications/K5.app/Contents/MacOS/k5-daemon"},"byVersion":"0.47.0"}' > "$h/.k5/takeover.json"
for tool in launchctl systemctl; do
    printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\n' "$tool" "$h" > "$h/fakebin/$tool"; chmod +x "$h/fakebin/$tool"
done
# A clean environment, as _hermetic_cli.sh gives: the throwaway home, a dead
# port and a dummy token, never the caller's session or real ~/.k2.
cli_on() { env -i PATH="$h/fakebin:$PATH" HOME="$h" K2_PORT=1 K2_HOOK_TOKEN=test-token bash "$K2_CLI" "$@"; }
rc=0; out="$(cli_on daemon start 2>&1)" || rc=$?
[ "$rc" = 77 ] || die "daemon start on a K5 home: exit $rc, want 77: $out"
case "$out" in *"This computer runs K5 now"*) ;; *) die "daemon start on a K5 home: $out" ;; esac
[ ! -e "$h/calls" ] || die "daemon start on a K5 home called a service manager: $(cat "$h/calls")"
ok
rc=0; out="$(cli_on daemon restart 2>&1)" || rc=$?
[ "$rc" = 77 ] && [ ! -e "$h/calls" ] || die "daemon restart on a K5 home: exit $rc: $out"
ok

echo "k5_home_marker: $pass passed"
