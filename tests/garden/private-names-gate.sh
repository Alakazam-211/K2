#!/usr/bin/env bash
# Tests for scripts/private-names-gate.py and scripts/garden/private-names-salt.py
# with made-up lists (never a real name): a name planted in a scratch copy of
# cli/text fails the gate in the plain and the salted form, a wrong salt
# catches nothing, no list says it skipped, and a required list that is
# missing or empty fails. In a made-up whole tree, a line row allows one
# exact line in one file and nothing else, and the skipped folders are skipped.
# Text files only: no CLI, no daemon, no cargo.
# Run: bash tests/garden/private-names-gate.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
G="$HERE/scripts/private-names-gate.py"
SALT="$HERE/scripts/garden/private-names-salt.py"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
unset K2_PRIVATE_NAMES_FILE K2_PRIVATE_NAMES_REQUIRED
export HOME="$T/home"
mkdir -p "$HOME"
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }
gate() { rc=0; out="$(python3 "$G" "$@" 2>&1)" || rc=$?; }

# Made-up names: a person, a machine with a hyphen, a box label.
printf '# test list\nquillfeather\nnode99-xq\nboxlabelzed\n' > "$T/plain"
cp -R "$HERE/cli/text" "$T/text"
page="$T/text/study/vault.txt"
[ -f "$page" ] || die "no study/vault.txt to plant in (NOT RUN)"
cp "$page" "$T/saved"

# No list: an explicit skipped line, exit 0; required: a failure.
gate "$T/text"
[ "$rc" = 0 ] && [ "$out" = "private-names-gate: private name list not present; skipped" ] || die "no list: rc $rc: $out"; ok
gate --require-list "$T/text"
[ "$rc" = 1 ] && case "$out" in *"FAILED: the private name list is required"*) true ;; *) false ;; esac || die "--require-list, no list: rc $rc: $out"; ok
rc=0; out="$(K2_PRIVATE_NAMES_REQUIRED=1 python3 "$G" "$T/text" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "K2_PRIVATE_NAMES_REQUIRED=1, no list: rc $rc: $out"; ok
: > "$T/empty"
gate --require-list --list "$T/empty" "$T/text"
[ "$rc" = 1 ] || die "--require-list, an empty list: rc $rc: $out"; ok

# The scratch copy is clean of the made-up names.
gate --list "$T/plain" "$T/text"
[ "$rc" = 0 ] && case "$out" in *"ok (3 names, plain list,"*) true ;; *) false ;; esac || die "clean copy: rc $rc: $out"; ok

# The salted form: made 0600, no name in it.
python3 "$SALT" make "$T/plain" "$T/salted" > /dev/null
[ "$(stat -c %a "$T/salted" 2>/dev/null || stat -f %Lp "$T/salted")" = 600 ] || die "the salted file is not 0600"; ok
grep -qiE 'quillfeather|node99|boxlabelzed' "$T/salted" && die "the salted file holds a name"; ok
[ "$(grep -vc '^#' "$T/salted")" = 3 ] || die "the salted file has not 3 hashes"; ok
rc=0; python3 "$SALT" make "$T/plain" "$T/salted" > /dev/null 2>&1 || rc=$?
[ "$rc" != 0 ] || die "an existing salted file was overwritten"; ok
rc=0; python3 "$SALT" make "$T/plain" "$HERE/scripts/salted-test-out" > /dev/null 2>&1 || rc=$?
[ "$rc" != 0 ] && [ ! -e "$HERE/scripts/salted-test-out" ] || die "a salted file was written inside the repo"; ok
# A wrong salt: the same hashes under another salt's header.
{ printf '# k2 private names: sha256, salt %s\n' "$(printf '0%.0s' $(seq 1 64))"; grep -v '^#' "$T/salted"; } > "$T/wrong"

# plant <text> <want rows>: plant a line in the copy, run the gate with the
# plain, the salted and the wrong-salt list, restore with cp, check with cmp.
plant() {
    local line="$1" rows="$2"
    { cat "$T/saved"; printf '%s\n' "$line"; } > "$page"
    cmp -s "$page" "$T/saved" && die "plant '$line' changed nothing (NOT RUN)"
    for form in plain salted; do
        gate --list "$T/$form" "$T/text"
        [ "$rc" = 1 ] || { cp "$T/saved" "$page"; die "$form list: the plant '$line' passed: $out"; }
        # The salted list's rows are its shuffled hash lines; the plain list's are the names' rows.
        want="list rows $rows)"; [ "$form" = plain ] || want="list rows "
        case "$out" in *"study/vault.txt:"*": a private name ($want"*) ;; *) cp "$T/saved" "$page"; die "$form: $out" ;; esac
        case "$out" in *quillfeather*|*node99*|*boxlabelzed*) cp "$T/saved" "$page"; die "the gate printed a name: $out" ;; esac
        ok
    done
    gate --list "$T/wrong" "$T/text"
    [ "$rc" = 0 ] || { cp "$T/saved" "$page"; die "a wrong salt caught the plant '$line': $out"; }
    ok
    cp "$T/saved" "$page"
    cmp "$page" "$HERE/cli/text/study/vault.txt" || die "the page is not back after '$line'"
    echo "bit: $line"
}
plant 'Send it to ops::boxlabelzed.k2.dev instead.' 4
plant 'Ask QuillFeather first.' 2
plant 'Built on node99-xq, then node99-xq-b.' 3
plant 'see the boxlabelzed-staging-api host' 4
plant 'let screen = "x % ls\nquillfeather@host % ";' 2

