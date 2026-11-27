#!/usr/bin/env bash
# Tests for the renderer rule of scripts/brand/k2-same.sh
# (scripts/brand/renderer-appended.py): brand k2's renderer brand module may
# gain NEW exports at its end, and k2-same prints each one; a base line
# edited or taken out, an appended line that is not an export (or its doc
# comment, or a blank line), an export the base has already, or lines with
# no export, and k2-same says `renderer differs` and exits 1.
#
# Offline: k2-same itself runs, in a scratch repo whose cargo, CLI corpus,
# brand-values.mjs and catalog are stand-ins (one form, fixed tauri and
# shell values, the renderer module from a file). No network, no real
# build; needs git, node and python3.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

R="$T/repo"
mkdir -p "$R/scripts/brand" "$R/brand/k2" "$T/bin"
cp "$HERE/scripts/brand/k2-same.sh" "$HERE/scripts/brand/renderer-appended.py" "$R/scripts/brand/"
printf 'id = "k2"\n' > "$R/brand/k2/brand.toml"
# The corpus stand-in: one form, nothing falls through.
cat > "$R/scripts/brand/collect-outputs.sh" <<'EOF'
out="$3"
mkdir -p "$out"
printf 'help\n' > "$out/help.out"
: > "$out/help.err"
: > "$(dirname "$out")/fell-through.txt"
echo "collect-outputs: 1 form"
EOF
# brand-values.mjs: fixed tauri and shell values; the renderer module is
# scripts/renderer.ts as it is in the tree.
cat > "$R/scripts/brand-values.mjs" <<'EOF'
import { readFileSync } from 'node:fs'
const mode = process.argv[2]
if (mode === 'tauri') process.stdout.write('{}\n')
else if (mode === 'shell') process.stdout.write('BRAND_ID=k2\n')
else process.stdout.write(readFileSync(new URL('./renderer.ts', import.meta.url), 'utf8'))
EOF
cat > "$R/scripts/gen-cli-explorer-catalog.mjs" <<'EOF'
export async function buildCatalog() { return {} }
export function serialize(c) { return JSON.stringify(c) + '\n' }
EOF
# cargo: makes the program the build would make.
cat > "$T/bin/cargo" <<'EOF'
#!/bin/sh
mkdir -p "$CARGO_TARGET_DIR/debug"
printf '#!/bin/sh\n' > "$CARGO_TARGET_DIR/debug/k5-cli"
chmod +x "$CARGO_TARGET_DIR/debug/k5-cli"
EOF
chmod +x "$T/bin/cargo"
cat > "$R/scripts/renderer.ts" <<'EOF'
// Generated. Do not edit.

/** The brand this build was made for. */
export const BRAND_ID: string = 'k2'

/** The product's name. */
export const PRODUCT_NAME: string = 'K2'
EOF
cp "$R/scripts/renderer.ts" "$T/base.ts"
git -C "$R" init -q
git -C "$R" add -A
git -C "$R" -c user.name=zoe -c user.email=zoe@example.invalid commit -q -m base
BASE_SHA="$(git -C "$R" rev-parse HEAD)"
export K2_SAME_CACHE="$T/cache" K2_SAME_TARGET="$T/target"

# same <head module text, or - for the base's>: k2-same's output and exit.
same() {
    if [ "$1" = - ]; then cp "$T/base.ts" "$R/scripts/renderer.ts"; else printf '%s' "$1" > "$R/scripts/renderer.ts"; fi
    rc=0
    out="$(PATH="$T/bin:$PATH" bash "$R/scripts/brand/k2-same.sh" "$BASE_SHA" 2>&1)" || rc=$?
}
base="$(cat "$T/base.ts"; echo x)"
base="${base%x}"

same -
[ "$rc" = 0 ] && [[ "$out" == *"k2-same: 1 forms, 0 differ; tauri same; shell same; renderer same; catalog same"* ]] \
    || die "the base against itself: $out"; ok

# New exports with their doc comments: they hold, and each is printed.
same "$base
/** The account database bases. */
export const ACCOUNT_DB: readonly string[] = ['https://db.example.invalid']

/** Another. */
export const OTHER_VALUE: string = 'x'
"
[ "$rc" = 0 ] && [[ "$out" == *"renderer same (+6 lines appended: ACCOUNT_DB, OTHER_VALUE); catalog same"* ]] \
    || die "appended exports: $out"; ok
[[ "$out" == *"k2-same: renderer appended: export const ACCOUNT_DB: readonly string[] = ['https://db.example.invalid']"* ]] \
    && [[ "$out" == *"k2-same: renderer appended: export const OTHER_VALUE: string = 'x'"* ]] \
    || die "the appended exports are printed: $out"; ok

# differs <case> <head text> <why>: k2-same exits 1, says renderer differs
# and why.
differs() {
    same "$2"
    [ "$rc" = 1 ] && [[ "$out" == *"; renderer differs; catalog same"* ]] && [[ "$out" == *"k2-same: renderer differs (renderer.ts, base then head):"* ]] \
        && [[ "$out" == *"k2-same: renderer why: $3"* ]] || die "$1: $out"
    ok
}
# text <command...>: the command's output, its last newline kept.
text() { local t; t="$("$@"; echo x)"; printf '%s' "${t%x}"; }
edited="$(text sed "s/'K2'/'K3'/" "$T/base.ts")"
[ "$edited" != "$base" ] || die "the edit did not apply"
removed="$(text grep -v "^/\*\* The product's name" "$T/base.ts")"
[ "$removed" != "$base" ] || die "the removal did not apply"
last_gone="$(text sed '$d' "$T/base.ts")"
# A base line edited, even with an export appended after it.
differs "an edited base line" "$edited
export const ACCOUNT_DB: readonly string[] = []
" "a line of the base was changed or taken out"
differs "an edited base line alone" "$edited" "a line of the base was changed or taken out"
# A base line taken out.
differs "a removed base line" "$removed" "a line of the base was changed or taken out"
differs "a removed last line" "$last_gone" "a line of the base was changed or taken out"
# Appended lines that are not new exports.
differs "an appended statement" "$base
const LEAK = 'x'
" "an appended line is not a new export, its doc comment or a blank line: \"const LEAK = 'x'\""
differs "an appended re-export" "$base
export * from './elsewhere'
" "an appended line is not a new export, its doc comment or a blank line"
differs "an export the base has" "$base
export const PRODUCT_NAME: string = 'K3'
" "PRODUCT_NAME is exported by the base already"
differs "no export" "$base
/** Only a comment. */
" "lines were appended but no export"

echo "k2-same renderer tests: $pass passed"
