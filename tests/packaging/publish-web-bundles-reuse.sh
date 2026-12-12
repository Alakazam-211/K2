#!/usr/bin/env bash
# publish-web-bundles.sh's own build (Step 8.6, and 8.65): when the web
# client already in out/web/app/<v> is reused, and that the loader folder
# starts empty. The real script in a scratch checkout; bun (the vite build)
# and node (the brand's loader) are stand-ins that log; --build-only, so
# nothing needs credentials and nothing is uploaded.
#
#  - the same commit, changes, brand and zone list: reused (no build);
#  - a new commit, a changed or new file, another brand (K2_BRAND_DIR) or
#    another zone list: built again, from an empty folder;
#  - the brand-generated files the build itself writes don't count;
#  - a tab icon an earlier brand's run left in out/web/loader is gone.
#
# Run with: bash tests/packaging/publish-web-bundles-reuse.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-web-reuse-test)"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT

R="$tmp/repo"
mkdir -p "$R/scripts" "$R/web/loader" "$R/src/renderer/lib" "$R/brand/k5" "$tmp/bin"
cp "$ROOT/scripts/publish-web-bundles.sh" "$ROOT/scripts/require-served-zones-build-env.sh" "$R/scripts/"
printf '{"version": "9.9.9"}\n' > "$R/package.json"
printf '<html><head><script src="/loader.js" defer></script></head></html>\n' > "$R/web/loader/index.html"
printf 'console.log("loader")\n' > "$R/web/loader/loader.js"
printf 'ICO' > "$R/web/loader/favicon.ico"
printf 'export const BRAND = "k2"\n' > "$R/src/renderer/lib/brand.generated.ts"
printf 'id = "k5"\n' > "$R/brand/k5/brand.toml"
printf 'out/\n' > "$R/.gitignore"
git -C "$R" init -q -b main
git -C "$R" add -A
git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -q -m base

# The vite build: writes the app for the package version, saying what it
# was built from, and (as viteBrandValues does) the brand-generated file.
cat > "$tmp/bin/bun" <<'EOF'
#!/usr/bin/env bash
[ "$*" = "run vite:build:web" ] || { echo "bun stub: $*" >&2; exit 9; }
echo build >> "$T_LOG"
v="$(python3 -c 'import json; print(json.load(open("package.json"))["version"])')"
mkdir -p "out/web/app/$v/assets"
echo "<html>$(git rev-parse --short HEAD) brand=${K2_BRAND_DIR:-k2}</html>" > "out/web/app/$v/index.html"
printf 'export const BRAND = "%s"\n' "$(basename "${K2_BRAND_DIR:-k2}")" > src/renderer/lib/brand.generated.ts
EOF
# The brand's loader: the sources, plus a tab icon for a brand that has one.
cat > "$tmp/bin/node" <<'EOF'
#!/usr/bin/env bash
[ "$2" = web-loader ] || { echo "node stub: $*" >&2; exit 9; }
mkdir -p "$4"
cp web/loader/index.html web/loader/loader.js "$4/"
[ -z "${K2_BRAND_DIR:-}" ] || printf 'PNG' > "$4/$(basename "$K2_BRAND_DIR")-icon.png"
EOF
chmod +x "$tmp/bin/"*

build() { # [env…]: one --build-only run; echoes its exit code
    local rc=0
    (cd "$R" && env PATH="$tmp/bin:$PATH" T_LOG="$tmp/builds" R2_ENV_FILE=/nonexistent VITE_K2_SERVED_ZONES=zone.example "$@" \
        bash scripts/publish-web-bundles.sh 9.9.9 --build-only) > "$tmp/out" 2>&1 || rc=$?
    echo "$rc"
}
builds() { wc -l < "$tmp/builds" 2>/dev/null | tr -d ' ' || echo 0; }
app() { cat "$R/out/web/app/9.9.9/index.html"; }
: > "$tmp/builds"

rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 1 ] && [ -s "$R/out/web/app-9.9.9.build-key" ]' "the first run builds and keys the build" "rc=$rc $(cat "$tmp/out")"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 1 ] && grep -q "Found .*index.html (built from this commit" "$tmp/out"' \
    "the same commit, changes, brand and zone list: reused, not built again" "rc=$rc builds=$(builds) $(tail -4 "$tmp/out")"
printf 'export const BRAND = "k5"\n' > "$R/src/renderer/lib/brand.generated.ts"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 1 ]' "only the brand-generated file (the build's own output) changed: still reused" "builds=$(builds)"
git -C "$R" checkout -q -- src/renderer/lib/brand.generated.ts

echo "fix" > "$R/web/fix.txt"
git -C "$R" add web/fix.txt
git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -q -m "a fix"
echo "<stale marker>" > "$R/out/web/app/9.9.9/stale.js"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 2 ] && grep -q "$(git -C "$R" rev-parse --short HEAD) brand=k2" "$R/out/web/app/9.9.9/index.html" && [ ! -e "$R/out/web/app/9.9.9/stale.js" ]' \
    "a fix commit on the same version: built again, from an empty folder (the earlier build's files gone)" "rc=$rc builds=$(builds) app=$(app) $(tail -4 "$tmp/out")"

echo "uncommitted" >> "$R/web/fix.txt"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 3 ]' "an uncommitted change to a tracked file: built again" "builds=$(builds)"
echo "new" > "$R/web/new.txt"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 4 ]' "a new untracked file: built again" "builds=$(builds)"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 4 ]' "and then reused while nothing changes" "builds=$(builds)"

mkdir -p "$R/out/web/loader"
printf 'OLD' > "$R/out/web/loader/k5-icon.png"
rc="$(build K2_BRAND_DIR="$R/brand/k5")"
check '[ "$rc" = 0 ] && [ "$(builds)" = 5 ] && grep -q "brand=$R/brand/k5" "$R/out/web/app/9.9.9/index.html" && [ "$(cat "$R/out/web/loader/k5-icon.png")" = PNG ]' \
    "another brand (K2_BRAND_DIR): built again for it" "rc=$rc builds=$(builds) app=$(app)"
rc="$(build)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 6 ] && grep -q "brand=k2" "$R/out/web/app/9.9.9/index.html" && [ ! -e "$R/out/web/loader/k5-icon.png" ] && [ -f "$R/out/web/loader/favicon.ico" ]' \
    "back to the default brand: built again, and the other brand's tab icon is gone from the loader folder" "rc=$rc builds=$(builds) loader=$(ls "$R/out/web/loader")"
rc="$(build VITE_K2_SERVED_ZONES=other.example)"
check '[ "$rc" = 0 ] && [ "$(builds)" = 7 ]' "another partner zone list: built again" "builds=$(builds)"

bash -n "$ROOT/scripts/publish-web-bundles.sh" && pass "bash -n" || fail "bash -n"

echo ""
echo "publish-web-bundles-reuse: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
