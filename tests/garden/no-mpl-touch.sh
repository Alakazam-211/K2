#!/usr/bin/env bash
# Tests for scripts/brand/check-no-mpl-touch.py and its list,
# scripts/brand/mpl-files.tsv:
#
# 1. The list is current: every row names something this tree holds
#    (`rows`), and a row that names something gone is refused by name
#    (a file, a crate version, a crate deny.toml lets in with no row, an
#    npm version). Needs node_modules (bun install --frozen-lockfile).
# 2. The real list on a scratch copy of the files it names: the brand
#    step's own writers (brand-values.mjs renderer and tauri, for brand/xy)
#    pass; the same step that also appends to a listed file is refused,
#    naming it.
# 3. Every kind of row on a made-up tree, crate and package: a clean step
#    passes; a step that changes, adds or removes a covered file is refused
#    naming that file.
#
# No cargo, no build, no network: the crate archive is made here.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
C="$HERE/scripts/brand/check-no-mpl-touch.py"
LIST="$HERE/scripts/brand/mpl-files.tsv"
# The real folder: brand-values.mjs runs only when the path it was started
# by is its own (a temp folder behind a link, as on macOS, is not).
T="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }
run() { rc=0; out="$(python3 "$C" "$@" 2>&1)" || rc=$?; }
gitrepo() { # gitrepo <dir>: commit everything in it
    git -C "$1" init -q
    git -C "$1" config user.email t@example.invalid
    git -C "$1" config user.name t
    git -C "$1" add -A
    git -C "$1" commit -qm base
}

# ── 1. the list is current ────────────────────────────────────────────
[ -d "$HERE/node_modules" ] || die "no node_modules in $HERE: run bun install --frozen-lockfile first"
run rows
[ "$rc" = 0 ] && [[ "$out" == *"rows, each names what is there"* ]] || die "rows on this tree: $out"
ok
# rows_bite <what the row problem must say> <sed script for the list copy>
rows_bite() {
    sed -e "$2" "$LIST" > "$T/list.tsv"
    cmp -s "$LIST" "$T/list.tsv" && die "the list copy did not change for: $1"
    run rows --list "$T/list.tsv"
    [ "$rc" = 1 ] && [[ "$out" == *"OUT OF DATE: $1"* ]] || die "rows did not refuse '$1': $out"
    ok
}
rows_bite "crates/k2-vault/data/public_suffix_list.dot: matches no file of the tree's HEAD commit" \
    's#^crates/k2-vault/data/public_suffix_list\.dat#crates/k2-vault/data/public_suffix_list.dot#'
rows_bite "cargo:dtoa-short@0.3.99: Cargo.lock holds no dtoa-short 0.3.99" 's#^cargo:dtoa-short@0\.3\.5#cargo:dtoa-short@0.3.99#'
rows_bite "cargo:option-ext@0.2.0: deny.toml lets option-ext in under MPL-2.0 and Cargo.lock holds it, but no row lists it" '/^cargo:option-ext@/d'
rows_bite "npm:@shikijs/langs@0.0.1/dist/hcl.mjs: bun.lock holds no @shikijs/langs 0.0.1" 's#^npm:@shikijs/langs@4\.0\.2/dist/hcl\.mjs#npm:@shikijs/langs@0.0.1/dist/hcl.mjs#'
rows_bite "npm:@shikijs/langs@4.0.2/dist/hcl2.mjs: matches no file of the installed @shikijs/langs" 's#^npm:@shikijs/langs@4\.0\.2/dist/hcl\.mjs#npm:@shikijs/langs@4.0.2/dist/hcl2.mjs#'
# A row that is not three fields is a usage error, by line.
printf 'crates/k2-vault/data/public_suffix_list.dat\tMPL-2.0\n' > "$T/list.tsv"
run rows --list "$T/list.tsv"
[ "$rc" = 2 ] && [[ "$out" == *"list.tsv:1: a row is three fields split by tabs"* ]] || die "a two-field row: $out"
ok

# ── 2. the real list on a scratch copy ────────────────────────────────
# The files the list's file rows name, the brand writers and what they
# read, at their own paths, in a scratch git repo. No crate is unpacked
# under the empty CARGO_HOME and no npm package installed: those rows say
# so, and the file rows are proved against the scratch HEAD.
S="$T/tree"
mkdir -p "$S"
(cd "$HERE" && git ls-files -z -- crates/k2-vault/data resources/notices src/renderer/zen-lib \
    src/renderer/public/vendor/mermaid.min.js Cargo.lock scripts/brand-values.mjs brand \
    crates/k2-release-keys/src/lib.rs src-tauri/tauri.conf.json src/renderer/lib/brand.generated.ts |
    tar --null -T - -cf -) | tar -xf - -C "$S"
