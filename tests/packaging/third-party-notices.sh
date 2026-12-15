#!/usr/bin/env bash
# scripts/check-third-party-notices.sh on a copy of the tree: it passes on
# the real files, and fails on each way an output can lose the notices
# (third-party licence notices must ship in every package). No build; temp dirs only.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$ROOT/scripts/check-third-party-notices.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
no() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

fresh() {
    rm -rf "$WORK/t"
    mkdir -p "$WORK/t/src-tauri" "$WORK/t/scripts/notices" "$WORK/t/scripts/brand" "$WORK/t/packaging/arch"
    cp "$ROOT/NOTICE.md" "$ROOT/vite.config.web.ts" "$ROOT/package.json" "$ROOT/deny.toml" "$ROOT/Cargo.lock" "$WORK/t/"
    cp -R "$ROOT/resources" "$WORK/t/resources"
    cp "$ROOT/src-tauri/tauri.conf.json" "$WORK/t/src-tauri/"
    cp "$ROOT/scripts/package-daemon-deb.sh" "$ROOT/scripts/release.sh" "$WORK/t/scripts/"
    cp "$ROOT/scripts/notices/web-notices-plugin.mjs" "$WORK/t/scripts/notices/"
    # The tree as it is: the brand build's MPL list goes along when the tree
    # has it (the check reads it then; the fixture below covers its rows).
    if [ -f "$ROOT/scripts/brand/mpl-files.tsv" ]; then
        cp "$ROOT/scripts/brand/mpl-files.tsv" "$WORK/t/scripts/brand/"
    fi
    cp "$ROOT/packaging/arch/PKGBUILD" "$WORK/t/packaging/arch/"
    # Every file part 5 copies (its BEGIN FILE blocks name them), so the
    # copy checks against the same bytes.
    python3 -I - "$ROOT" "$WORK/t" <<'PY'
import os, re, shutil, sys
root, dst = sys.argv[1], sys.argv[2]
s = open(os.path.join(root, "resources/THIRD-PARTY-NOTICES.md"), encoding="utf-8").read()
for names in re.findall(r"<!-- BEGIN (?:FILE(?: lines=\d+-\d+)?|COMMENTS): ([^>]+?) -->", s):
    for n in names.split():
        os.makedirs(os.path.dirname(os.path.join(dst, n)), exist_ok=True)
        shutil.copyfile(os.path.join(root, n), os.path.join(dst, n))
PY
}

run() { K2_NOTICES_ROOT="$WORK/t" bash "$CHECK" "$@" >"$WORK/out" 2>&1; }

expect_pass() {
    if run "${@:2}"; then ok "$1"; else no "$1"; cat "$WORK/out" >&2; fi
}

expect_fail() {
    local label="$1" want="$2"
    shift 2
    if run "$@"; then
        no "$label (the check passed)"
    elif grep -qF -- "$want" "$WORK/out"; then
        ok "$label"
    else
        no "$label (no '$want' in the output)"
        cat "$WORK/out" >&2
    fi
}

# Python edits: no sed -i portability trouble, and fail loud when the text
# to change is not there.
edit() {
    python3 -I - "$WORK/t/$1" "$2" "$3" <<'PY'
import sys
path, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(path, encoding="utf-8").read()
if old not in s:
    sys.exit(f"edit: {old!r} not in {path}")
open(path, "w", encoding="utf-8").write(s.replace(old, new))
PY
}

# The same, on a file anywhere (a built app's or web build's copy).
replace_in() {
    python3 -I - "$1" "$2" "$3" <<'PY'
import sys
path, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(path, encoding="utf-8").read()
if old not in s:
    sys.exit(f"replace_in: {old!r} not in {path}")
open(path, "w", encoding="utf-8").write(s.replace(old, new))
PY
}

VER="$(node -p "require(process.argv[1]).version" "$ROOT/package.json")"

echo "── third-party notices check ──"
fresh
expect_pass "the real tree passes"

