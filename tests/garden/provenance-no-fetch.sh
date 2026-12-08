#!/usr/bin/env bash
# Tests for scripts/garden/provenance-no-fetch.py: the real tree passes and
# its scan finds the provenance ids first; then, in a scratch copy of every
# file it reads, a planted fetch of an id fails it (each plant restored
# with cp and checked with cmp), and a tree with no ids fails it.
# Text files only: no CLI, no daemon, no cargo.
# Run: bash tests/garden/provenance-no-fetch.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
SCAN="$HERE/scripts/garden/provenance-no-fetch.py"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

# The real tree: passes, after reading the six ids from both files.
rc=0; out="$(python3 "$SCAN" 2>&1)" || rc=$?
[ "$rc" = 0 ] || die "the real tree: rc $rc: $out"; ok
for f in crates/k2-node-proto/src/provenance.rs crates/kessel-attest/src/statement.rs; do
    for n in BUILD_TYPE BUILDER_ID_OWNER BUILDER_ID_OWNER_SERVER; do
        printf '%s\n' "$out" | grep -q "^provenance id: $f: $n = https://k2.dev/compute/" || die "the scan did not find $n in $f: $out"; ok
    done
done
summary="$(printf '%s\n' "$out" | tail -1)"
case "$summary" in "provenance-no-fetch: no call fetches a provenance id (6 ids from 2 files, "*) ok ;; *) die "the summary: $summary" ;; esac
calls="$(printf '%s\n' "$summary" | sed -n 's/.* shipped files, \([0-9]*\) fetch, dial or URL calls read.*/\1/p')"
[ -n "$calls" ] && [ "$calls" -gt 1000 ] || die "the scan read too few calls to be reading the code ($calls): $summary"; ok

# A scratch copy of every file the scan reads, and the scan on it.
S="$T/tree"
mkdir -p "$S"
python3 "$SCAN" --list-files > "$T/files"
[ "$(wc -l < "$T/files")" -gt 1000 ] || die "the scan lists too few files: $(wc -l < "$T/files")"; ok
(cd "$HERE" && tar -cf - -T "$T/files") | (cd "$S" && tar -xf -)
rc=0; copy="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
[ "$rc" = 0 ] || die "the scratch copy: rc $rc: $copy"; ok
[ "$(printf '%s\n' "$copy" | tail -1)" = "$summary" ] || die "the copy reads differently: $(printf '%s\n' "$copy" | tail -1) vs $summary"; ok

# bite <file> <where: top|end> <line> <what>: plant the line in the copy of
# <file>, require the scan to fail naming the file, then restore it with cp
# and prove it is back with cmp.
bite() {
    local file="$1" where="$2" line="$3" what="$4" rc=0 got
    [ -f "$S/$file" ] || die "bite $what: no $file in the copy (NOT RUN)"
    cp "$S/$file" "$T/saved"
    if [ "$where" = top ]; then
        { printf '%s\n' "$line"; cat "$T/saved"; } > "$S/$file"
    else
        { cat "$T/saved"; printf '%s\n' "$line"; } > "$S/$file"
    fi
    cmp -s "$S/$file" "$T/saved" && die "bite $what: the plant did not change $file (NOT RUN)"
    got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
    cp "$T/saved" "$S/$file"
    cmp "$S/$file" "$HERE/$file" || die "bite $what: $file is not back after the restore"
    [ "$rc" = 1 ] || die "bite $what: the scan passed (rc $rc): $got"
    printf '%s\n' "$got" | grep -q "^  $file:" || die "bite $what: the failure does not name $file: $got"
    printf '%s\n' "$got" | grep -q "^provenance-no-fetch: FAILED: 1 calls fetch a provenance id" || die "bite $what: $got"
    echo "bit: $what"
    ok
}
bite crates/k2-node/src/lib.rs top 'fn planted() { let _ = reqwest::blocking::get(k2_node_proto::provenance::BUILDER_ID_OWNER); }' \
    "a Rust fetch of a provenance constant"
bite crates/k2-node/src/main.rs top 'fn planted(c: &reqwest::Client, fp: &str) { let planted_url = format!("{}{fp}", BUILDER_ID_OWNER_SERVER); let _ = c.get(&planted_url); }' \
    "a Rust fetch of a URL made from a provenance constant"
bite crates/k2-node/src/lib.rs top 'fn planted() { let _ = url::Url::parse("https://k2.dev/compute/buildtypes/job/v1"); }' \
    "a Rust URL built from a provenance id"
