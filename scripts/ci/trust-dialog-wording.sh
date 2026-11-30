#!/usr/bin/env bash
# Are the CLIs' folder trust dialogs still worded the way K2 recognises?
#
# Reads crates/k2-daemon/src/trust_dialog_wording.txt (the strings K2's
# detector is tested against, verbatim from each CLI's build) and checks
# each one is still in the CLI installed on this machine: Claude Code's
# binary, Codex's package, Gemini CLI's bundle, cursor-agent's version
# folder. A string that's gone means that CLI reworded its dialog: copy the
# new strings into the wording file (and the detector's tables in
# classify_routes.rs if needed). Every CLI must be installed: a missing one
# fails, it never passes by skipping.
#
# Usage: scripts/ci/trust-dialog-wording.sh   (exit 0 all found, 1 otherwise)
set -euo pipefail
cd "$(dirname "$0")/../.."
WORDING=crates/k2-daemon/src/trust_dialog_wording.txt

realpath_of() { python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1"; }

# Where a CLI's strings live, from its command on PATH.
install_root() {
  local cli=$1 bin real
  bin=$(command -v "$cli") || return 1
  real=$(realpath_of "$bin")
  case "$cli" in
    claude) echo "$real" ;;                        # one native binary
    codex) dirname "$(dirname "$real")" ;;         # @openai/codex (bin/codex.js → the vendored binary)
    gemini|cursor-agent) dirname "$real" ;;        # the bundle / the version folder
    *) return 1 ;;
  esac
}

fail=0
checked=0
while IFS=$'\t' read -r cli version kind text; do
  [[ -z "$cli" || "$cli" == \#* ]] && continue
  if ! root=$(install_root "$cli"); then
    echo "FAIL $cli: not installed here (this check needs every CLI in $WORDING)"
    fail=1
    continue
  fi
  if grep -r -a -F -q -- "$text" "$root"; then
    checked=$((checked + 1))
  else
    have=$("$cli" --version 2>/dev/null | head -1 || true)
    echo "FAIL $cli ($have; pinned $version): its $kind \"$text\" is gone from $root"
    fail=1
  fi
done < "$WORDING"
if [[ $fail -eq 0 ]]; then
  echo "OK: all $checked trust dialog strings are in the installed CLIs"
fi
exit $fail
