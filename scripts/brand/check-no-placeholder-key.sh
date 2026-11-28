#!/usr/bin/env bash
# A build meant to ship carries no placeholder key: the brand file's edge
# and claim keys name none (scripts/brand.sh lint --ship), and no built
# program carries one of their kids. brand/k5 held a placeholder edge key
# until K2 Web sent the relays' kids and keys (11-27); it failed closed (no
# one could sign for it), and this kept a build with it from going to anyone.
#
# This guard stays for good, now that brand/k5 holds the real keys: the
# --ship refusal and the program scan are never removed, so a placeholder
# can't come back unseen (a new brand, a key rotation, a test brand copied
# into a real one). tests/garden/no-placeholder-key.sh proves it on a
# scratch brand that holds one.
#
#   bash scripts/brand/check-no-placeholder-key.sh <brand folder> [<program>...]
#
# K5_REHEARSAL=1: a rehearsal build, allowed to carry the placeholder. The
# check says so in one loud line and passes; nothing it builds is for
# anyone. Modelled on assert_daemon_oauth_not_placeholder
# (scripts/require-mail-oauth-build-env.sh).
#
# Exit 0 when nothing is refused (or K5_REHEARSAL=1), 1 when something is,
# 2 for a usage error. No cargo, no network.
set -euo pipefail
[ $# -ge 1 ] || { echo "usage: check-no-placeholder-key.sh <brand folder> [<program>...]" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BRAND="$1"
shift
[ -f "$BRAND/brand.toml" ] || { echo "check-no-placeholder-key: no $BRAND/brand.toml" >&2; exit 2; }
for bin in "$@"; do
    [ -f "$bin" ] || { echo "check-no-placeholder-key: no program $bin" >&2; exit 2; }
done

if [ "${K5_REHEARSAL:-0}" = 1 ]; then
    echo "!!! REHEARSAL BUILD: NOT FOR ANYONE !!! $BRAND may carry a placeholder edge key (K5_REHEARSAL=1); nothing built here ships"
    exit 0
fi

# The brand file: the lint's --ship rule.
bash "$ROOT/scripts/brand.sh" lint "$BRAND" --ship

# The programs: none carries a placeholder kid, the brand file's own (a
# program built from an older brand file) or the shape any such kid has.
kids="$(python3 -I - "$BRAND/brand.toml" <<'PY'
import re, sys, tomllib
with open(sys.argv[1], "rb") as f:
    doc = tomllib.load(f)
keys = (doc.get("zones") or {}).get("edge_keys") or []
keys += (doc.get("control") or {}).get("claim_keys") or []
for k in keys:
    kid = k.get("kid") if isinstance(k, dict) else None
    if isinstance(kid, str) and re.search("placeholder", kid, re.IGNORECASE):
        print(kid)
print("-edge-app-placeholder")
PY
)"
bad=0
for bin in "$@"; do
    while IFS= read -r kid; do
        [ -n "$kid" ] || continue
        if printf '%s\n' "$kid" | grep -aF -q -f - "$bin"; then
            echo "check-no-placeholder-key: REFUSED: $bin carries the placeholder kid $kid: a build to ship carries the real keys" >&2
            bad=1
        fi
    done <<< "$kids"
done
[ "$bad" = 0 ] || exit 1
echo "check-no-placeholder-key: ok: $BRAND and $# program(s) carry no placeholder key"
