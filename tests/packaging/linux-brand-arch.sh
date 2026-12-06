#!/usr/bin/env bash
# The Arch package under brand k2 and brand k5 (k5 debut readiness C7):
# packaging/linux-brand.py's folders, built by makepkg with stand-in
# programs, then pacman itself in a scratch root: install k2, the move to
# k5 (pacman -Syu from a repo that has k5, and pacman -U), the K2 floor
# (with a bite), and remove.
#
#   bash tests/packaging/linux-brand-arch.sh
#
# Brand k2: the folder is packaging/arch's files, byte for byte.
# Brand k5: pkgname k5, provides k2=<ver>, replaces and conflicts k2 and
# k2-bin; pacman -Syu replaces an installed k2 with k5 and the files (the
# same paths, the unit k2-daemon.service kept by name) change owner; its
# install step enables the unit for every user; /usr/bin/k5 is the CLI's
# second name; the menu entry is K5's own (dev.k5.app.desktop, Name=K5,
# Exec=k5-app: /usr/bin/k5-app is the GUI program's K5 name, brand
# [package] gui_binary), its icons dev.k5.app.png; K5's hook stops a transaction
# that would put k2 back (and without the hook pacman would do it: the
# bite); pacman -R k5 removes the files and the global enable and leaves
# ~/.k2 alone.
#
# The stand-in build: the generated PKGBUILD with depends, makedepends,
# prepare() and build() replaced at its end (a small tree, shell scripts
# for the programs); package(), the install file and the hook are the real
# ones. pacman runs as the job user in a user namespace (unshare -r) on a
# scratch root that holds bash, its libraries and a logging systemctl, so
# the install scripts and the hook really run (chrooted there). Needs Arch
# with makepkg, fakeroot, repo-add, unshare and python3 3.11+ (k2-arch).
# Nothing outside the scratch folder and dist/arch-test-*. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

command -v pacman >/dev/null || fail "this test runs on Arch (pacman)"
for t in makepkg fakeroot repo-add unshare python3 bsdtar; do
    command -v "$t" >/dev/null || fail "missing $t"
done
unshare -r true 2>/dev/null || fail "unshare -r is refused here (no user namespaces): pacman can't run unprivileged"
unset K2_BRAND_DIR CARGO_TARGET_DIR

WORK="$(mktemp -d -t k2-linux-brand-arch-XXXXXX)"
OUTS=("$ROOT/dist/arch-test-k2" "$ROOT/dist/arch-test-k5")
cleanup() { rm -rf "$WORK" "${OUTS[@]}"; }
trap cleanup EXIT

echo "== the folders =="
python3 -I "$ROOT/packaging/linux-brand.py" arch --out "${OUTS[0]}" >/dev/null
K2_BRAND_DIR=brand/k5 python3 -I "$ROOT/packaging/linux-brand.py" arch --out "${OUTS[1]}" >/dev/null
for f in PKGBUILD k2-daemon.service k2-daemon-home.service k2.desktop k2.install; do
    cmp -s "${OUTS[0]}/$f" "$ROOT/packaging/arch/$f" || fail "brand k2's $f is not packaging/arch's"
done
[ "$(ls "${OUTS[0]}" | sort | tr '\n' ' ')" = "PKGBUILD k2-daemon-home.service k2-daemon.service k2.desktop k2.install " ] \
    || fail "brand k2's folder holds more: $(ls "${OUTS[0]}")"
ok "brand k2: packaging/arch's files, byte for byte, nothing else"