gitrepo "$S"
export CARGO_HOME="$T/cargo-empty"
mkdir -p "$CARGO_HOME"
brand_step() { # the brand step's own writers, for brand/xy, inside the scratch tree
    node "$S/scripts/brand-values.mjs" renderer --brand brand/xy > /dev/null
    node "$S/scripts/brand-values.mjs" tauri --brand brand/xy --out src-tauri/tauri.brand.json > /dev/null
}
run before --tree "$S" --state "$T/st.json"
[ "$rc" = 0 ] || die "before on the scratch copy: $out"
brand_step
git -C "$S" diff --quiet -- src/renderer/lib/brand.generated.ts && die "the brand step did not rewrite brand.generated.ts for xy"
[ -s "$S/src-tauri/tauri.brand.json" ] || die "the brand step wrote no tauri overlay"
run check --tree "$S" --state "$T/st.json"
[ "$rc" = 0 ] && [[ "$out" == *"no MPL-covered file was written or changed"* ]] \
    && [[ "$out" == *"cargo:cssparser@0.38.0: not unpacked under $CARGO_HOME/registry/src: not built here"* ]] \
    && [[ "$out" == *"npm:@shikijs/langs@4.0.2/dist/bird2.mjs: not installed in this tree: not built here"* ]] \
    || die "the brand writers on the scratch copy: $out"
ok
# The bite: the same step, and it also appends to the Public Suffix List.
printf '// a brand step line\n' >> "$S/crates/k2-vault/data/public_suffix_list.dat"
run check --tree "$S" --state "$T/st.json"
[ "$rc" = 1 ] && [[ "$out" == *"check-no-mpl-touch: crates/k2-vault/data/public_suffix_list.dat: changed (its bytes are not the HEAD commit's) [MPL-2.0: the Public Suffix List, compiled into the daemon]"* ]] \
    && [[ "$out" == *"REFUSED: the brand step wrote or changed 1 MPL-covered file(s)"* ]] \
    || die "a brand step that changed the Public Suffix List was not refused by name: $out"
ok
git -C "$S" checkout -q -- crates/k2-vault/data/public_suffix_list.dat
# A new file a glob row covers.
cp "$S/resources/notices/shiki-hcl-SOURCE.tmGrammar.json" "$S/resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json"
run check --tree "$S" --state "$T/st.json"
[ "$rc" = 1 ] && [[ "$out" == *"resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json: written (a new file the row covers)"* ]] \
    || die "a new covered file was not refused by name: $out"
ok
rm "$S/resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json"
run check --tree "$S" --state "$T/st.json"
[ "$rc" = 0 ] || die "the scratch copy restored still fails: $out"
ok

# ── 3. every kind of row, made up ─────────────────────────────────────
# A tree with a covered file, a Cargo.lock naming a made-up crate whose
# archive and unpacked copy sit in a scratch CARGO_HOME, and a made-up npm
# package in node_modules.
M="$T/made"
mkdir -p "$M/data" "$M/node_modules/@acme/grammars/dist"
printf '// MPL-2.0 made-up data\nexample.invalid\n' > "$M/data/list.dat"
printf 'export default "made-up grammar"\n' > "$M/node_modules/@acme/grammars/dist/one.mjs"
printf 'node_modules/\n' > "$M/.gitignore"
export CARGO_HOME="$T/cargo"
IDX="index.example-0000"
python3 - "$CARGO_HOME" "$IDX" "$M/Cargo.lock" <<'PY'
import hashlib, io, os, sys, tarfile
home, idx, lock = sys.argv[1:]
name = "mplcrate-1.0.0"
files = {"Cargo.toml": b'[package]\nname = "mplcrate"\nversion = "1.0.0"\nlicense = "MPL-2.0"\n',
         "src/lib.rs": b"// This Source Code Form is subject to the terms of the MPL 2.0.\npub fn f() {}\n"}
buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w:gz") as tar:
    for rel, data in files.items():
        ti = tarfile.TarInfo(f"{name}/{rel}")
        ti.size = len(data)
        tar.addfile(ti, io.BytesIO(data))
crate = buf.getvalue()
os.makedirs(f"{home}/registry/cache/{idx}")
open(f"{home}/registry/cache/{idx}/{name}.crate", "wb").write(crate)
for rel, data in files.items():
    p = f"{home}/registry/src/{idx}/{name}/{rel}"
    os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "wb").write(data)
