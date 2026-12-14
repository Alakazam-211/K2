#!/usr/bin/env bash
# Arch/Omarchy whole-bundle packaging lock (O1–O27).
# Fail loud on this Mac — no Omarchy, no skip-if-missing.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ARCH="$ROOT/packaging/arch"

pass=0
fail=0

pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

need_file() {
    local path="$1" label="${2:-$1}"
    if [[ -f "$path" ]]; then
        pass "exists $label"
    else
        fail "exists $label" "missing $path"
    fi
}

contains() {
    local label="$1" file="$2" needle="$3"
    if [[ ! -f "$file" ]]; then
        fail "$label" "missing $file"
        return
    fi
    if grep -Fq -- "$needle" "$file"; then
        pass "$label"
    else
        fail "$label" "missing $(printf %q "$needle") in $file"
    fi
}

absent() {
    local label="$1" file="$2" needle="$3"
    if [[ ! -f "$file" ]]; then
        fail "$label" "missing $file"
        return
    fi
    if grep -Fq -- "$needle" "$file"; then
        fail "$label" "unexpected $(printf %q "$needle") in $file"
    else
        pass "$label"
    fi
}

# Comments may document a lock ("never --features airgap"). Code lines must not.
absent_code() {
    local label="$1" file="$2" needle="$3"
    if [[ ! -f "$file" ]]; then
        fail "$label" "missing $file"
        return
    fi
    if grep -vE '^\s*(#|$)' "$file" | grep -Fq -- "$needle"; then
        fail "$label" "unexpected $(printf %q "$needle") in non-comment lines of $file"
    else
        pass "$label"
    fi
}

matches() {
    local label="$1" file="$2" regex="$3"
    if [[ ! -f "$file" ]]; then
        fail "$label" "missing $file"
        return
    fi
    if grep -Eq -- "$regex" "$file"; then
        pass "$label"
    else
        fail "$label" "no match /$regex/ in $file"
    fi
}

echo "== Arch/Omarchy packaging lock =="

need_file "$ARCH/PKGBUILD" "packaging/arch/PKGBUILD"
need_file "$ARCH/k2-daemon.service" "packaging/arch/k2-daemon.service"
need_file "$ARCH/k2.desktop" "packaging/arch/k2.desktop"
need_file "$ARCH/k2.install" "packaging/arch/k2.install"
need_file "$ARCH/README.md" "packaging/arch/README.md"

# O4 / O24 — pkgname k2 (k2-bin is a later AUR rename, not this file)
matches "PKGBUILD pkgname=k2" "$ARCH/PKGBUILD" '^pkgname=k2$'
# LICENSE.md is MIT (SPDX id MIT); Arch uses SPDX ids and wants the text installed.
matches "PKGBUILD license MIT" "$ARCH/PKGBUILD" "license=\\('MIT'\\)"
matches "PKGBUILD installs LICENSE.md" "$ARCH/PKGBUILD" "usr/share/licenses/\\$\\{pkgname\\}/LICENSE.md"
matches "PKGBUILD arch x86_64 first" "$ARCH/PKGBUILD" "^arch=\\('x86_64'\\)"