# stub <folder> <version>: the stand-in build at the PKGBUILD's end.
stub() {
    # pkgver in place, as build-release-pkg.sh sets it (provides= reads it
    # where it stands, so an appended pkgver would come too late).
    sed -i "s/^pkgver=.*/pkgver=$2/" "$1/PKGBUILD"
    grep -qx "pkgver=$2" "$1/PKGBUILD" || fail "pkgver not set in $1/PKGBUILD"
    cat >> "$1/PKGBUILD" <<EOF

# ── tests/packaging/linux-brand-arch.sh: stand-in build ──
depends=()
makedepends=()
optdepends=()
prepare() {
    local t="\${srcdir}/\${pkgname}"
    mkdir -p "\$t/cli" "\$t/src-tauri/icons" "\$t/brand/k5/icons"
    cp "$ROOT/cli/k2" "\$t/cli/k2"
    cp "$ROOT/LICENSE.md" "\$t/LICENSE.md"
    cp "$ROOT"/src-tauri/icons/{32x32,128x128,256x256,512x512}.png "\$t/src-tauri/icons/"
    # brand k5's PKGBUILD installs its own icons ([look] icons).
    cp "$ROOT"/brand/k5/icons/{32x32,128x128,256x256,512x512}.png "\$t/brand/k5/icons/"
}
build() {
    mkdir -p "\${srcdir}/cargo-target/release"
    local p
    for p in k2-daemon k2-node k5-cli k2-gui; do
        printf '#!/bin/sh\necho %s %s\n' "\$p" "\$pkgname" > "\${srcdir}/cargo-target/release/\$p"
        chmod 0755 "\${srcdir}/cargo-target/release/\$p"
    done
}
EOF
}
stub "${OUTS[0]}" 0.46.18
stub "${OUTS[1]}" 0.47.0
for d in "${OUTS[@]}"; do
    (cd "$d" && PKGDEST="$WORK/pkgs" makepkg -f --nodeps --noconfirm --skipinteg >"$WORK/makepkg-$(basename "$d").log" 2>&1) \
        || { tail -30 "$WORK/makepkg-$(basename "$d").log" >&2; fail "makepkg in $d"; }
done
K2PKG="$(ls "$WORK"/pkgs/k2-0.46.18-1-*.pkg.tar.*)"
K5PKG="$(ls "$WORK"/pkgs/k5-0.47.0-1-*.pkg.tar.*)"

echo "== brand k5: the package's metadata =="
info() { bsdtar -xOf "$K5PKG" .PKGINFO | sed -n "s/^$1 = //p" | tr '\n' ' '; }
[ "$(info pkgname)" = "k5 " ] || fail "pkgname: $(info pkgname)"
[ "$(info provides)" = "k2=0.47.0 " ] || fail "provides: $(info provides)"
[ "$(info replaces)" = "k2 k2-bin " ] || fail "replaces: $(info replaces)"
[ "$(info conflict)" = "k2 k2-bin " ] || fail "conflicts: $(info conflict)"
ok "k5 provides k2=0.47.0, replaces and conflicts k2 and k2-bin"
bsdtar -tf "$K2PKG" | grep -v '^\.' | sort > "$WORK/k2.files"
bsdtar -tf "$K5PKG" | grep -v '^\.' | sort > "$WORK/k5.files"
# The lists sorted the way the files are (the same sort, whatever the locale).
icons() { local s; for s in 32x32 128x128 256x256 512x512; do printf 'usr/share/icons/hicolor/%s/apps/%s.png\n' "$s" "$1"; done; }
want_extra="$( { printf '%s\n' usr/bin/k5 usr/bin/k5-app usr/lib/k5/ usr/lib/k5/k2-floor-guard usr/share/applications/dev.k5.app.desktop \
    usr/share/libalpm/ usr/share/libalpm/hooks/ usr/share/libalpm/hooks/k5-k2-floor.hook usr/share/licenses/k5/ usr/share/licenses/k5/LICENSE.md; icons dev.k5.app; } | sort | tr '\n' ' ')"
want_gone="$( { printf '%s\n' usr/share/applications/k2.desktop usr/share/licenses/k2/ usr/share/licenses/k2/LICENSE.md; icons k2; } | sort | tr '\n' ' ')"
extra="$(comm -13 "$WORK/k2.files" "$WORK/k5.files" | tr '\n' ' ')"
[ "$extra" = "$want_extra" ] || fail "k5 adds files beyond its CLI name, launcher name, menu entry, icons, hook and licence folder: $extra (want $want_extra)"
gone="$(comm -23 "$WORK/k2.files" "$WORK/k5.files" | tr '\n' ' ')"
[ "$gone" = "$want_gone" ] || fail "k5 drops k2's paths: $gone (want $want_gone)"
ok "every k2 program path is in k5; k5 adds /usr/bin/k5, /usr/bin/k5-app, its menu entry and icons (dev.k5.app), hook and guard; K2's menu entry and icons go"