open(f"{home}/registry/src/{idx}/{name}/.cargo-ok", "w").write('{"v":1}')
open(lock, "w").write('version = 4\n\n[[package]]\nname = "mplcrate"\nversion = "1.0.0"\n'
                      'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                      f'checksum = "{hashlib.sha256(crate).hexdigest()}"\n')
PY
printf 'data/*.dat\tMPL-2.0\tmade-up data\ncargo:mplcrate@1.0.0\tMPL-2.0\ta made-up crate\nnpm:@acme/grammars@1.0.0/dist/*.mjs\tMPL-2.0\ta made-up grammar\n' > "$T/made.tsv"
gitrepo "$M"
CR="$CARGO_HOME/registry/src/$IDX/mplcrate-1.0.0"
mk() { run "$1" --tree "$M" --list "$T/made.tsv" --state "$T/made.json"; }
mk before
[ "$rc" = 0 ] && [[ "$out" == *"recorded 1 installed npm file(s)"* ]] || die "before on the made-up tree: $out"
ok
mkdir -p "$M/out" && echo generated > "$M/out/brand.rs"
mk check
[ "$rc" = 0 ] && [[ "$out" == *"no MPL-covered file was written or changed (3 rows)"* ]] || die "a clean made-up step: $out"
ok
# made_bite <the refusal line's start> <a command that touches> <a command that restores>
made_bite() {
    eval "$2"
    mk check
    [ "$rc" = 1 ] && [[ "$out" == *"check-no-mpl-touch: $1"* ]] && [[ "$out" == *"REFUSED"* ]] \
        || { eval "$3"; die "not refused for '$1': $out"; }
    eval "$3"
    mk check
    [ "$rc" = 0 ] || die "restored after '$1', and still refused: $out"
    ok
}
made_bite "data/list.dat: changed" \
    'echo "brand.example" >> "$M/data/list.dat"' 'git -C "$M" checkout -q -- data/list.dat'
made_bite "data/list.dat: removed" 'rm "$M/data/list.dat"' 'git -C "$M" checkout -q -- data/list.dat'
made_bite "data/brand.dat: written (a new file the row covers)" 'echo x > "$M/data/brand.dat"' 'rm "$M/data/brand.dat"'
cp "$CR/src/lib.rs" "$T/lib.rs.keep"
made_bite "$CR/src/lib.rs: changed (its bytes are not the crate archive's)" \
    'echo "// brand" >> "$CR/src/lib.rs"' 'cp "$T/lib.rs.keep" "$CR/src/lib.rs"'
made_bite "$CR/src/brand.rs: written (a file the crate archive does not hold)" \
    'echo "// brand" > "$CR/src/brand.rs"' 'rm "$CR/src/brand.rs"'
made_bite "$CR/src/lib.rs: removed" 'rm "$CR/src/lib.rs"' 'cp "$T/lib.rs.keep" "$CR/src/lib.rs"'
NPMF="node_modules/@acme/grammars/dist/one.mjs"
cp "$M/$NPMF" "$T/one.keep"
made_bite "$NPMF: changed (its bytes are not the ones recorded before the brand step)" \
    'echo "// brand" >> "$M/$NPMF"' 'cp "$T/one.keep" "$M/$NPMF"'
made_bite "node_modules/@acme/grammars/dist/two.mjs: written" \
    'echo x > "$M/node_modules/@acme/grammars/dist/two.mjs"' 'rm "$M/node_modules/@acme/grammars/dist/two.mjs"'
# An archive that is not the one Cargo.lock names proves nothing.
cp "$CARGO_HOME/registry/cache/$IDX/mplcrate-1.0.0.crate" "$T/crate.keep"
made_bite "$CARGO_HOME/registry/cache/$IDX/mplcrate-1.0.0.crate: is not the archive Cargo.lock names" \
    'printf x >> "$CARGO_HOME/registry/cache/$IDX/mplcrate-1.0.0.crate"' \
    'cp "$T/crate.keep" "$CARGO_HOME/registry/cache/$IDX/mplcrate-1.0.0.crate"'
# A state file from another tree is a usage error.
run check --tree "$S" --list "$T/made.tsv" --state "$T/made.json"
[ "$rc" = 2 ] && [[ "$out" == *"was recorded for $M, not $S"* ]] || die "a state from another tree: $out"
ok

echo "no-mpl-touch: $pass checks passed"