# pkgver: release.sh does not bump the PKGBUILD, so the committed pkgver
# goes stale. build-release-pkg.sh rewrites it to the tree version before
# makepkg (a release candidate as x.y.zrcN: k2_arch_pkgver there).
# scripts/check-arch-pkgbuild.sh owns the full rule.
conf_ver="$(grep -m1 '"version"' "$ROOT/src-tauri/tauri.conf.json" | sed -E 's/.*"version": *"([^"]+)".*/\1/')"
pkg_ver="$(grep -E '^pkgver=' "$ARCH/PKGBUILD" | head -1 | cut -d= -f2)"
# shellcheck disable=SC2016
pkgver_rewrite='sed -i "s/^pkgver=.*/pkgver=${pkgver}/" "$pkgbuild"'
if [[ -n "$conf_ver" && "$pkg_ver" == "$conf_ver" ]]; then
    pass "PKGBUILD pkgver=$pkg_ver matches tauri.conf.json"
elif grep -Fq "$pkgver_rewrite" "$ARCH/build-release-pkg.sh"; then
    pass "PKGBUILD pkgver=$pkg_ver is rewritten to $conf_ver by build-release-pkg.sh"
else
    fail "PKGBUILD pkgver matches tauri.conf.json or is rewritten" "pkgver=$pkg_ver tauri=$conf_ver"
fi

# O19 depends until ldd — gtk3 not gtk4
for dep in webkit2gtk-4.1 gtk3 libayatana-appindicator librsvg libsecret openssl; do
    contains "PKGBUILD depends $dep" "$ARCH/PKGBUILD" "'$dep'"
done
absent "PKGBUILD does not depend gtk4" "$ARCH/PKGBUILD" "gtk4"

# O14 / O26 — PATH k2 is the CLI; GUI is k2-gui
matches "PKGBUILD writes the brand's shell copy" "$ARCH/PKGBUILD" 'bash scripts/brand/shell-copy.sh "\$\{srcdir\}/shell-cli"'
matches "PKGBUILD installs the shell copy as /usr/bin/k2" "$ARCH/PKGBUILD" 'shell-cli" "\$\{pkgdir\}/usr/bin/k2"'
matches "PKGBUILD installs /usr/bin/k2-gui" "$ARCH/PKGBUILD" '\$\{pkgdir\}/usr/bin/k2-gui"'
matches "PKGBUILD installs /usr/lib/k2/k2-gui" "$ARCH/PKGBUILD" '\$\{pkgdir\}/usr/lib/k2/k2-gui"'
# The k5 command's program beside the daemon, under its own name (off by
# default; never as k2 or k5: tests/packaging/k5_cli_shipped_off_by_default.sh).
matches "PKGBUILD installs /usr/bin/k5-cli beside the daemon" "$ARCH/PKGBUILD" 'release/k5-cli" "\$\{pkgdir\}/usr/bin/k5-cli"'
matches "desktop Exec=k2-gui" "$ARCH/k2.desktop" '^Exec=k2-gui$'
if [[ -f "$ARCH/k2.desktop" ]] && grep -Eq '^Exec=k2$' "$ARCH/k2.desktop"; then
    fail "desktop does not Exec=k2 as GUI" "Exec=k2 would steal the CLI name"
else
    pass "desktop does not Exec=k2 as GUI"
fi
matches "desktop is an Application" "$ARCH/k2.desktop" '^Type=Application$'

# O15 — user unit, exact Debian text, not k2so-daemon, not a system unit
contains "unit ExecStart=/usr/bin/k2-daemon" "$ARCH/k2-daemon.service" "ExecStart=/usr/bin/k2-daemon"
contains "unit WantedBy=default.target" "$ARCH/k2-daemon.service" "WantedBy=default.target"
contains "unit Restart=always" "$ARCH/k2-daemon.service" "Restart=always"
matches "unit OOMPolicy=continue (an OOM-killed agent must not stop the daemon)" "$ARCH/k2-daemon.service" '^OOMPolicy=continue$'
matches "unit RuntimeDirectory=k2 (the runtime dir is the unit's own)" "$ARCH/k2-daemon.service" '^RuntimeDirectory=k2$'
matches "unit RuntimeDirectoryPreserve=yes (frpc outlives a daemon stop)" "$ARCH/k2-daemon.service" '^RuntimeDirectoryPreserve=yes$'
contains "PKGBUILD installs user unit path" "$ARCH/PKGBUILD" '/usr/lib/systemd/user/k2-daemon.service'
contains "PKGBUILD installs home unit" "$ARCH/PKGBUILD" '/usr/lib/systemd/user/k2-daemon-home.service'
contains "unit requires home service" "$ARCH/k2-daemon.service" "Requires=k2-daemon-home.service"
contains "home unit creates ~/.k2" "$ARCH/k2-daemon-home.service" "ExecStart=/bin/mkdir -p %h/.k2"
absent "unit is not k2so-daemon" "$ARCH/k2-daemon.service" "k2so-daemon"
absent "PKGBUILD does not install a system unit" "$ARCH/PKGBUILD" "/usr/lib/systemd/system"
absent "PKGBUILD does not mention k2so-daemon as a unit" "$ARCH/PKGBUILD" "k2so-daemon.service"

if [[ -f "$ARCH/k2-daemon.service" && -f "$ROOT/scripts/package-daemon-deb.sh" ]]; then
    deb_unit="$(awk '
        /^cat > .* <<'\''UNIT'\''/ {p=1; next}
        /^UNIT$/ {p=0}
        p {print}
    ' "$ROOT/scripts/package-daemon-deb.sh")"
    arch_unit="$(cat "$ARCH/k2-daemon.service")"
    if [[ "$deb_unit" == "$arch_unit" ]]; then
        pass "unit text matches scripts/package-daemon-deb.sh"
    else
        fail "unit text matches scripts/package-daemon-deb.sh" "packaging/arch/k2-daemon.service diverged from the Debian UNIT heredoc"
    fi
fi

# O12 — not the air-gap SKU
absent_code "PKGBUILD does not enable airgap" "$ARCH/PKGBUILD" "--features airgap"
contains "PKGBUILD comments airgap out" "$ARCH/PKGBUILD" "airgap"
contains "README air-gap SKU is not this package" "$ARCH/README.md" "Air-gap"

# O17 — no debtap
absent_code "PKGBUILD does not debtap" "$ARCH/PKGBUILD" "debtap"
contains "README does not debtap GH deb" "$ARCH/README.md" "debtap"

# The Arch host builds; release.sh only uploads. PKGBUILD does not call it.
absent_code "PKGBUILD does not call release.sh" "$ARCH/PKGBUILD" "release.sh"
contains "README Mac does not compile the GUI" "$ARCH/README.md" "The Mac does not compile the GUI"
contains "README stages the pacman package for release.sh" "$ARCH/README.md" "release.sh"

# O18 — pacman owns bins; no GH swap / k2 update overwrite
contains "README upgrade via pacman/AUR" "$ARCH/README.md" "k2 update"
contains ".install warns against k2 update" "$ARCH/k2.install" "k2 update"

# makepkg writes src/ and pkg/ inside packaging/arch, which is inside the
# tree prepare() tars. Exclude them or the tar walks into its own output.
contains "PKGBUILD excludes makepkg src" "$ARCH/PKGBUILD" "--exclude='./packaging/arch/src'"
contains "PKGBUILD excludes makepkg pkg" "$ARCH/PKGBUILD" "--exclude='./packaging/arch/pkg'"
contains "PKGBUILD excludes finished package" "$ARCH/PKGBUILD" "--exclude='./packaging/arch/k2-*.pkg.tar.zst'"

# O22 — packaged install is the install; pacman -R does not wipe ~/.k2
contains ".install says do not run k2 daemon install" "$ARCH/k2.install" "k2 daemon install"
absent ".install does not rm ~/.k2" "$ARCH/k2.install" "rm -rf"
# shellcheck disable=SC2088 # literal text in the install message
contains ".install leaves ~/.k2 on remove" "$ARCH/k2.install" "~/.k2"
contains "README pacman -R leaves ~/.k2" "$ARCH/README.md" "pacman -R"

# Heartbeat S2 (W5) — the root hooks grant the wake alarm capability on
# install AND upgrade (pacman drops file caps when it replaces the binary).
contains ".install sets cap_wake_alarm" "$ARCH/k2.install" "setcap cap_wake_alarm+ep /usr/bin/k2-daemon"
if [ "$(grep -c '^    _k2_wake_cap$' "$ARCH/k2.install")" = "2" ]; then
    pass ".install applies the wake cap in post_install and post_upgrade"
else
    fail ".install applies the wake cap in post_install and post_upgrade" "expected two _k2_wake_cap calls"
fi
contains "PKGBUILD depends on libcap (setcap)" "$ARCH/PKGBUILD" "'libcap'"

# O25 — OAuth bake, no secrets in git
contains "PKGBUILD sources require-mail-oauth-build-env.sh" "$ARCH/PKGBUILD" "require-mail-oauth-build-env.sh"
contains "PKGBUILD comments k2-bin pre-baked daemon" "$ARCH/PKGBUILD" "k2-bin"
if grep -Eiq 'K2_GMAIL_CLIENT_(ID|SECRET)=[A-Za-z0-9._-]{8,}' "$ARCH/PKGBUILD" "$ARCH/README.md" "$ARCH/k2.install" "$ARCH/k2.desktop" "$ARCH/k2-daemon.service"; then
    fail "no Gmail OAuth secrets in packaging files" "looks like a real client id/secret assignment"
else
    pass "no Gmail OAuth secrets in packaging files"
fi
if grep -Fq 'REPLACE_ME.apps.googleusercontent.com' "$ARCH/PKGBUILD"; then
    fail "PKGBUILD does not embed REPLACE_ME client" "placeholder client id in PKGBUILD"
else
    pass "PKGBUILD does not embed REPLACE_ME client"
fi

# O16 — smoke must not require k2 daemon status
contains "README does not smoke k2 daemon status" "$ARCH/README.md" "k2 daemon status"

# O1 — whole bundle
contains "README whole bundle GUI" "$ARCH/README.md" "GUI"
contains "PKGBUILD installs k2-daemon" "$ARCH/PKGBUILD" 'k2-daemon'

# O23 — no WEBKIT env hacks
absent "PKGBUILD no WEBKIT_ env" "$ARCH/PKGBUILD" "WEBKIT_"
absent "desktop no WEBKIT_ env" "$ARCH/k2.desktop" "WEBKIT_"

echo
if [[ "$fail" -ne 0 ]]; then
    echo "FAIL: $fail  PASS: $pass" >&2
    exit 1
fi
echo "PASS: $pass"
exit 0