echo "== pacman in a scratch root =="
R="$WORK/root"
mkdir -p "$R"/{usr/bin,usr/lib,etc,tmp,var/lib/pacman,var/cache/pacman/pkg,home/u/.k2}
# The install file sends output to /dev/null: a user namespace can't make
# the device, so a plain file stands in (it only collects what is thrown away).
mkdir -p "$R/dev" && : > "$R/dev/null" && chmod 0666 "$R/dev/null"
ln -s usr/bin "$R/bin"; ln -s usr/lib "$R/lib"; ln -s usr/lib "$R/lib64"; ln -s lib "$R/usr/lib64"
cp /usr/bin/bash "$R/usr/bin/bash"; ln -s bash "$R/usr/bin/sh"
for l in $(ldd /usr/bin/bash | awk '/=>/ {print $3} /ld-linux/ {print $1}'); do cp -L "$l" "$R/usr/lib/"; done
cat > "$R/usr/bin/systemctl" <<'EOF'
#!/bin/sh
echo "systemctl $*" >> /systemctl.log
exit 0
EOF
chmod 0755 "$R/usr/bin/systemctl"
echo "agents and workspaces" > "$R/home/u/.k2/data"
mkdir -p "$WORK/repo" "$WORK/nohooks"
cat > "$WORK/pacman.conf" <<EOF
[options]
Architecture = auto
SigLevel = Never
LocalFileSigLevel = Never
[testrepo]
Server = file://$WORK/repo
EOF
pm() {
    unshare -r pacman --config "$WORK/pacman.conf" --root "$R" --dbpath "$R/var/lib/pacman" \
        --cachedir "$R/var/cache/pacman/pkg" --hookdir "$WORK/nohooks" --logfile "$WORK/pacman.log" \
        --noprogressbar "$@" >"$WORK/pm.out" 2>&1
}
q() { unshare -r pacman --root "$R" --dbpath "$R/var/lib/pacman" "$@" 2>/dev/null; }

pm -U --noconfirm "$K2PKG" || { cat "$WORK/pm.out" >&2; fail "pacman -U k2"; }
[ "$(q -Q | tr '\n' ' ')" = "k2 0.46.18-1 " ] || fail "installed: $(q -Q)"
[ ! -e "$R/systemctl.log" ] || fail "k2 ran systemctl: $(cat "$R/systemctl.log")"
ok "k2 0.46.18 installs, as today (nothing enabled)"

cp "$K5PKG" "$WORK/repo/"
repo-add -q "$WORK/repo/testrepo.db.tar.gz" "$WORK/repo/$(basename "$K5PKG")"
pm -Syu --noconfirm || { cat "$WORK/pm.out" >&2; fail "pacman -Syu with k5 in the repo"; }
[ "$(q -Q | tr '\n' ' ')" = "k5 0.47.0-1 " ] || fail "after -Syu: $(q -Q)"
grep -q "Replace k2 with testrepo/k5" "$WORK/pm.out" || fail "pacman didn't offer the replace: $(cat "$WORK/pm.out")"
q -Qlq k5 > "$WORK/k5.owned" || fail "pacman -Ql k5"
grep -q '/usr/bin/k2-daemon$' "$WORK/k5.owned" || fail "k5 doesn't own /usr/bin/k2-daemon: $(cat "$WORK/k5.owned")"
grep -q '/usr/lib/systemd/user/k2-daemon.service$' "$WORK/k5.owned" || fail "k5 doesn't own the unit"
grep -qx "ExecStart=/usr/bin/k2-daemon" "$R/usr/lib/systemd/user/k2-daemon.service" || fail "the unit's ExecStart changed"
grep -qx "Description=K5 daemon — AI workspace orchestration backend" "$R/usr/lib/systemd/user/k2-daemon.service" || fail "the unit's Description"
grep -qx "systemctl --global enable k2-daemon.service" "$R/systemctl.log" || fail "no global enable: $(cat "$R/systemctl.log" 2>/dev/null); pacman said: $(cat "$WORK/pm.out")"
[ "$(readlink "$R/usr/bin/k5")" = "k2" ] || fail "/usr/bin/k5 is not the CLI's second name"
D="$R/usr/share/applications/dev.k5.app.desktop"
grep -qx "Name=K5" "$D" && grep -qx "Exec=k5-app" "$D" && grep -qx "Icon=dev.k5.app" "$D" && grep -qx "StartupWMClass=k5-app" "$D" \
    || fail "the menu entry: $(cat "$D" 2>&1)"
