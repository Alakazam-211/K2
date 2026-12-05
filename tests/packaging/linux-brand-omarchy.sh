#!/usr/bin/env bash
# The Omarchy recipe for K5 (0.47.0, E3): packaging/linux-brand.py omarchy
# makes k5-bin from packaging/omarchy/k2-bin for a released K5 package, and
# k2-bin's own watch stops at K2's last release (0.46.x), so a v0.47.0 tag
# never looks like a k2-bin update whose k2-0.47.0-… file doesn't exist.
#
# Checks (any OS, no network, no makepkg): the generated recipe parses; it is
# k5-bin, unpacking k5-<v>-x86_64.pkg.tar.zst from our release at the given
# sha256; it provides k2 and replaces and conflicts k2 and k2-bin; its
# install file is the K5 Arch package's own (its sum pinned); its watch takes
# 0.47.0 and above and nothing below; depends match packaging/arch. Bites: a
# K2-range version, a non-sha256, brand k2, and k2-bin's pattern on v0.47.0.
#
# Run with: bash tests/packaging/linux-brand-omarchy.sh
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  PASS: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; }
python3 -c 'import tomllib' 2>/dev/null || { echo "FAIL: needs python3 3.11+ (packaging/linux-brand.py reads the brand with tomllib)"; exit 1; }

# A template GNU and BSD mktemp both take (GNU refuses -t without X's);
# a failed mktemp stops here, never an empty $work (so never a write to /).
work="$(mktemp -d "${TMPDIR:-/tmp}/k2-omarchy-k5.XXXXXX")" || { echo "FAIL: mktemp" >&2; exit 1; }
[ -n "$work" ] && [ -d "$work" ] || { echo "FAIL: no scratch folder" >&2; exit 1; }
trap 'rm -rf "$work"' EXIT
SUM="$(printf 'k5 package bytes' | shasum -a 256 | awk '{print $1}')"
gen() { K2_BRAND_DIR="$1" python3 -I "$ROOT/packaging/linux-brand.py" omarchy --version "$2" --sha256 "$3" --out "$4" > "$work/gen.out" 2>&1; }

echo "The K5 recipe:"
R="$work/k5-bin"
if gen brand/k5 0.47.0 "$SUM" "$R"; then ok "generated for v0.47.0"; else bad "generate" "$(cat "$work/gen.out")"; fi
for f in PKGBUILD k5-bin.install .omarchy/package.json; do [ -f "$R/$f" ] || bad "no $f"; done
bash -n "$R/PKGBUILD" && ok "the PKGBUILD parses" || bad "bash -n PKGBUILD"
arr() { bash -c 'source "$1" >/dev/null; eval "printf \"%s\\n\" \"\${$2[@]}\""' _ "$R/PKGBUILD" "$1" | tr '\n' ' '; }
var() { bash -c 'source "$1" >/dev/null; eval "printf \"%s\" \"\$$2\""' _ "$R/PKGBUILD" "$1"; }
[ "$(var pkgname)" = k5-bin ] && [ "$(var pkgver)" = 0.47.0 ] && ok "pkgname k5-bin, pkgver 0.47.0" || bad "name/version" "$(var pkgname) $(var pkgver)"
[ "$(arr source)" = "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/k5-0.47.0-x86_64.pkg.tar.zst k5-bin.install " ] \
    && ok "it unpacks k5-0.47.0-x86_64.pkg.tar.zst from our release" || bad "source" "$(arr source)"
[ "$(arr noextract)" = "k5-0.47.0-x86_64.pkg.tar.zst " ] && ok "noextract is the package" || bad "noextract" "$(arr noextract)"
ISUM="$(shasum -a 256 < "$R/k5-bin.install" | awk '{print $1}')"
[ "$(arr sha256sums)" = "$SUM $ISUM " ] && ok "the package's sum is the one given; the install file's sum is its own" || bad "sums" "$(arr sha256sums) vs $SUM $ISUM"
[ "$(arr provides)" = "k5=0.47.0 k2=0.47.0 " ] && ok "provides k5 and k2" || bad "provides" "$(arr provides)"
[ "$(arr conflicts)" = "k5 k2 k2-bin " ] && [ "$(arr replaces)" = "k2 k2-bin " ] && ok "conflicts k2 and k2-bin, replaces them" || bad "conflicts/replaces" "$(arr conflicts) / $(arr replaces)"
mkdir -p "$work/arch-k5-out" "$ROOT/dist"
A="$ROOT/dist/omarchy-test-arch-k5"
K2_BRAND_DIR=brand/k5 python3 -I "$ROOT/packaging/linux-brand.py" arch --out "$A" >/dev/null
cmp -s "$A/k5.install" "$R/k5-bin.install" && ok "its install file is the K5 Arch package's own" || bad "install file differs from the K5 package's"
# The K5 Arch package it unpacks is built as brand k5 (every crate's brand,
# the Tauri overlay, Linux's frameless window kept), and links its launcher.
grep -qx '    export K2_BRAND_DIR="brand/k5"' "$A/PKGBUILD" \
    && grep -qx '    bunx tauri build --no-bundle --config "${srcdir}/tauri.brand.json" --config src-tauri/tauri.linux.conf.json' "$A/PKGBUILD" \
    && grep -qx '    ln -s /usr/lib/k2/k2-gui "${pkgdir}/usr/bin/k5-app"' "$A/PKGBUILD" \
    && grep -qx '# Maintainer: Alakazam Labs <hello@alakazamlabs.com>' "$A/PKGBUILD" \
    && ok "the K5 Arch package builds as brand k5 (overlay, Linux window kept), links /usr/bin/k5-app, keeps the maintainer line" \
    || bad "the K5 Arch PKGBUILD's build, launcher or maintainer" "$(grep -n 'K2_BRAND_DIR\|tauri build\|k5-app\|Maintainer' "$A/PKGBUILD")"
