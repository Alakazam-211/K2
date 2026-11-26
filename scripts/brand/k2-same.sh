#!/usr/bin/env bash
# k2-same: brand k2 at this tree is byte for byte what it was at a base ref.
# A change that makes host values follow the brand file must not move
# anything brand k2 prints or ships; this proves it.
#
#   bash scripts/brand/k2-same.sh <base ref>
#
# For the base (the ref, unpacked with git archive into a scratch folder)
# and the head (this working tree, uncommitted changes included):
#   1. k5-cli built for brand/k2, and what it prints for every help and
#      study form (scripts/brand/collect-outputs.sh, each tree's own copy).
#      The two corpora must have the same files with the same bytes, and
#      the same forms must fall through.
#   2. scripts/brand-values.mjs for brand/k2: `tauri` and `renderer --print`
#      byte for byte; `shell` byte for byte, or the base's lines followed by
#      new ones only (a new key may add a BRAND_* line; no line may change).
#   3. src/shared/cli-catalog.generated.json as
#      scripts/gen-cli-explorer-catalog.mjs makes it, byte for byte.
#
# It ends with one line:
#   k2-same: <N> forms, <D> differ; tauri same; shell same; renderer same; catalog same
# and exits 1 on any difference, naming the first few files that differ.
#
# The base's outputs depend only on its commit, so they are kept under
# $K2_SAME_CACHE/<base sha> (default $K2_JOB_CACHE/k2-same in a compute job,
# else a folder under $TMPDIR that goes with the run) and reused by the next
# run against the same base. K2_SAME_FRESH=1 rebuilds them. Cargo builds
# into $K2_SAME_TARGET (default a folder of this run under $TMPDIR, removed
# at the end), the base in its base/ folder and the head in its head/: the
# two trees' crates share cargo's ids, and cargo trusts file times, so one
# folder for both would hand the head the base's build (its build scripts
# too) whenever the head's files are older than the base's build. The
# head's folder is emptied before each build for the same reason: a kept
# one would hand this run an earlier run's head. tests/garden/k2-same-self.sh
# plants a byte in k2-brand's build script with an old file time and checks
# that this run sees it.
#
# Runs cargo and the CLI: on K2 Compute (Linux) only.
set -euo pipefail