# Whole words only: a name inside a longer word is not a hit.
{ cat "$T/saved"; printf '%s\n' 'quillfeathers and xnode99-xq and boxlabelzed2'; } > "$page"
gate --list "$T/plain" "$T/text"
cp "$T/saved" "$page"
[ "$rc" = 0 ] || die "a name inside a longer word was a hit: $out"; ok

# --require-list with a salted header and no hashes fails.
printf '# k2 private names: sha256, salt %s\n' "$(printf 'a%.0s' $(seq 1 64))" > "$T/nohash"
gate --require-list --list "$T/nohash" "$T/text"
[ "$rc" = 1 ] || die "--require-list, a salted file with no hashes: rc $rc: $out"; ok

# The list from K2_PRIVATE_NAMES_FILE, and the default path.
{ cat "$T/saved"; printf '%s\n' 'Ask quillfeather.'; } > "$page"
rc=0; out="$(K2_PRIVATE_NAMES_FILE="$T/salted" python3 "$G" "$T/text" 2>&1)" || rc=$?
[ "$rc" = 1 ] || { cp "$T/saved" "$page"; die "K2_PRIVATE_NAMES_FILE: rc $rc: $out"; }; ok
mkdir -p "$HOME/.k2-release"
cp "$T/salted" "$HOME/.k2-release/private-names.salted"
gate --require-list "$T/text"
cp "$T/saved" "$page"
[ "$rc" = 1 ] || die "the default list path: rc $rc: $out"; ok
rm "$HOME/.k2-release/private-names.salted"

# A public term in the allow file passes (k2-companion is a wire value).
printf 'k2-companion\n' > "$T/public"
gate --list "$T/public" "$T/text"
[ "$rc" = 0 ] && case "$out" in *"1 allowed public terms"*) true ;; *) false ;; esac || die "an allowed public term: rc $rc: $out"; ok

# A name the gate can't read as a token is refused, not ignored.
printf 'two words\n' > "$T/bad"
gate --list "$T/bad" "$T/text"
[ "$rc" = 1 ] && case "$out" in *"not a name the gate reads as a token"*) true ;; *) false ;; esac || die "a bad name: rc $rc: $out"; ok

# The whole tree (no PATH): a made-up tree of the test's own, read with
# --root and --allow. A line row allows one exact line in one file only.
W="$T/tree"
mkdir -p "$W/scripts" "$W/docs" "$W/src" "$W/vendor/other" "$W/third_party/x" "$W/node_modules/m" \
    "$W/crates/a/target" "$W/sdk/server/dist" "$W/web/dist" "$W/.k2/agent" "$W/out"
credit='Board widget (c) 2026 Quillfeather Example, MIT licence.'
printf 'Notices\n%s\n' "$credit" > "$W/NOTICE.md"
printf 'plain text\n' > "$W/docs/guide.md"
printf 'let x = 1;\n' > "$W/src/main.rs"
for f in vendor/other/a.txt third_party/x/a.txt node_modules/m/a.txt crates/a/target/a.txt web/dist/a.txt \
    .k2/agent/notes.md out/a.txt AGENTS.md; do
    printf 'ask quillfeather\n' > "$W/$f"