fresh
edit NOTICE.md "## Trademarks" "## Trademarks (edited)"
expect_fail "NOTICE.md changed, its copy not" "differs from NOTICE.md"
expect_pass "--sync copies NOTICE.md in again" --sync
grep -qF "## Trademarks (edited)" "$WORK/t/resources/THIRD-PARTY-NOTICES.md" \
    && ok "--sync wrote the edited NOTICE.md" || no "--sync wrote the edited NOTICE.md"

fresh
rm "$WORK/t/resources/THIRD-PARTY-NOTICES.md"
expect_fail "the file is gone" "is missing"

fresh
edit resources/THIRD-PARTY-NOTICES.md "PostgreSQL Database Management System" "PostgreSQL"
expect_fail "the PostgreSQL License is gone" "lacks: PostgreSQL Database Management System"

fresh
edit resources/THIRD-PARTY-NOTICES.md "The author disclaims copyright to this source code." "SQLite."
expect_fail "SQLite's dedication is gone" "lacks: The author disclaims copyright"

fresh
edit resources/THIRD-PARTY-NOTICES.md "Written offer:" "Offer:"
expect_fail "the libgit2 source offer is gone" "lacks: Written offer:"

fresh
edit resources/THIRD-PARTY-NOTICES.md "OpenSSL 3 ships no NOTICE file" "OpenSSL 3"
expect_fail "the OpenSSL note is gone" "lacks: OpenSSL 3 ships no NOTICE file"

# Part 5: a pointed-to licence file changes, its copy does not.
fresh
printf 'one more line\n' >> "$WORK/t/third_party/wry/LICENSE-MIT"
expect_fail "a licence file changed, part 5's copy not" "part 5's copy of third_party/wry/LICENSE-MIT differs"

fresh
printf 'one more line\n' >> "$WORK/t/vendor/k2-mpc-cad/LICENSE-APACHE"
expect_fail "one of several same-bytes files changed" "part 5's copy of vendor/k2-mpc-cad/LICENSE-APACHE differs"

fresh
printf 'changed\n' >> "$WORK/t/crates/k2-vault/data/public_suffix_list.dat"
expect_pass "a line range copy ignores lines after it"

# Mermaid's bundled licence comments change in the vendored file.
fresh
edit src/renderer/public/vendor/mermaid.min.js "js-yaml 4.1.1" "js-yaml 4.1.2"
expect_fail "the bundle's licence comments changed, part 5's copy not" "bundled licence comments differs"

# The MPL-2.0 text twice, or not at all.
fresh
printf '\nMozilla Public License Version 2.0\n' >> "$WORK/t/resources/THIRD-PARTY-NOTICES.md"
expect_fail "the MPL-2.0 text twice" "MPL-2.0 text exactly once"

fresh
edit resources/THIRD-PARTY-NOTICES.md "https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat" "the repo"
expect_fail "the Public Suffix List's repo path is gone" "lacks: https://github.com/Alakazam-211/K2/blob"

# The repo moves (Alakazam-211/K2 -> AlakazamLabs/K5, scripts/lib/
# release-repo.sh): links to K2's source pass under either name, and
# --set-tag keeps the name a link has; any other owner fails.
fresh
edit NOTICE.md "https://github.com/Alakazam-211/K2/" "https://github.com/AlakazamLabs/K5/"
edit resources/THIRD-PARTY-NOTICES.md "https://github.com/Alakazam-211/K2/" "https://github.com/AlakazamLabs/K5/"
expect_pass "links to K2's source under the repo's new name"
expect_pass "--set-tag under the new name" --set-tag 9.8.7
n_links="$(grep -o 'AlakazamLabs/K5/[a-z]*/v9\.8\.7/' "$WORK/t/resources/THIRD-PARTY-NOTICES.md" | wc -l | tr -d ' ')"
[ "$n_links" = 7 ] && ! grep -qF "Alakazam-211/K2/" "$WORK/t/resources/THIRD-PARTY-NOTICES.md" \
    && ok "--set-tag moves the seven links and keeps the new name" || no "--set-tag under the new name: $n_links links"
