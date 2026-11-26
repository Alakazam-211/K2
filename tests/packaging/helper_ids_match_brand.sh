#!/usr/bin/env bash
# The macOS helper scripts refuse to sign when a helper's code identifier
# (K2RN_ID_* from scripts/lib/release-names.sh, else K2's own defaults)
# is not what scripts/brand-values.mjs makes for the brand being built
# (k2_helper_ids_match_brand in scripts/macos-daemon-helper-app.sh, run
# first by k2_daemon_helper_sign and k2_k5_cli_sign).
#
# It sources the script and runs that check only: nothing is built or
# signed. Needs bun or node (the check reads the brand with brand-values).
#
#   bash tests/packaging/helper_ids_match_brand.sh
set -u
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
die_on() { echo "FAIL: $*" >&2; fail=$((fail + 1)); }

# run <VAR=value>...: source the helper script under that environment (no
# K2_BRAND_DIR or K2RN_* from the caller) and print the check's lines, its
# exit code and the k5-cli identifier the script would sign with.
run() {
    local clear
    clear="$(env | sed -nE 's/^((K2RN_[A-Z_]*|K2_BRAND_DIR))=.*/-u \1/p')"
    # shellcheck disable=SC2086
    env $clear "$@" bash -c '
        source "$1/scripts/macos-daemon-helper-app.sh" >/dev/null 2>&1 || { echo "rc=sourcing-failed"; exit 0; }
        k2_helper_ids_match_brand 2>&1
        echo "rc=$?"
        echo "cli=$K2_K5_CLI_IDENTIFIER"
    ' _ "$HERE"
}

# 1. brand/k2 with nothing set: K2's defaults are its brand's, and k5-cli is
#    signed as dev.k2.app.k5-cli, what K2 has shipped.
out="$(run)"
[[ "$out" == *"rc=0"* ]] || die_on "brand/k2 defaults are refused: $out"
[[ "$out" == *"cli=dev.k2.app.k5-cli"* ]] || die_on "brand/k2's k5-cli id is not dev.k2.app.k5-cli: $out"
pass=$((pass + 1))

# 2. One id that isn't the brand's: refused, naming the helper and both ids.
out="$(run K2RN_ID_CLI=dev.k2.app.k5cli)"
[[ "$out" == *"rc=1"* ]] && [[ "$out" == *"the CLI helper would be signed as 'dev.k2.app.k5cli', but the brand (brand/k2) makes 'dev.k2.app.k5-cli'"* ]] \
    || die_on "a wrong k5-cli id is not refused: $out"
out="$(run K2RN_ID_PTYD=dev.k2.app.daemon)"
[[ "$out" == *"rc=1"* ]] && [[ "$out" == *"the PTYD helper would be signed as 'dev.k2.app.daemon'"* ]] \
    || die_on "a wrong ptyd id is not refused: $out"
pass=$((pass + 1))

# 3. Another brand with K2's default ids (release-names not loaded): refused.
out="$(run K2_BRAND_DIR=brand/k5-preview)"
[[ "$out" == *"rc=1"* ]] && [[ "$out" == *"but the brand (brand/k5-preview) makes 'dev.k5.preview.app.daemon'"* ]] \
    || die_on "brand/k5-preview with K2's ids is not refused: $out"
pass=$((pass + 1))

# 4. That brand with its own ids, as release-names sets them: passes.
ids=()
while IFS= read -r line; do
    case "$line" in
        BRAND_HELPER_ID_*=*) name="${line%%=*}"; val="${line#*=\'}"; ids+=("K2RN_ID_${name#BRAND_HELPER_ID_}=${val%\'}") ;;
    esac
done < <(cd "$HERE" && K2_BRAND_DIR=brand/k5-preview node scripts/brand-values.mjs shell)
[ "${#ids[@]}" = 7 ] || die_on "brand-values printed ${#ids[@]} helper ids, want 7: ${ids[*]}"
out="$(run K2_BRAND_DIR=brand/k5-preview "${ids[@]}")"
[[ "$out" == *"rc=0"* ]] && [[ "$out" == *"cli=dev.k5.preview.app.cli"* ]] \
    || die_on "brand/k5-preview with its own ids is refused: $out"
pass=$((pass + 1))

echo "helper_ids_match_brand: $pass passed, $fail failed"
[ "$fail" = 0 ]
