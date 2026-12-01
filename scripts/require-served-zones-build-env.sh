#!/usr/bin/env bash
# require-served-zones-build-env.sh — gate RELEASE client builds of our
# brand so the built-in list of partner zones (cross-brand sign-in, 0.46.20)
# is baked in: VITE_K2_SERVED_ZONES, read by Vite when it builds the app
# (src/renderer/lib/cross-brand-signin.ts SERVED_ZONES). Without it a
# release app can't sign in to any partner server at all.
#
# The value never enters the repo or a log: it lives in the release Mac's
# gitignored .env (release.sh sources it), and reaches a build elsewhere
# only as a vault secret (K2 Compute), a GitHub secret (app-linux.yml) or a
# file copied over ssh and deleted after the build (Windows). This file
# never prints it: only how many zones it holds, and its sha256 (which the
# compute plan carries instead of the value).
#
# Dev builds and public CI don't call this: with no list, an app signs in
# to our own servers only (the list is empty, nothing else is followed).
#
# Usage (after sourcing .env, if present):
#   source scripts/require-served-zones-build-env.sh
#   require_served_zones_build_env      # exits 1 (with why) if unset or malformed
#   served_zones_sha256                 # the value's sha256, hex
set -euo pipefail

# The value's checks, the renderer's parseServedZones rules: zones joined
# by commas or spaces, each a plain DNS name of two or more labels. Prints
# the number of zones, or exits 1 naming only the entry's position.
_k2_served_zones_check() {
    VITE_K2_SERVED_ZONES="${VITE_K2_SERVED_ZONES:-}" python3 -c '
import os, re, sys
label = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$")
parts = [p for p in re.split(r"[\s,]+", os.environ["VITE_K2_SERVED_ZONES"]) if p]
for i, p in enumerate(parts, 1):
    z = p.lower().rstrip(".")
    labels = z.split(".")
    if len(labels) < 2 or not all(label.match(l) for l in labels):
        sys.stderr.write("entry %d is not a zone (like example.com)\n" % i)
        sys.exit(1)
print(len(set(p.lower().rstrip(".") for p in parts)))
'
}

require_served_zones_build_env() {
    if [ -z "${VITE_K2_SERVED_ZONES:-}" ]; then
        echo "ERROR: VITE_K2_SERVED_ZONES is not set: a release app built now could sign in to no partner server." >&2
        echo "  Set it in this Mac's repo-root .env (gitignored; never commit it): VITE_K2_SERVED_ZONES=<zone>[,<zone>…]" >&2
        echo "  (the partner zones our relays serve; cross-brand sign-in, 0.46.20). Dev builds don't need it." >&2
        exit 1
    fi
    local n why err
    err="$(mktemp)"
    if ! n="$(_k2_served_zones_check 2>"$err")"; then
        why="$(cat "$err")"
        rm -f "$err"
        echo "ERROR: VITE_K2_SERVED_ZONES is malformed: ${why:-unreadable}. Zones joined by commas or spaces, like example.com." >&2
        exit 1
    fi
    rm -f "$err"
    if [ "$n" -lt 1 ]; then
        echo "ERROR: VITE_K2_SERVED_ZONES holds no zone (only commas or spaces)." >&2
        exit 1
    fi
    echo "  served zones: ${n} (VITE_K2_SERVED_ZONES; value not printed)"
}

served_zones_sha256() {
    VITE_K2_SERVED_ZONES="${VITE_K2_SERVED_ZONES:-}" python3 -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())'
}