bite src/renderer/lib/hosts.ts end "export const planted = (fp: string) => fetch('https://k2.dev/compute/builder/v1/owner/' + fp)" \
    "a renderer fetch of a provenance id"
bite src/renderer/lib/hosts.ts end 'export const plantedOpen = (s: { builderId: string }) => window.open(s.builderId)' \
    "a renderer link opened from a builder id field"
bite cli/k2 end 'curl -fsS "https://k2.dev/compute/buildtypes/job/v1" >/dev/null' \
    "a shell CLI curl of a provenance id"

# Not a fetch: a provenance id in a comment, compared or built as a name.
cp "$S/crates/k2-node/src/lib.rs" "$T/saved"
{ printf '%s\n' '// reqwest::blocking::get("https://k2.dev/compute/builder/v1/owner/")' \
    'fn planted(id: &str) -> bool { id.starts_with(k2_node_proto::provenance::BUILDER_ID_OWNER) }'; cat "$T/saved"; } > "$S/crates/k2-node/src/lib.rs"
rc=0; got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
cp "$T/saved" "$S/crates/k2-node/src/lib.rs"
cmp "$S/crates/k2-node/src/lib.rs" "$HERE/crates/k2-node/src/lib.rs" || die "the comment plant: lib.rs is not back"
[ "$rc" = 0 ] || die "an id in a comment or a compare failed the scan: $got"; ok

# An inline test module is left out only to the brace that closes it: a
# fetch after an early one is read. Nested braces, a raw string with a lone
# `}`, a char '}' and comments inside it do not end it early, and a
# `#[cfg(test)] mod` inside a string is not a test module.
P="$S/crates/k2-node/src/planted_early.rs"
cat > "$P" <<'RS'
#[cfg(test)]
mod early_tests {
    fn t() {
        let s = r#"
}
fn fake() { let _ = reqwest::blocking::get("https://k2.dev/compute/builder/v1/owner/"); }
"#;
        let c = '}';
        // }
        /* } */
        if true { let _ = reqwest::blocking::get("https://k2.dev/compute/builder/v1/owner/"); }
    }
    fn u() { let _ = reqwest::blocking::get("https://k2.dev/compute/builder/v1/owner/"); }
}
fn late() { let _ = reqwest::blocking::get("https://k2.dev/compute/builder/v1/owner/"); }
const SRC: &str = r#"
#[cfg(test)]
mod tests {
"#;
fn later() { let _ = url::Url::parse("https://k2.dev/compute/buildtypes/job/v1"); }
RS
rc=0; got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "a fetch after an early test module: the scan passed: $got"
printf '%s\n' "$got" | grep -q "^  crates/k2-node/src/planted_early.rs:15: " || die "an early test module: line 15 not named: $got"
printf '%s\n' "$got" | grep -q "^  crates/k2-node/src/planted_early.rs:20: " || die "an early test module: line 20 not named: $got"
printf '%s\n' "$got" | grep -q "^provenance-no-fetch: FAILED: 2 calls fetch a provenance id" || die "an early test module: $got"; ok
# A test module with no closing brace stops the scan with its line.
printf 'fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n' > "$P"
rc=0; got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "an open test module: the scan passed: $got"
case "$got" in *"FAILED: crates/k2-node/src/planted_early.rs:3: no closing '}' for this test module"*) ok ;; *) die "an open test module: $got" ;; esac
rm "$P"

# A tree whose ids are gone fails: the scan can't pass by finding nothing.
for f in crates/k2-node-proto/src/provenance.rs crates/kessel-attest/src/statement.rs; do
    cp "$S/$f" "$T/saved"
    sed 's|"https://k2.dev/compute/|"https://ids.example.invalid/compute/|' "$T/saved" > "$S/$f"
    cmp -s "$S/$f" "$T/saved" && die "no ids: the edit did not change $f (NOT RUN)"
    rc=0; got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
    cp "$T/saved" "$S/$f"
    cmp "$S/$f" "$HERE/$f" || die "no ids: $f is not back"
    [ "$rc" = 1 ] || die "no ids in $f: the scan passed: $got"
    case "$got" in *"FAILED: found no provenance ids in $f"*) ok ;; *) die "no ids in $f: $got" ;; esac
done
rm "$S/crates/kessel-attest/src/statement.rs"
rc=0; got="$(python3 "$SCAN" --root "$S" 2>&1)" || rc=$?
[ "$rc" = 1 ] || die "a missing id file: the scan passed: $got"
case "$got" in *"FAILED: no crates/kessel-attest/src/statement.rs"*) ok ;; *) die "a missing id file: $got" ;; esac

echo "provenance no-fetch tests: $pass passed"