[ ! -e "$R/usr/share/applications/k2.desktop" ] || fail "K2's menu entry is still there"
[ "$(readlink "$R/usr/bin/k5-app")" = "/usr/lib/k2/k2-gui" ] && [ -x "$R/usr/lib/k2/k2-gui" ] \
    || fail "/usr/bin/k5-app is not the GUI program: $(readlink "$R/usr/bin/k5-app" 2>&1)"
[ -f "$R/usr/share/icons/hicolor/128x128/apps/dev.k5.app.png" ] || fail "no dev.k5.app icon"
cmp -s "$R/usr/share/icons/hicolor/128x128/apps/dev.k5.app.png" "$ROOT/brand/k5/icons/128x128.png" \
    || fail "the dev.k5.app icon is not brand/k5's own ([look] icons)"
[ "$(cat "$R/home/u/.k2/data")" = "agents and workspaces" ] || fail "~/.k2 changed"
ok "pacman -Syu replaces k2 with k5: the files change owner, the unit is enabled for every user, k5 and the K5 launcher are there, ~/.k2 untouched"

if pm -U --noconfirm --ask 4 "$K2PKG"; then fail "pacman put k2 back over k5: $(cat "$WORK/pm.out")"; fi
grep -q "Refused" "$WORK/pm.out" || fail "the hook's reason isn't shown: $(cat "$WORK/pm.out")"
grep -q "pacman -R k5" "$WORK/pm.out" || fail "the refusal doesn't say how to go back: $(cat "$WORK/pm.out")"
[ "$(q -Q | tr '\n' ' ')" = "k5 0.47.0-1 " ] || fail "k5 was disturbed: $(q -Q)"
ok "the K2 floor: K5's hook stops pacman putting k2 back (conflict answered yes)"

: > "$R/systemctl.log"
pm -R --noconfirm k5 || { cat "$WORK/pm.out" >&2; fail "pacman -R k5"; }
[ -z "$(q -Q)" ] || fail "after -R: $(q -Q)"
[ ! -e "$R/usr/bin/k2-daemon" ] && [ ! -e "$R/usr/bin/k5" ] && [ ! -e "$R/usr/share/libalpm/hooks/k5-k2-floor.hook" ] || fail "k5's files left"
grep -qx "systemctl --global disable k2-daemon.service" "$R/systemctl.log" || fail "no global disable: $(cat "$R/systemctl.log")"
[ "$(cat "$R/home/u/.k2/data")" = "agents and workspaces" ] || fail "~/.k2 changed on remove"
ok "pacman -R k5: files, hook and the global enable gone, ~/.k2 kept"

echo "== pacman -U k5 over k2 (a downloaded package), and the floor's bite =="
pm -U --noconfirm "$K2PKG" || { cat "$WORK/pm.out" >&2; fail "pacman -U k2 again"; }
pm -U --noconfirm --ask 4 "$K5PKG" || { cat "$WORK/pm.out" >&2; fail "pacman -U k5 over k2"; }
[ "$(q -Q | tr '\n' ' ')" = "k5 0.47.0-1 " ] || fail "after -U k5: $(q -Q)"
ok "pacman -U k5 over k2 (conflict answered yes) replaces it"
rm "$R/usr/share/libalpm/hooks/k5-k2-floor.hook"
pm -U --noconfirm --ask 4 "$K2PKG" || { cat "$WORK/pm.out" >&2; fail "bite: without the hook pacman should put k2 back"; }
[ "$(q -Q | tr '\n' ' ')" = "k2 0.46.18-1 " ] || fail "bite: $(q -Q)"
ok "bite: without K5's hook, the same pacman -U puts k2 back (so the hook is what stops it)"

echo ""
echo "linux-brand-arch: $pass passed"
