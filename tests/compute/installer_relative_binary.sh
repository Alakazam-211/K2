#!/usr/bin/env bash
# The node installers `cd /` first, so a relative `--binary ./k2-node` must
# be resolved against the caller's folder (found on k5c-rise9, 12-10).
#
# No root, no side effects: an `id` shim makes the installer think it is
# root, and a fake k2-node records that it ran, then fails `version`, so
# the installer stops at "doesn't run on this machine" before any step that
# changes the system.
#
#   bash tests/compute/installer_relative_binary.sh   (Linux or macOS)
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
case "$(uname -s)" in
  Linux) inst="$repo/scripts/node/install-node-linux.sh" ;;
  Darwin) inst="$repo/scripts/node/install-node-macos.sh" ;;
  *) echo "skip: $(uname -s)"; exit 0 ;;
esac

w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
mkdir -p "$w/shim" "$w/here/sub"
printf '#!/bin/sh\n[ "$1" = "-u" ] && [ $# -eq 1 ] && { echo 0; exit 0; }\nexec /usr/bin/id "$@"\n' > "$w/shim/id"
printf '#!/bin/sh\necho ran > "%s/ran"\nexit 1\n' "$w" > "$w/here/sub/k2-node"
chmod +x "$w/shim/id" "$w/here/sub/k2-node"

fail=0
check() { # <label> <binary arg>
  local label="$1" arg="$2" out rc
  rm -f "$w/ran"
  out=$(cd "$w/here" && PATH="$w/shim:$PATH" bash "$inst" --binary "$arg" --no-private-home --remote-admin off </dev/null 2>&1) && rc=0 || rc=$?
  if [ -f "$w/ran" ] && [ "$rc" != 0 ] && echo "$out" | grep -q "doesn't run on this"; then
    echo "ok   $label"
  else
    echo "FAIL $label (rc=$rc, ran=$([ -f "$w/ran" ] && echo yes || echo no)): $(echo "$out" | tail -1)"
    fail=1
  fi
}
check "relative ./sub/k2-node" ./sub/k2-node
check "relative sub/k2-node" sub/k2-node
check "absolute path" "$w/here/sub/k2-node"

# A missing binary still gets the clear refusal.
out=$(cd "$w/here" && PATH="$w/shim:$PATH" bash "$inst" --binary ./nope --no-private-home --remote-admin off </dev/null 2>&1) || true
if echo "$out" | grep -q -- "--binary must point at an executable"; then
  echo "ok   missing binary refused"
else
  echo "FAIL missing binary: $(echo "$out" | tail -1)"; fail=1
fi
[ "$fail" = 0 ] && echo "installer_relative_binary: all ok" || { echo "installer_relative_binary: FAILED"; exit 1; }