[ $# = 1 ] || { echo "usage: k2-same.sh <base ref>" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
base_sha="$(git -C "$ROOT" rev-parse --verify --quiet "$1^{commit}")" \
    || { echo "k2-same: no commit $1 in $ROOT (fetch it first)" >&2; exit 2; }
head_sha="$(git -C "$ROOT" rev-parse HEAD)"
dirty="clean"
# No optional locks: a compute job's checkout is read-only to git.
[ -z "$(GIT_OPTIONAL_LOCKS=0 git -C "$ROOT" status --porcelain --untracked-files=no)" ] || dirty="with uncommitted changes"

W="$(mktemp -d "${TMPDIR:-/tmp}/k2-same.XXXXXX")"
own_target=""
if [ -n "${K2_SAME_TARGET:-}" ]; then
    TARGET="$K2_SAME_TARGET"
else
    TARGET="$W/target"
    own_target=1
fi
cleanup() {
    [ -z "$own_target" ] || echo "k2-same: target $(du -sh "$TARGET" 2>/dev/null | awk '{ print $1 }'), removed"
    rm -rf "$W"
}
trap cleanup EXIT

if [ -n "${K2_SAME_CACHE:-}" ]; then
    CACHE="$K2_SAME_CACHE"
elif [ -n "${K2_JOB_CACHE:-}" ]; then
    CACHE="$K2_JOB_CACHE/k2-same"
else
    CACHE="$W/cache"
fi
mkdir -p "$CACHE"

# outputs <tree> <out dir>: everything compared, made from <tree>.
outputs() {
    local tree="$1" out="$2"
    mkdir -p "$out"
    echo "k2-same: building k5-cli for brand/k2 in $tree"
    local target="$TARGET/$(basename "$out")"
    # The head is always built fresh (see the notes at the top).
    if [ "$(basename "$out")" = head ]; then rm -rf "${TARGET:?}/head"; fi
    (cd "$tree" && K2_BRAND_DIR=brand/k2 CARGO_TARGET_DIR="$target" cargo build --locked -p k5-cli --bin k5-cli)
    cp "$target/debug/k5-cli" "$out/k5-cli"
    if ! bash "$tree/scripts/brand/collect-outputs.sh" "$out/k5-cli" "$tree/brand/k2" "$out/corpus" > "$out/collect.log"; then
        cat "$out/collect.log"
        echo "k2-same: FAILED: collect-outputs did not finish for $tree" >&2
        exit 1
    fi
    sed 's/^/  /' "$out/collect.log"
    rm -f "$out/k5-cli"
    (cd "$tree" && node scripts/brand-values.mjs tauri --brand brand/k2) > "$out/tauri.json"
    (cd "$tree" && node scripts/brand-values.mjs shell --brand brand/k2) > "$out/shell.txt"
    (cd "$tree" && node scripts/brand-values.mjs renderer --print --brand brand/k2) > "$out/renderer.ts"
    # The script's path goes in the env, not argv: with it as argv[1] the
    # script takes itself for the main module and writes the committed file.
    (cd "$tree" && CATALOG_SCRIPT="$tree/scripts/gen-cli-explorer-catalog.mjs" node --input-type=module -e '
        const { pathToFileURL } = await import("node:url")
        const file = process.env.CATALOG_SCRIPT
        const m = await import(pathToFileURL(file).href)
        if (typeof m.buildCatalog !== "function" || typeof m.serialize !== "function") {
            throw new Error(`${file} exports no buildCatalog and serialize`)
        }
        process.stdout.write(m.serialize(await m.buildCatalog()))
    ') > "$out/catalog.json"
}

# The base: from the cache, or made now and kept.
BASE="$CACHE/$base_sha"
if [ "${K2_SAME_FRESH:-0}" = 1 ]; then rm -rf "$BASE"; fi
if [ -f "$BASE/done" ]; then
    echo "k2-same: base ${base_sha:0:12} from the cache ($BASE)"
else
    rm -rf "$BASE"
    tree="$W/base-tree"
    mkdir -p "$tree"
    git -C "$ROOT" archive "$base_sha" | tar -x -C "$tree"
    outputs "$tree" "$W/base"
    rm -rf "$tree"
    mkdir -p "$BASE.tmp.$$"
    cp -R "$W/base/." "$BASE.tmp.$$/"
    date -u +%FT%TZ > "$BASE.tmp.$$/done"
    mv "$BASE.tmp.$$" "$BASE"
    echo "k2-same: base ${base_sha:0:12} built and cached ($BASE)"
fi

HEAD_OUT="$W/head"
outputs "$ROOT" "$HEAD_OUT"
echo "k2-same: head ${head_sha:0:12}, the working tree ($dirty)"

fail=0
# The corpus: a form is its .out and .err files, by name.
forms="$(find "$HEAD_OUT/corpus" -name '*.out' | wc -l | tr -d ' ')"
diff -rq "$BASE/corpus" "$HEAD_OUT/corpus" > "$W/corpus.diff" 2>&1 || true
differ_files="$W/differ.txt"
sed -n -e 's|^Files \(.*\) and .* differ$|\1|p' -e 's|^Only in \(.*\): \(.*\)$|\1/\2|p' "$W/corpus.diff" \
    | sed -e "s|^$BASE/corpus/||" -e "s|^$HEAD_OUT/corpus/||" | sort -u > "$differ_files"
differ="$(sed -E 's/\.(out|err)$//' "$differ_files" | sort -u | grep -c . || true)"
if [ "$differ" != 0 ]; then
    fail=1
    echo "k2-same: the first forms that differ (base, then head):" >&2
    sed -n 1,5p "$differ_files" | sed 's/^/  /' >&2
    first="$(sed -n 1p "$differ_files")"
    if [ -f "$BASE/corpus/$first" ] && [ -f "$HEAD_OUT/corpus/$first" ]; then
        diff -u "$BASE/corpus/$first" "$HEAD_OUT/corpus/$first" | sed -n 1,20p >&2 || true
    fi
fi
if ! cmp -s "$BASE/fell-through.txt" "$HEAD_OUT/fell-through.txt"; then
    fail=1
    echo "k2-same: the forms that fall through to the shell differ:" >&2
    diff "$BASE/fell-through.txt" "$HEAD_OUT/fell-through.txt" | sed -n 1,10p >&2 || true
fi

# same <name>: the file is the base's byte for byte.
same() {
    if cmp -s "$BASE/$1" "$HEAD_OUT/$1"; then
        echo "same"
    else
        echo "differs"
    fi
}
tauri="$(same tauri.json)"
renderer="$(same renderer.ts)"
catalog="$(same catalog.json)"
shell="$(same shell.txt)"
# New BRAND_* lines may follow the base's; no base line may change.
if [ "$shell" = differs ]; then
    nb="$(wc -c < "$BASE/shell.txt" | tr -d ' ')"
    if head -c "$nb" "$HEAD_OUT/shell.txt" | cmp -s - "$BASE/shell.txt" \
        && { [ "$nb" = 0 ] || [ -z "$(tail -c 1 "$BASE/shell.txt")" ]; }; then
        shell="same (+$(tail -c +"$((nb + 1))" "$HEAD_OUT/shell.txt" | wc -l | tr -d ' ') lines appended)"
    fi
fi
for pair in "tauri:tauri.json:$tauri" "shell:shell.txt:$shell" "renderer:renderer.ts:$renderer" "catalog:catalog.json:$catalog"; do
    IFS=: read -r name file verdict <<< "$pair"
    if [ "$verdict" = differs ]; then
        fail=1
        echo "k2-same: $name differs ($file, base then head):" >&2
        diff -u "$BASE/$file" "$HEAD_OUT/$file" | sed -n 1,20p >&2 || true
    fi
done

echo "k2-same: $forms forms, $differ differ; tauri $tauri; shell $shell; renderer $renderer; catalog $catalog"
exit "$fail"
