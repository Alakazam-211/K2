#!/usr/bin/env bash
# The control-host fallback in the shell CLI's own control-plane call
# (_connect_curl in cli/src/connect.sh, used when no daemon answers).
#
# 1. The switch is the `controlHostFallback` key in ${K2_HOME}/settings.json:
#    on only when every such key is true. No file, no key, false, any other
#    value, or one true and one false: off.
# 2. Off, or a K2_CONNECT_BASE that isn't https://connect.k2.dev: one base,
#    as before. On with the hosted base: connect.k2.dev, then connect.k5.dev.
# 3. The next base only when curl failed to connect (6, 7, 35, 60). An HTTP
#    answer (a 500, a 404) is the answer, and so is any other failure
#    (28, a timeout after the connect): the twin is never asked.
# 4. Switch off: a failed connect is the old error line, exit 1, and
#    connect.k5.dev is never asked.
# 5. A 3xx is never followed: the twin is asked next when there is one.
# 6. Brand k5's copy (shell_words.py's zone swap): connect.k5.dev, then
#    connect.k2.dev with no switch until k2.dev's trust ends, never after.
#
# Hermetic: the part is sourced with stubs for curl, the daemon and the
# token; no network, no daemon, no ports, a throwaway HOME.
#
#   bash tests/cli/connect_control_fallback.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
PART="$ROOT/cli/src/connect.sh"
[ -f "$PART" ] || { echo "FAIL: no $PART" >&2; exit 1; }

for v in $(env | grep -E '^(K2|K5|K2SO)_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-cfallback-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
export HOME="$WORK/home"
K2_HOME="$HOME/.k2"
mkdir -p "$K2_HOME"
SETTINGS="$K2_HOME/settings.json"

# connect.sh runs _envn_into at the top: stub it before sourcing the part.
_envn_into() { :; }
# shellcheck source=/dev/null
. "$PART"
K2_CONNECT_BASE="https://connect.k2.dev"

# Stubs, defined after the part so they replace its own definitions
# (_connect_curl_daemon and _connect_bearer_token live in connect.sh).
_k2_refuse_if_airgap() { :; }
_connect_curl_daemon() { return "$_CONNECT_NO_DAEMON"; }
_connect_bearer_token() { echo "tok-cfallback"; }
_k2_cfg_add() { _K2_CFG="${_K2_CFG}${1} = \"${2}\""$'\n'; }
# The stub curl: logs the URL it was given, then answers by host from
# STUB_K2 and STUB_K5 ("rc:<n>" fails with that exit, "http:<code>"
# answers that status).
_k2_curl() {
    local a url=""
    shift
    for a in "$@"; do
        case "$a" in https://*|http://*) url="$a" ;; esac
    done
    printf '%s\n' "$url" >>"$WORK/urls"
    local how
    case "$url" in
        https://connect.k2.dev/*) how="$STUB_K2" ;;
        https://connect.k5.dev/*) how="$STUB_K5" ;;
        *) how="$STUB_OTHER" ;;
    esac
    case "$how" in
        rc:*) return "${how#rc:}" ;;
        http:*) printf '{"from":"%s"}\n%s' "$url" "${how#http:}" ;;
    esac
}

bases() { _connect_bases | paste -sd' ' -; }
urls() { if [ -f "$WORK/urls" ]; then paste -sd' ' - <"$WORK/urls"; fi; }
call() {
    rm -f "$WORK/urls"
    local rc=0
    out="$( (_connect_curl GET /subdomains) 2>"$WORK/err")" || rc=$?
    err="$(cat "$WORK/err")"
    return "$rc"
}

echo "== the switch"
rm -f "$SETTINGS"
_k2_control_fallback_on && bad "no file must be off" || ok "no file: off"
for body in '{}' '{"controlHostFallback": false}' '{"controlHostFallback": "true"}' \
    '{"controlHostFallback": 1}' '{"a":{"controlHostFallback":true},"controlHostFallback":false}' \
    '{"controlHostFallback":}'; do
    printf '%s' "$body" >"$SETTINGS"
    _k2_control_fallback_on && bad "off for $body" || ok "off for $body"
done
for body in '{"controlHostFallback": true}' $'{\n  "airgap": false,\n  "controlHostFallback": true\n}'; do
    printf '%s' "$body" >"$SETTINGS"
    _k2_control_fallback_on && ok "on for $(printf '%s' "$body" | tr -d '\n')" || bad "on for $body"
done

echo "== the bases"
rm -f "$SETTINGS"
[ "$(bases)" = "https://connect.k2.dev" ] && ok "off: connect.k2.dev alone" || bad "off: $(bases)"
printf '{"controlHostFallback":true}' >"$SETTINGS"
[ "$(bases)" = "https://connect.k2.dev https://connect.k5.dev" ] && ok "on: k2 then k5" || bad "on: $(bases)"
K2_CONNECT_BASE="https://connect.k2.dev/"
[ "$(bases)" = "https://connect.k2.dev/ https://connect.k5.dev" ] && ok "on: a trailing slash is the hosted base" || bad "slash: $(bases)"
K2_CONNECT_BASE="https://staging.example"
[ "$(bases)" = "https://staging.example" ] && ok "on: an override is alone" || bad "override: $(bases)"
K2_CONNECT_BASE="https://connect.k2.dev"