done
printf 'ask\0quillfeather\n' > "$W/src/blob.bin"
lrow() { python3 "$G" --root "$W" --line-row "$1"; }
row="$(lrow NOTICE.md:2)"
[ "$row" = "NOTICE.md	$(python3 -c 'import hashlib,sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest())' "$credit")	" ] || die "--line-row: $row"; ok
printf '# made-up allow file\n%sthe Board widget'"'"'s licence credit, word for word\n' "$row" > "$W/allow"
tg() { gate --root "$W" --allow "$W/allow" --list "$T/plain"; }
tg
[ "$rc" = 0 ] && case "$out" in *"1 allowed lines)"*) true ;; *) false ;; esac || die "the credit by path and line: rc $rc: $out"; ok
# The skipped folders and the binary file count for nothing; a kept dist does.
printf 'ask quillfeather\n' > "$W/sdk/server/dist/a.js"
tg
rm "$W/sdk/server/dist/a.js"
[ "$rc" = 1 ] && case "$out" in *"sdk/server/dist/a.js:1:"*) true ;; *) false ;; esac || die "sdk/server/dist read: rc $rc: $out"; ok
case "$out" in *vendor*|*third_party*|*node_modules*|*target*|*web/dist*|*.k2/agent*|*out/a.txt*|*AGENTS.md*|*blob.bin*) die "a skipped file was read: $out" ;; esac; ok
# The same credit line in another file is a hit.
printf '%s\n' "$credit" > "$W/docs/copy.md"
tg
rm "$W/docs/copy.md"
[ "$rc" = 1 ] && case "$out" in *"docs/copy.md:1: a private name (list rows 2)"*) true ;; *) false ;; esac || die "the credit line elsewhere: rc $rc: $out"; ok
case "$out" in *quillfeather*|*Quillfeather*) die "the gate printed a name: $out" ;; esac; ok
# The word on another line of the same file is a hit.
printf 'Notices\n%s\nThanks, Quillfeather.\n' "$credit" > "$W/NOTICE.md"
tg
[ "$rc" = 1 ] && case "$out" in *"NOTICE.md:3: a private name"*) true ;; *) false ;; esac \
    && case "$out" in *"NOTICE.md:2:"*) false ;; *) true ;; esac || die "the word elsewhere in the file: rc $rc: $out"; ok
# The credit edited by one letter is a hit, and its row is stale.
printf 'Notices\n%s\n' "${credit/2026/2027}" > "$W/NOTICE.md"
tg
[ "$rc" = 1 ] && case "$out" in *"NOTICE.md:2: a private name"*) true ;; *) false ;; esac \
    && case "$out" in *"stale allow row (allow:2)"*) true ;; *) false ;; esac || die "an edited credit: rc $rc: $out"; ok
# The credit moved down a line is still allowed (the row names no line number).
printf 'Notices\n\n%s\n' "$credit" > "$W/NOTICE.md"
tg
[ "$rc" = 0 ] || die "the credit on another line number: rc $rc: $out"; ok
printf 'Notices\n%s\n' "$credit" > "$W/NOTICE.md"
# A row for a line with no name in it is stale.
printf '%splain text, no name\n' "$(lrow docs/guide.md:1)" >> "$W/allow"
tg
[ "$rc" = 1 ] && case "$out" in *"stale allow row (allow:3)"*) true ;; *) false ;; esac || die "a row for a clean line: rc $rc: $out"; ok
# A row with no reason, or an absolute path, is refused.
for bad in "$(lrow NOTICE.md:2)" "/abs/NOTICE.md	$(printf %64s | tr ' ' a)	why"; do
    printf '%s\n' "$bad" > "$W/badallow"
    gate --root "$W" --allow "$W/badallow" --list "$T/plain"
    [ "$rc" = 1 ] && case "$out" in *"not <sha256 of a name><TAB><reason> or <path><TAB><sha256 of a line><TAB><reason>"*) true ;; *) false ;; esac \
        || die "a bad allow row: rc $rc: $out"; ok
done
# The allow file is in the tree: a reason that names a word is a hit.
printf '%sQuillfeather'"'"'s credit\n' "$row" > "$W/scripts/private-names-allow.txt"
gate --root "$W" --list "$T/plain"
[ "$rc" = 1 ] && case "$out" in *"scripts/private-names-allow.txt:1: a private name"*) true ;; *) false ;; esac || die "a reason naming a word: rc $rc: $out"; ok
rm "$W/scripts/private-names-allow.txt"
# The salted list reads the tree the same way.
gate --root "$W" --allow "$W/allow" --list "$T/salted"
[ "$rc" = 1 ] && case "$out" in *"stale allow row (allow:3)"*) true ;; *) false ;; esac || die "salted whole tree: rc $rc: $out"; ok
# No list: the whole tree skips with the same line.
gate --root "$W" --allow "$W/allow"
[ "$rc" = 0 ] && [ "$out" = "private-names-gate: private name list not present; skipped" ] || die "whole tree, no list: rc $rc: $out"; ok
echo "bit: the credit allowed by path and exact line only"

# The private-docs gate runs it: no list here, so the skipped line shows.
rc=0; out="$(cd / && bash "$HERE/scripts/private-docs-gate.sh" 2>&1)" || rc=$?
[ "$rc" = 0 ] && case "$out" in *"private name list not present; skipped"*) true ;; *) false ;; esac || die "private-docs-gate: rc $rc: $out"; ok
rc=0; out="$(cd / && bash "$HERE/scripts/private-docs-gate.sh" --require-list 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "private-docs-gate --require-list, no list: rc $rc: $out"; ok

echo "private names gate tests: $pass passed"