fresh
edit resources/THIRD-PARTY-NOTICES.md "https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat" "https://github.com/Example-Org/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat"
expect_fail "a link to K2's source under a name that isn't the repo's" "lacks: https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat (or the same under another of the repo's names"

# A new NOTICE.md entry pointing at a licence file that does not ship.
fresh
mkdir -p "$WORK/t/third_party/newdep"
printf 'MIT\n' > "$WORK/t/third_party/newdep/LICENSE"
printf '\n| **License** | **MIT** — full text in `third_party/newdep/LICENSE` |\n' >> "$WORK/t/NOTICE.md"
K2_NOTICES_ROOT="$WORK/t" bash "$CHECK" --sync >/dev/null 2>&1 || true
expect_fail "a new pointer to a non-shipping file" "NOTICE.md points to third_party/newdep/LICENSE, which does not ship"

fresh
edit src-tauri/tauri.conf.json '"../resources/THIRD-PARTY-NOTICES.md", ' ''
expect_fail "the app bundle drops the file" "lacks ../resources/THIRD-PARTY-NOTICES.md"

fresh
edit src-tauri/tauri.conf.json '"../resources/notices/shiki-hcl-SOURCE.tmGrammar.json", ' ''
expect_fail "the app bundle drops an MPL Source Code Form" "lacks ../resources/notices/shiki-hcl-SOURCE.tmGrammar.json"

fresh
edit scripts/package-daemon-deb.sh '"$PKGROOT/usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md"' '"$PKGROOT/usr/share/doc/k2-daemon/X"'
expect_fail "the server .deb drops the file" "server .deb"

fresh
edit packaging/arch/PKGBUILD '"${tree}"/resources/notices/*' '"${tree}"/resources/none/*'
expect_fail "the Arch package drops resources/notices" "Arch package"

fresh
edit vite.config.web.ts ', webNoticesPlugin(__dirname)' ''
expect_fail "the web build drops the plugin" "web app"

# The release tag: release.sh Step 1 writes it, and the release commit
# carries the two files.
fresh
edit scripts/release.sh 'bash scripts/check-third-party-notices.sh --set-tag "${VERSION}"' 'true'
expect_fail "release.sh Step 1 drops --set-tag" "release: scripts/release.sh does not run --set-tag"
fresh
edit scripts/release.sh '    NOTICE.md resources/THIRD-PARTY-NOTICES.md
' ''
expect_fail "the release commit leaves the notices out" "RELEASE_COMMIT_FILES lacks NOTICE.md or resources/THIRD-PARTY-NOTICES.md"

# MPL-2.0: each crate deny.toml lets in under MPL-2.0, at each version
# Cargo.lock holds, needs its exact-version source line (in NOTICE.md, so
# part 4 too: --sync copies the edit in).
fresh
edit NOTICE.md "  - Source Code Form: https://crates.io/crates/dtoa-short/0.3.5
" ""
expect_fail "a crate's source line removed" "dtoa-short 0.3.5 (MPL-2.0 in deny.toml, in Cargo.lock): no source line https://crates.io/crates/dtoa-short/0.3.5" --sync
fresh
edit NOTICE.md "https://crates.io/crates/cssparser/0.37.0" "https://crates.io/crates/cssparser"
expect_fail "one of cssparser's two versions without its line" "cssparser 0.37.0 (MPL-2.0 in deny.toml, in Cargo.lock): no source line" --sync
fresh
edit Cargo.lock 'name = "option-ext"
version = "0.2.0"' 'name = "option-ext"
version = "0.2.1"'
expect_fail "Cargo.lock moves a crate to a version the notices don't name" "option-ext 0.2.1 (MPL-2.0 in deny.toml, in Cargo.lock): no source line"