echo "== the call, switch on"
STUB_OTHER="rc:7"
for rc in 6 7 35 60; do
    STUB_K2="rc:$rc"; STUB_K5="http:200"
    if call && [ "$(urls)" = "https://connect.k2.dev/subdomains https://connect.k5.dev/subdomains" ] \
        && [ "$(head -n1 <<<"$out")" = 200 ] && [ -z "$err" ]; then
        ok "curl $rc on connect.k2.dev: connect.k5.dev answers"
    else
        bad "curl $rc: urls=$(urls) out=$out err=$err"
    fi
done
for code in 500 503 404 401; do
    STUB_K2="http:$code"; STUB_K5="http:200"
    if call && [ "$(urls)" = "https://connect.k2.dev/subdomains" ] && [ "$(head -n1 <<<"$out")" = "$code" ]; then
        ok "HTTP $code from connect.k2.dev is the answer; connect.k5.dev not asked"
    else
        bad "HTTP $code: urls=$(urls) out=$out"
    fi
done
STUB_K2="rc:28"; STUB_K5="http:200"
if ! call && [ "$(urls)" = "https://connect.k2.dev/subdomains" ] \
    && [ "$err" = "Error: could not reach the K2 Connect control plane at https://connect.k2.dev." ]; then
    ok "curl 28 (after the connect) does not move on"
else
    bad "curl 28: urls=$(urls) err=$err"
fi
STUB_K2="rc:7"; STUB_K5="rc:7"
if ! call && [ "$(urls)" = "https://connect.k2.dev/subdomains https://connect.k5.dev/subdomains" ] \
    && [ "$err" = "Error: could not reach the K2 Connect control plane at https://connect.k2.dev." ]; then
    ok "neither connects: the old error line, exit 1"
else
    bad "neither: urls=$(urls) err=$err"
fi

echo "== the call, switch off"
rm -f "$SETTINGS"
STUB_K2="rc:7"; STUB_K5="http:200"
if ! call && [ "$(urls)" = "https://connect.k2.dev/subdomains" ] \
    && [ "$err" = "Error: could not reach the K2 Connect control plane at https://connect.k2.dev." ]; then
    ok "off: a failed connect is the old error, connect.k5.dev never asked"
else
    bad "off: urls=$(urls) err=$err"
fi
STUB_K2="http:200"
if call && [ "$(urls)" = "https://connect.k2.dev/subdomains" ] && [ "$(head -n1 <<<"$out")" = 200 ]; then
    ok "off: one call to connect.k2.dev"
else
    bad "off 200: urls=$(urls) out=$out"
fi

echo "== a redirect is never followed"
printf '{"controlHostFallback":true}' >"$SETTINGS"
for code in 301 302 307 308; do
    STUB_K2="http:$code"; STUB_K5="http:200"
    if call && [ "$(urls)" = "https://connect.k2.dev/subdomains https://connect.k5.dev/subdomains" ] \
        && [ "$(head -n1 <<<"$out")" = 200 ]; then
        ok "HTTP $code from connect.k2.dev: connect.k5.dev answers"
    else
        bad "HTTP $code on: urls=$(urls) out=$out"
    fi
done
rm -f "$SETTINGS"
STUB_K2="http:301"
if call && [ "$(urls)" = "https://connect.k2.dev/subdomains" ] && [ "$(head -n1 <<<"$out")" = 301 ]; then
    ok "off: a 301 with no twin is the answer (still not followed)"
else
    bad "off 301: urls=$(urls) out=$out"
fi

echo "== brand k5's copy: connect.k5.dev, then connect.k2.dev until k2.dev's trust ends"
K5PART="$WORK/connect-k5.sh"
python3 "$ROOT/scripts/brand/shell_words.py" --brand "$ROOT/brand/k5" <"$PART" >"$K5PART"
grep -qx '_K2_CONTROL_ZONE=".k5.dev"' "$K5PART" && ok "the k5 copy's control zone is .k5.dev" || bad "no k5 control zone in the copy"
k5_bases() {
    (
        _envn() { :; }
        # shellcheck source=/dev/null
        . "$K5PART"
        [ -z "${1:-}" ] || _K2_K2DEV_TRUST_ENDS="$1"
        _connect_bases | paste -sd' ' -
    )
}
rm -f "$SETTINGS"
[ "$(k5_bases)" = "https://connect.k5.dev https://connect.k2.dev" ] && ok "k5, switch off: k5 then k2 (the overlap)" || bad "k5 off: $(k5_bases)"
[ "$(k5_bases 1)" = "https://connect.k5.dev" ] && ok "k5, after k2.dev's trust ends: k5 alone" || bad "k5 after: $(k5_bases 1)"
printf '{"controlHostFallback":true}' >"$SETTINGS"
[ "$(k5_bases 1)" = "https://connect.k5.dev" ] && ok "k5, switch on, after the end: still k5 alone" || bad "k5 on after: $(k5_bases 1)"
rm -f "$SETTINGS"
[ "$(_K2_CONNECT_TWIN_BASE=https://connect.k2.dev _K2_CONNECT_DEFAULT_BASE=https://connect.k2.dev bases)" = "https://connect.k2.dev https://connect.k2.dev" ] \
    && ok "a k2.dev twin needs no switch before the end" || bad "k2 twin: $(bases)"

echo
echo "connect_control_fallback: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
