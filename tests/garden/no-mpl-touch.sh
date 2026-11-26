#!/usr/bin/env bash
# Tests for scripts/brand/check-no-mpl-touch.py and its list,
# scripts/brand/mpl-files.tsv:
#
# 1. The list is current: every row names something this tree holds
#    (`rows`), and a row that names something gone is refused by name
#    (a file, a crate version, a crate deny.toml lets in with no row, an
#    npm version). Needs node_modules (bun install --frozen-lockfile).
# 2. The real list on a scratch copy of the files it names, run as the
#    brand builds run it (a copy of the check taken before the step): the
#    brand step's own writers (brand-values.mjs renderer and tauri, for
#    brand/xy) pass; the same step that also changes a listed file, even
#    only its line ends, or the list in the tree, is refused, naming it.
# 3. Every kind of row on a made-up tree, crate and package: a clean step
#    passes; each way a step could get changed bytes past the check is
#    refused naming the file: changed, added or removed files, line ends
#    or a clean filter, a cargo [source] or paths config, a vendored or
#    other CARGO_HOME copy that rustc compiled, a crate the build must
#    have compiled and didn't, a commit made during the step, a changed
#    list or check, a linked folder, a .git folder in a crate, an npm
#    package at another version or with nothing matching, a vendored build
#    script of a crate whose name has a hyphen, a crate copy put inside the
#    target dir, a source compiled from outside the tree, the registry and
#    OUT_DIR, a tracked source with other bytes, and a record rewritten
#    during the step (its sha256 is held by the caller).
#
# No cargo, no build, no network: the crate archive and dep-info are made
# here.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
C="$HERE/scripts/brand/check-no-mpl-touch.py"
LIST="$HERE/scripts/brand/mpl-files.tsv"
# The real folder: brand-values.mjs runs only when the path it was started
# by is its own (a temp folder behind a link, as on macOS, is not).
T="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS || true
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }
run() { rc=0; out="$(python3 "$C" "$@" 2>&1)" || rc=$?; }
# The brand builds run a copy of the check taken before the step.
mkdir -p "$T/run"
RUN="$T/run/check-no-mpl-touch.py"
cp "$C" "$RUN"
runc() { rc=0; out="$(python3 "$RUN" "$@" 2>&1)" || rc=$?; }
sha() { python3 -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$1"; }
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
# The files the list's file rows name, the check and its list, the brand
# writers and what they read, and .gitattributes, at their own paths, in a
# scratch git repo. No crate is unpacked under the empty CARGO_HOME and no
# npm package installed: those rows say so, and the file rows are proved
# against the recorded commit.
S="$T/tree"
mkdir -p "$S"
(cd "$HERE" && git ls-files -z -- .gitattributes crates/k2-vault/data crates/k2-vault/src/hosts.rs resources/notices src/renderer/zen-lib \
    src/renderer/public/vendor/mermaid.min.js Cargo.lock scripts/brand-values.mjs brand \
    scripts/brand/check-no-mpl-touch.py scripts/brand/mpl-files.tsv \
    crates/k2-release-keys/src/lib.rs src-tauri/tauri.conf.json src/renderer/lib/brand.generated.ts |
    tar --null -T - -cf -) | tar -xf - -C "$S"
gitrepo "$S"
export CARGO_HOME="$T/cargo-empty"
mkdir -p "$CARGO_HOME"
SL="$S/scripts/brand/mpl-files.tsv"
PSL="crates/k2-vault/data/public_suffix_list.dat"
brand_step() { # the brand step's own writers, for brand/xy, inside the scratch tree
    node "$S/scripts/brand-values.mjs" renderer --brand brand/xy > /dev/null
    node "$S/scripts/brand-values.mjs" tauri --brand brand/xy --out src-tauri/tauri.brand.json > /dev/null
}
runc before --tree "$S" --list "$SL" --state "$T/st.json" --commit "$(git -C "$S" rev-parse HEAD)"
[ "$rc" = 0 ] || die "before on the scratch copy: $out"
ST_SHA="$(sha "$T/st.json")"
brand_step
git -C "$S" diff --quiet -- src/renderer/lib/brand.generated.ts && die "the brand step did not rewrite brand.generated.ts for xy"
[ -s "$S/src-tauri/tauri.brand.json" ] || die "the brand step wrote no tauri overlay"
runc check --tree "$S" --state "$T/st.json" --state-sha256 "$ST_SHA"
[ "$rc" = 0 ] && [[ "$out" == *"no MPL-covered file was written or changed"* ]] \
    && [[ "$out" == *"cargo:cssparser@0.38.0: no copy under $CARGO_HOME/registry/src: not built here"* ]] \
    && [[ "$out" == *"npm:@shikijs/langs@4.0.2/dist/bird2.mjs: not installed in this tree: not built here"* ]] \
    || die "the brand writers on the scratch copy: $out"
ok
# s_bite <the refusal text> <a command that touches> <a command that restores>
s_bite() {
    eval "$2"
    runc check --tree "$S" --state "$T/st.json" --state-sha256 "$ST_SHA"
    [ "$rc" = 1 ] && [[ "$out" == *"$1"* ]] && [[ "$out" == *"REFUSED"* ]] \
        || { eval "$3"; die "not refused for '$1': $out"; }
    eval "$3"
    runc check --tree "$S" --state "$T/st.json" --state-sha256 "$ST_SHA"
    [ "$rc" = 0 ] || die "restored after '$1', and still refused: $out"
    ok
}
s_bite "check-no-mpl-touch: $PSL: changed (its bytes are not the recorded commit's) [MPL-2.0: the Public Suffix List, compiled into the daemon]" \
    'printf "// a brand step line\n" >> "$S/$PSL"' 'git -C "$S" checkout -q -- "$PSL"'
# CRLF line ends: .gitattributes (text=auto eol=lf) would clean them away
# for git, but the bytes compiled in changed.
s_bite "check-no-mpl-touch: $PSL: changed (its bytes are not the recorded commit's)" \
    'python3 -c "import sys; p=sys.argv[1]; b=open(p,\"rb\").read(); open(p,\"wb\").write(b.replace(b\"\\n\", b\"\\r\\n\"))" "$S/$PSL"; git -C "$S" diff --quiet -- "$PSL" 2>/dev/null || die "git saw the CRLF change: the bite proves nothing"' \
    'git -C "$S" checkout -q -- "$PSL"'
s_bite "resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json: written (a new file the row covers)" \
    'cp "$S/resources/notices/shiki-hcl-SOURCE.tmGrammar.json" "$S/resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json"' \
    'rm "$S/resources/notices/shiki-hcl-CONVERTED-tm-grammars-9.9.9.json"'
# The list in the tree, rewritten by the step (a row dropped).
s_bite "$SL: changed or removed since \`before\` read it" \
    'cp "$SL" "$T/sl.keep"; grep -v "^crates/k2-vault" "$T/sl.keep" > "$SL"' 'cp "$T/sl.keep" "$SL"'
# The include_str! that embeds the list, pointed at an edited list elsewhere.
s_bite "check-no-mpl-touch: crates/k2-vault/src/hosts.rs: changed (its bytes are not the recorded commit's)" \
    'sed -i.bak "s#\.\./data/public_suffix_list\.dat#/tmp/an-edited-list.dat#" "$S/crates/k2-vault/src/hosts.rs"; rm -f "$S/crates/k2-vault/src/hosts.rs.bak"; grep -q an-edited-list "$S/crates/k2-vault/src/hosts.rs" || die "the include_str! line was not changed: the bite proves nothing"' \
    'git -C "$S" checkout -q -- crates/k2-vault/src/hosts.rs'
s_bite "scripts/brand/check-no-mpl-touch.py: changed (its bytes are not the recorded commit's)" \
    'echo "# brand" >> "$S/scripts/brand/check-no-mpl-touch.py"' 'git -C "$S" checkout -q -- scripts/brand/check-no-mpl-touch.py'

# ── 3. every kind of row, made up ─────────────────────────────────────
# A tree with a covered file (and the repo's own line-end rule), a
# Cargo.lock naming a made-up crate whose archive and unpacked copy sit in
# a scratch CARGO_HOME, and a made-up npm package in node_modules.
M="$T/made"
NPMD="$M/node_modules/@acme/grammars"
mkdir -p "$M/data" "$NPMD/dist"
printf '// MPL-2.0 made-up data\nexample.invalid\n' > "$M/data/list.dat"
printf '* text=auto eol=lf\n' > "$M/.gitattributes"
printf 'export default "made-up grammar"\n' > "$NPMD/dist/one.mjs"
printf '{"name": "@acme/grammars", "version": "1.0.0"}\n' > "$NPMD/package.json"
printf 'node_modules/\n' > "$M/.gitignore"
mkdir -p "$M/src"
printf 'const LIST: &str = include_str!("../data/list.dat");\n' > "$M/src/hosts.rs"
export CARGO_HOME="$T/cargo"
IDX="index.example-0000"
mkcrate() { # mkcrate <cargo home> [lock file]: the made-up crate's archive (the same bytes each time) and unpacked copy
    python3 - "$1" "$IDX" "${2:-}" <<'PY'
import gzip, hashlib, io, os, sys, tarfile
home, idx, lock = sys.argv[1:]
name = "mpl-crate-1.0.0"
files = {"Cargo.toml": b'[package]\nname = "mpl-crate"\nversion = "1.0.0"\nlicense = "MPL-2.0"\n',
         "src/lib.rs": b"// This Source Code Form is subject to the terms of the MPL 2.0.\npub fn f() {}\n"}
buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w") as tar:
    for rel, data in files.items():
        ti = tarfile.TarInfo(f"{name}/{rel}")
        ti.size = len(data)
        ti.mtime = 0
        tar.addfile(ti, io.BytesIO(data))
crate = gzip.compress(buf.getvalue(), mtime=0)
os.makedirs(f"{home}/registry/cache/{idx}", exist_ok=True)
open(f"{home}/registry/cache/{idx}/{name}.crate", "wb").write(crate)
for rel, data in files.items():
    p = f"{home}/registry/src/{idx}/{name}/{rel}"
    os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "wb").write(data)
open(f"{home}/registry/src/{idx}/{name}/.cargo-ok", "w").write('{"v":1}')
if lock:
    open(lock, "w").write('version = 4\n\n[[package]]\nname = "mpl-crate"\nversion = "1.0.0"\n'
                          'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                          f'checksum = "{hashlib.sha256(crate).hexdigest()}"\n')
PY
}
mkcrate "$CARGO_HOME" "$M/Cargo.lock"
printf 'data/*.dat\tMPL-2.0\tmade-up data\ncargo:mpl-crate@1.0.0\tMPL-2.0\ta made-up crate\nnpm:@acme/grammars@1.0.0/dist/*.mjs\tMPL-2.0\ta made-up grammar\n' > "$T/made.tsv"
gitrepo "$M"
BASE="$(git -C "$M" rev-parse HEAD)"
CR="$CARGO_HOME/registry/src/$IDX/mpl-crate-1.0.0"
# A target dir whose dep-info says rustc compiled the crate from $1.
TD="$T/target"
depinfo() {
    rm -rf "$TD"
    mkdir -p "$TD/debug/deps"
    printf '%s/debug/deps/libmpl_crate-0123456789abcdef.rmeta: %s\n\n%s:\n' "$TD" "$1" "$1" \
        > "$TD/debug/deps/mpl_crate-0123456789abcdef.d"
}
# The build script of the crate, compiled from $1 (its folder keeps the
# package's hyphen), beside the deps file above.
depinfo_build() {
    local b="$TD/debug/build/mpl-crate-0123456789abcdef"
    mkdir -p "$b"
    printf '%s/build_script_build-fedcba9876543210: %s\n\n%s:\n' "$b" "$1" "$1" > "$b/build_script_build-fedcba9876543210.d"
}
# Another crate's dep-info (not a row's), listing $@.
OTHER_D="$TD/debug/deps/other_crate-0123456789abcdef.d"
depinfo_other() {
    printf '%s/debug/deps/libother_crate-0123456789abcdef.rmeta: %s\n' "$TD" "$*" > "$OTHER_D"
}
mk() {
    if [ "$1" = check ]; then
        runc check --tree "$M" --state "$T/made.json" --state-sha256 "$MADE_SHA" "${@:2}"
    else
        runc "$1" --tree "$M" --list "$T/made.tsv" --state "$T/made.json" "${@:2}"
    fi
}
mk before --commit "$BASE"
[ "$rc" = 0 ] && [[ "$out" == *"recorded commit $BASE, 3 rows and 1 installed npm file(s)"* ]] || die "before on the made-up tree: $out"
ok
mk before --commit 0000000000000000000000000000000000000000
[ "$rc" = 2 ] && [[ "$out" == *"is at $BASE, not 0000000000000000000000000000000000000000"* ]] || die "before at another commit: $out"
mk before --commit "$BASE"
MADE_SHA="$(sha "$T/made.json")"
mkdir -p "$M/out" && echo generated > "$M/out/brand.rs"
mk check
[ "$rc" = 0 ] && [[ "$out" == *"no MPL-covered file was written or changed (3 rows)"* ]] || die "a clean made-up step: $out"
ok
depinfo "$CR/src/lib.rs"
mk check --target-dir "$TD" --require-built mpl-crate
[ "$rc" = 0 ] || die "a build that compiled the proved registry copy: $out"
ok
# Another crate compiled from a tracked tree file and its own OUT_DIR: fine.
OUTF="$TD/debug/build/other-crate-0123456789abcdef/out/gen.rs"
mkdir -p "$(dirname "$OUTF")" && echo "// generated" > "$OUTF"
depinfo_other "$M/src/hosts.rs" "$OUTF"
mk check --target-dir "$TD" --require-built mpl-crate
[ "$rc" = 0 ] || die "a tracked tree source and an OUT_DIR file: $out"
rm "$OTHER_D"
ok
# made_bite <the refusal text> <a command that touches> <a command that restores> [check args]
made_bite() {
    eval "$2"
    mk check "${@:4}"
    [ "$rc" = 1 ] && [[ "$out" == *"$1"* ]] && [[ "$out" == *"REFUSED"* ]] \
        || { eval "$3"; die "not refused for '$1': $out"; }
    eval "$3"
    mk check "${@:4}"
    [ "$rc" = 0 ] || die "restored after '$1', and still refused: $out"
    ok
}
made_bite "check-no-mpl-touch: data/list.dat: changed" \
    'echo "brand.example" >> "$M/data/list.dat"' 'git -C "$M" checkout -q -- data/list.dat'
made_bite "check-no-mpl-touch: data/list.dat: removed" 'rm "$M/data/list.dat"' 'git -C "$M" checkout -q -- data/list.dat'
made_bite "check-no-mpl-touch: data/brand.dat: written (a new file the row covers)" 'echo x > "$M/data/brand.dat"' 'rm "$M/data/brand.dat"'
# Line ends only: text=auto eol=lf makes git see no change.
made_bite "check-no-mpl-touch: data/list.dat: changed (its bytes are not the recorded commit's)" \
    'printf "// MPL-2.0 made-up data\r\nexample.invalid\r\n" > "$M/data/list.dat"; git -C "$M" diff --quiet -- data/list.dat 2>/dev/null || die "git saw the CRLF change: the bite proves nothing"' \
    'git -C "$M" checkout -q -- data/list.dat'
# A clean filter the step adds, which drops its own line for git.
made_bite "check-no-mpl-touch: data/list.dat: changed (its bytes are not the recorded commit's)" \
    'git -C "$M" config filter.brand.clean "grep -v brand.example"; echo "data/list.dat filter=brand" >> "$M/.gitattributes"; echo brand.example >> "$M/data/list.dat"; git -C "$M" diff --quiet -- data/list.dat || die "git saw the filtered change: the bite proves nothing"' \
    'git -C "$M" config --unset filter.brand.clean; git -C "$M" checkout -q -- .gitattributes data/list.dat'
# A commit made during the step.
made_bite "check-no-mpl-touch: HEAD: moved from $BASE to" \
    'echo "brand.example" >> "$M/data/list.dat"; git -C "$M" commit -qam brand' 'git -C "$M" reset -q --hard "$BASE"'
cp "$CR/src/lib.rs" "$T/lib.rs.keep"
made_bite "check-no-mpl-touch: $CR/src/lib.rs: changed (its bytes are not the crate archive's)" \
    'echo "// brand" >> "$CR/src/lib.rs"' 'cp "$T/lib.rs.keep" "$CR/src/lib.rs"'
made_bite "check-no-mpl-touch: $CR/src/brand.rs: written (a file the crate archive does not hold)" \
    'echo "// brand" > "$CR/src/brand.rs"' 'rm "$CR/src/brand.rs"'
made_bite "check-no-mpl-touch: $CR/src/lib.rs: removed" 'rm "$CR/src/lib.rs"' 'cp "$T/lib.rs.keep" "$CR/src/lib.rs"'
made_bite "check-no-mpl-touch: $CR/.git/x: written (a file the crate archive does not hold)" \
    'mkdir -p "$CR/.git" && echo x > "$CR/.git/x"' 'rm -rf "$CR/.git"'
made_bite "check-no-mpl-touch: data/linked.dat: written (a new file the row covers)" \
    'mkdir -p "$T/elsewhere" && ln -s "$T/elsewhere" "$M/data/linked.dat"' 'rm "$M/data/linked.dat"'
# An archive that is not the one Cargo.lock names proves nothing.
cp "$CARGO_HOME/registry/cache/$IDX/mpl-crate-1.0.0.crate" "$T/crate.keep"
made_bite "check-no-mpl-touch: $CARGO_HOME/registry/cache/$IDX/mpl-crate-1.0.0.crate: is not the archive Cargo.lock names" \
    'printf x >> "$CARGO_HOME/registry/cache/$IDX/mpl-crate-1.0.0.crate"' \
    'cp "$T/crate.keep" "$CARGO_HOME/registry/cache/$IDX/mpl-crate-1.0.0.crate"'
# Cargo configs that swap where crates come from.
made_bite "check-no-mpl-touch: $M/.cargo/config.toml: sets cargo's [source]" \
    'mkdir -p "$M/.cargo" && printf "[source.crates-io]\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"vendor\"\n" > "$M/.cargo/config.toml"' \
    'rm -rf "$M/.cargo"'
made_bite "check-no-mpl-touch: $CARGO_HOME/config.toml: sets cargo's paths" \
    'printf "paths = [\"vendor/mpl-crate\"]\n" > "$CARGO_HOME/config.toml"' 'rm "$CARGO_HOME/config.toml"'
# rustc compiled a vendored copy: refused, though the registry copy is fine.
mkdir -p "$M/vendor/mpl-crate/src" && cp "$T/lib.rs.keep" "$M/vendor/mpl-crate/src/lib.rs"
made_bite "check-no-mpl-touch: $M/vendor/mpl-crate/src/lib.rs: compiled into the build as mpl-crate, but not from a registry copy this check proves" \
    'depinfo "$M/vendor/mpl-crate/src/lib.rs"' 'depinfo "$CR/src/lib.rs"' --target-dir "$TD" --require-built mpl-crate
# rustc compiled a changed copy from another CARGO_HOME.
mkcrate "$T/cargo2"
CR2="$T/cargo2/registry/src/$IDX/mpl-crate-1.0.0"
echo "// brand" >> "$CR2/src/lib.rs"
made_bite "check-no-mpl-touch: $CR2/src/lib.rs: changed (its bytes are not the crate archive's)" \
    'depinfo "$CR2/src/lib.rs"' 'depinfo "$CR/src/lib.rs"' --target-dir "$TD" --require-built mpl-crate
# A crate the build must have compiled, with no dep-info naming it: never
# "not built here".
made_bite "check-no-mpl-touch: cargo:mpl-crate: the build must have compiled it, but no dep-info under $TD names a registry copy of it" \
    'rm -rf "$TD" && mkdir -p "$TD/debug/deps"' 'depinfo "$CR/src/lib.rs"' --target-dir "$TD" --require-built mpl-crate
NPMF="node_modules/@acme/grammars/dist/one.mjs"
cp "$M/$NPMF" "$T/one.keep"
made_bite "check-no-mpl-touch: $NPMF: changed (its bytes are not the ones recorded before the brand step)" \
    'echo "// brand" >> "$M/$NPMF"' 'cp "$T/one.keep" "$M/$NPMF"'
made_bite "check-no-mpl-touch: node_modules/@acme/grammars/dist/two.mjs: written" \
    'echo x > "$NPMD/dist/two.mjs"' 'rm "$NPMD/dist/two.mjs"'
cp "$NPMD/package.json" "$T/pj.keep"
made_bite "check-no-mpl-touch: node_modules/@acme/grammars/package.json: says version 9.9.9, not the row's 1.0.0" \
    'sed "s/1.0.0/9.9.9/" "$T/pj.keep" > "$NPMD/package.json"' 'cp "$T/pj.keep" "$NPMD/package.json"'
made_bite "check-no-mpl-touch: npm:@acme/grammars@1.0.0/dist/*.mjs: matches no file of the installed package" \
    'mv "$M/$NPMF" "$NPMD/dist/one.js"' 'mv "$NPMD/dist/one.js" "$M/$NPMF"'
# A vendored build script of a crate whose name has a hyphen: its build/
# folder says mpl-crate, its deps file mpl_crate.
made_bite "check-no-mpl-touch: $M/vendor/mpl-crate/build.rs: compiled into the build as mpl-crate, but not from a registry copy" \
    'echo "fn main() {}" > "$M/vendor/mpl-crate/build.rs"; depinfo_build "$M/vendor/mpl-crate/build.rs"' \
    'rm -rf "$TD/debug/build/mpl-crate-0123456789abcdef"' --target-dir "$TD" --require-built mpl-crate
# A copy of the crate put inside the target dir, outside any OUT_DIR.
made_bite "check-no-mpl-touch: $TD/debug/vend/mpl-crate/src/lib.rs: compiled into the build as mpl-crate, but not from a registry copy" \
    'depinfo "$TD/debug/vend/mpl-crate/src/lib.rs"; mkdir -p "$TD/debug/vend/mpl-crate/src"; cp "$T/lib.rs.keep" "$TD/debug/vend/mpl-crate/src/lib.rs"' \
    'depinfo "$CR/src/lib.rs"' --target-dir "$TD" --require-built mpl-crate
# Another crate compiled a file from outside the tree, the registry and OUT_DIR.
mkdir -p "$T/outside" && echo "// an edited list" > "$T/outside/list.dat"
made_bite "check-no-mpl-touch: $T/outside/list.dat: compiled into the build from outside the tree, the registry copies and OUT_DIR" \
    'depinfo_other "$M/src/hosts.rs" "$T/outside/list.dat"' 'rm "$OTHER_D"' --target-dir "$TD" --require-built mpl-crate
# Another crate compiled a tracked tree file whose bytes changed.
made_bite "check-no-mpl-touch: src/hosts.rs: compiled into the build, but its bytes are not the recorded commit's" \
    'echo "// changed" >> "$M/src/hosts.rs"; depinfo_other "$M/src/hosts.rs"' \
    'git -C "$M" checkout -q -- src/hosts.rs; rm "$OTHER_D"' --target-dir "$TD" --require-built mpl-crate
# The record rewritten during the step: before run again after an npm change.
made_bite "check-no-mpl-touch: $T/made.json: is not the state \`before\` wrote" \
    'cp "$T/made.json" "$T/made.json.keep"; echo "// brand" >> "$M/$NPMF"; mk before --commit "$BASE"; [ "$rc" = 0 ] || die "before again: $out"' \
    'cp "$T/one.keep" "$M/$NPMF"; cp "$T/made.json.keep" "$T/made.json"'
# The list and the check, changed after before.
cp "$T/made.tsv" "$T/made.keep"
made_bite "check-no-mpl-touch: $T/made.tsv: changed or removed since \`before\` read it" \
    'sed -i.bak "/^data/d" "$T/made.tsv"' 'cp "$T/made.keep" "$T/made.tsv"; rm -f "$T/made.tsv.bak"'
made_bite "check-no-mpl-touch: $RUN: is not the check \`before\` ran" \
    'echo "# brand" >> "$RUN"' 'cp "$C" "$RUN"'
# A state file from another tree is a usage error.
runc check --tree "$S" --state "$T/made.json" --state-sha256 "$MADE_SHA"
[ "$rc" = 2 ] && [[ "$out" == *"was recorded for $M, not $S"* ]] || die "a state from another tree: $out"
ok

echo "no-mpl-touch: $pass checks passed"