# scripts/brand/mpl-files.tsv's MPL-2.0 rows, a fixture row of each kind
# (the check reads the list whenever the tree has it).
mpl_fixture() {
    printf '# fixture\n' > "$WORK/t/scripts/brand/mpl-files.tsv"
    printf '%s\tMPL-2.0\tx\n' \
        'cargo:cssparser@0.38.0' \
        'npm:@shikijs/langs@4.0.2/dist/hcl.mjs' \
        'crates/k2-vault/data/public_suffix_list.dat' \
        'resources/notices/shiki-hcl-CONVERTED-tm-grammars-*.json' \
        >> "$WORK/t/scripts/brand/mpl-files.tsv"
    printf 'npm:dompurify@3.4.17/dist/**\tMPL-2.0 OR Apache-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
}
fresh
mpl_fixture
expect_pass "mpl-files.tsv's rows each have their source line"
printf 'cargo:selectors@0.99.0\tMPL-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
expect_fail "an MPL row without an exact-version line" "cargo:selectors@0.99.0 (scripts/brand/mpl-files.tsv line 7): no source line https://crates.io/crates/selectors/0.99.0"
fresh
mpl_fixture
edit NOTICE.md "(https://www.npmjs.com/package/@shikijs/langs/v/4.0.2)" "(npm)"
expect_fail "the npm row's line removed" "npm:@shikijs/langs@4.0.2/dist/hcl.mjs (scripts/brand/mpl-files.tsv line 3): no source line https://www.npmjs.com/package/@shikijs/langs/v/4.0.2" --sync
fresh
mpl_fixture
edit NOTICE.md "\`https://github.com/Alakazam-211/K2/tree/v$VER/resources/notices/shiki-hcl-CONVERTED-tm-grammars-1.31.6.json\`" 'the converted file'
expect_fail "a shipped MPL file without its K2 link" "no source line https://github.com/Alakazam-211/K2/tree/v$VER/resources/notices/shiki-hcl-CONVERTED-tm-grammars-1.31.6.json" --sync
fresh
mpl_fixture
printf 'resources/notices/gone.json\tMPL-2.0\tx\n' >> "$WORK/t/scripts/brand/mpl-files.tsv"
expect_fail "an MPL row naming nothing" "resources/notices/gone.json (scripts/brand/mpl-files.tsv line 7): names no file in the tree"

# A web build's notices folder, made with the plugin's own functions (what
# its generateBundle emits), then broken.
fresh
mkdir -p "$WORK/web/notices"
node --input-type=module - "$WORK/t" "$WORK/web" <<'JS'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
const [root, out] = process.argv.slice(2)
const { webNoticeFiles, noticesIndexHtml, WEB_NOTICES_DIR } = await import(join(root, 'scripts/notices/web-notices-plugin.mjs'))
const files = webNoticeFiles(root).map((f) => {
  const bytes = readFileSync(f.path)
  return { ...f, bytes, text: bytes.toString('utf8') }
})
for (const f of files) writeFileSync(join(out, WEB_NOTICES_DIR, f.name), f.bytes)
writeFileSync(join(out, WEB_NOTICES_DIR, 'index.html'), noticesIndexHtml(files))
JS
expect_pass "a web build with the plugin's files passes" --web-out "$WORK/web"
grep -qF "<pre>" "$WORK/web/notices/index.html" && ok "the notices page shows the texts" || no "the notices page shows the texts"
rm "$WORK/web/notices/shiki-bird2-SOURCE.tmLanguage.json"
expect_fail "a web build without bird2's Source Code Form" "lacks notices/shiki-bird2-SOURCE.tmLanguage.json" --web-out "$WORK/web"
rm "$WORK/web/notices/THIRD-PARTY-NOTICES.md"
expect_fail "a web build without the file" "lacks notices/THIRD-PARTY-NOTICES.md" --web-out "$WORK/web"