B2="$ROOT/dist/omarchy-test-arch-k2"
python3 -I "$ROOT/packaging/linux-brand.py" arch --out "$B2" >/dev/null
same=1; for f in PKGBUILD k2-daemon.service k2-daemon-home.service k2.desktop k2.install; do cmp -s "$B2/$f" "$ROOT/packaging/arch/$f" || same=0; done
[ "$same" = 1 ] && ok "brand k2's Arch folder is still packaging/arch, byte for byte" || bad "brand k2's Arch folder changed"
rm -rf "$B2"
rm -rf "$A"
deps() { bash -c 'source "$1" >/dev/null; printf "%s\n" "${depends[@]}"' _ "$1" | sed 's/:.*//' | LC_ALL=C sort | tr '\n' ' '; }
[ "$(deps "$R/PKGBUILD")" = "$(deps "$ROOT/packaging/arch/PKGBUILD")" ] && ok "depends match packaging/arch" || bad "depends"
grep -Eq '^[[:space:]]*(build|prepare)[[:space:]]*\(\)' "$R/PKGBUILD" && bad "the recipe compiles something" || ok "no build() or prepare()"

echo "Its watch, and k2-bin's:"
watch() { python3 -I -c 'import json,re,sys; p=json.load(open(sys.argv[1]))["upstream"]["watch"]["pattern"]; m=re.fullmatch(p, sys.argv[2]); print(m.group("version") if m else "-")' "$1" "$2"; }
K5W="$R/.omarchy/package.json" K2W="$ROOT/packaging/omarchy/k2-bin/.omarchy/package.json"
got=""; for t in v0.46.20 v0.47.0 v0.47.12 v0.50.1 v1.0.0 v0.47.0a v0.4.7; do got="$got$t=$(watch "$K5W" "$t") "; done
[ "$got" = "v0.46.20=- v0.47.0=0.47.0 v0.47.12=0.47.12 v0.50.1=0.50.1 v1.0.0=1.0.0 v0.47.0a=- v0.4.7=- " ] && ok "k5-bin follows 0.47.0 and above only" || bad "k5-bin watch" "$got"
got=""; for t in v0.46.7 v0.46.20 v0.47.0 v1.0.0; do got="$got$t=$(watch "$K2W" "$t") "; done
[ "$got" = "v0.46.7=0.46.7 v0.46.20=0.46.20 v0.47.0=- v1.0.0=- " ] && ok "k2-bin stops at K2's last line (0.46.x)" || bad "k2-bin watch" "$got"
python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if d["min_release_age"]=="24h" and d["source"]=="local" and "release_ring" not in d else 1)' "$K5W" \
    && ok "k5-bin keeps the 24 h hold and the normal ring" || bad "k5-bin metadata" "$(cat "$K5W")"

echo "Refused:"
refused() { # <label> <text> <brand> <version> <sha>
    if ! gen "$3" "$4" "$5" "$work/r" && grep -qF -- "$2" "$work/gen.out"; then ok "$1"; else bad "$1" "$(cat "$work/gen.out")"; fi
}
refused "a K2-range version (0.46.20)" "is not a release this brand's recipe follows" brand/k5 0.46.20 "$SUM"
refused "a sum that isn't a sha256" "must be the release package's sha256" brand/k5 0.47.0 SKIP
refused "brand k2 (its recipe is k2-bin itself)" "brand k2's recipe is packaging/omarchy/k2-bin itself" brand/k2 0.47.0 "$SUM"

echo ""
echo "linux-brand-omarchy: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