# A built app's resources, Tauri's _up_ layout: the tree's file as it is.
fresh
APPF="$WORK/app/_up_/resources/THIRD-PARTY-NOTICES.md"
mkdir -p "$WORK/app/_up_/resources"
cp -R "$WORK/t/resources/notices" "$WORK/app/_up_/resources/notices"
cp "$WORK/t/resources/THIRD-PARTY-NOTICES.md" "$APPF"
expect_pass "app resources with the tree's file pass" --app "$WORK/app"
grep -qF "https://github.com/Alakazam-211/K2/blob/v$VER/crates/k2-vault/data/public_suffix_list.dat" "$APPF" \
    && ok "the app's copy links the Public Suffix List at v$VER (package.json's)" || no "the app's copy links the Public Suffix List at v$VER (package.json's)"
replace_in "$APPF" "/K2/tree/v$VER/resources/notices/shiki-hcl-SOURCE" "/K2/tree/v<version>/resources/notices/shiki-hcl-SOURCE"
expect_fail "the placeholder in the app's copy" "holds the placeholder v<version>" --app "$WORK/app"
cp "$WORK/t/resources/THIRD-PARTY-NOTICES.md" "$APPF"
replace_in "$APPF" "/K2/blob/v$VER/" "/K2/blob/v0.0.1/"
expect_fail "the app's copy names another version" "links K2's source at v0.0.1, but this is $VER" --app "$WORK/app"
cp "$WORK/t/resources/THIRD-PARTY-NOTICES.md" "$APPF"
printf 'one more line\n' >> "$APPF"
expect_fail "the app's copy differs from the tree's" "differs from the tree's file" --app "$WORK/app"
rm "$APPF"
expect_fail "app resources without the file" "lacks _up_/resources/THIRD-PARTY-NOTICES.md" --app "$WORK/app"

# The web build's copy with the placeholder.
fresh
mkdir -p "$WORK/web2/notices"
cp "$WORK/t/resources/THIRD-PARTY-NOTICES.md" "$WORK/web2/notices/"
replace_in "$WORK/web2/notices/THIRD-PARTY-NOTICES.md" "/K2/blob/v$VER/" "/K2/blob/v<version>/"
expect_fail "the placeholder in the web build's copy" "holds the placeholder v<version>" --web-out "$WORK/web2"

# The tree: the placeholder, or a version that is not package.json's.
fresh
edit resources/THIRD-PARTY-NOTICES.md "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"
expect_fail "the placeholder in the tree's file" "holds the placeholder v<version>"
fresh
printf '\nSee v<version>.\n' >> "$WORK/t/resources/THIRD-PARTY-NOTICES.md"
expect_fail "the placeholder outside a link" "holds the placeholder v<version>"
fresh
edit package.json "\"version\": \"$VER\"" '"version": "9.8.7"'
expect_fail "a release commit whose notices name another version than package.json's" "links K2's source at v$VER, but this is 9.8.7"

# --set-tag (release.sh Step 1): every link in NOTICE.md and the file, from
# the last release's version, to the new one; part 4 stays NOTICE.md's copy.
expect_pass "--set-tag 9.8.7 writes the release's tag" --set-tag 9.8.7
expect_pass "the tree then passes at package.json's 9.8.7"
n_links="$(grep -o 'Alakazam-211/K2/[a-z]*/v9\.8\.7/' "$WORK/t/resources/THIRD-PARTY-NOTICES.md" | wc -l | tr -d ' ')"
[ "$n_links" = 7 ] && ! grep -qF "/v$VER/" "$WORK/t/resources/THIRD-PARTY-NOTICES.md" "$WORK/t/NOTICE.md" \
    && ok "--set-tag moves all seven links (the Public Suffix List, six shiki files)" \
    || no "--set-tag moves all seven links (the Public Suffix List, six shiki files): $n_links"
fresh
edit resources/THIRD-PARTY-NOTICES.md "/K2/blob/v$VER/crates" "/K2/blob/v<version>/crates"
expect_pass "--set-tag replaces the placeholder too" --set-tag "$VER"
expect_fail "--set-tag refuses what is not a release version" "not a release version" --set-tag next

echo ""
echo "third-party notices: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
