#!/usr/bin/env python3
"""The Linux packages for a brand (k5 debut readiness C7).

The packages in this repo are brand k2's: packaging/arch (pkgname k2) and
scripts/package-daemon-deb.sh (Package: k2-daemon). This makes the same
packages for the build's brand (K2_BRAND_DIR, else brand/k2), from those
files, so there is one source:

  python3 -I packaging/linux-brand.py id
      print the brand's id (k2, k5, xy).
  python3 -I packaging/linux-brand.py arch [--out DIR]
      write the Arch package folder (PKGBUILD and its sources) to DIR,
      default dist/arch-<id>. DIR must sit two folders below the repo root
      (the PKGBUILD finds the tree at ../..), and dist/ is never copied
      into the package. Build it there: cd DIR && makepkg.
  python3 -I packaging/linux-brand.py deb PKGROOT
      rebrand a daemon .deb root that scripts/package-daemon-deb.sh staged
      (DEBIAN/control, the units' text, the maintainer scripts), and print
      the package's name. That script calls it only for a brand other than
      k2.
  python3 -I packaging/linux-brand.py tauri-linux
      print the Tauri config overlay for the app's deb and rpm (the
      package relations below); {} for brand k2.

For brand k2 every output is today's, byte for byte (arch writes the
committed files; tests/packaging/linux-brand.sh compares them). Nothing in
it changes a K2 user's package.

For another brand (k5), what changes and what doesn't. Units, paths, users
and program names inside the package stay (Rosson's ruling: Linux unit and
user names stay; the plan's Phase 6: "units, paths and users inside the
packages do not change"; shipped code reads /usr/bin/k2-daemon,
/usr/lib/k2/k2-gui, k2-daemon.service):
  - The package's name is the brand's command name (k5; the daemon deb
    k5-daemon). It provides, replaces and conflicts with K2's (k2,
    k2-daemon), so pacman -Syu and apt move a K2 install over: the files
    (the same paths) change owner, nothing is orphaned.
  - The .desktop entry and the units' descriptions carry the brand's
    product name and site; the CLI gets the brand's command as a second
    name (/usr/bin/k5 -> k2).
  - The unit swap (design note, Amendment 4.6; names kept). K2's unit file
    k2-daemon.service is replaced by K5's at the same name, so a user's
    own enable link keeps working. The package's install step then
    (1) enables the unit for every user (systemctl --global enable), so a
    headless box or a reboot before the first app launch still starts the
    K5 daemon. Its home is k2_client::k5_bridge::home_choice's: beside
    K2's ~/.k2 it moves nothing without K2's switch. On a server (no
    desktop app of K2 or K5, no display, and K2's server unit or no display
    manager: k5_bridge::server_home) it keeps ~/.k2 as its home in place,
    never moved or linked, and records that once; where K5's app is
    installed it starts nothing (exit 77) until the app's first screen
    (Switch from K2, or Start fresh). And (2) for
    each user whose k2-daemon.service is ACTIVE (a stopped one is never
    started), moves it onto the new binary: a reload where the unit has
    the hand-off drop-in (the new binary takes over; if it can't start,
    K2's daemon keeps serving); without it nothing is restarted (K2's
    daemon keeps serving from memory, K5's starts at the next login or
    reboot, and a line gives the command to switch now); each step is
    logged to the install output and the
    journal, and a failure gets its own line (K2's ruling, 11-24).
    KillMode=process keeps the agents. On removal the global enable goes;
    ~/.k2 (and ~/.k5) are left alone.
  - The K2 floor. Once K5 has moved the home, a K2 daemon older than the
    bridge can't read the move marker and would run on K5's data. Every
    K2 package is at or below the bridge, so while K5 is installed no K2
    package goes back in over it: pacman runs K5's hook before any
    transaction that installs k2 or k2-bin and stops it (AbortOnFail);
    dpkg refuses k2-daemon by Conflicts, and apt removes k5-daemon only on
    an explicit yes. Going back is a deliberate pacman -R k5 / apt remove
    first. The bridge version comes from brand/k2-bridge-version.txt.

The brand file is read with tomllib (python 3.11+), the same fields
scripts/brand-values.mjs reads; anything missing falls back to brand/k2's
value, as crates/k2-brand does.
"""

import hashlib
import json
import os
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ARCH = ROOT / "packaging" / "arch"
DEFAULT_BRAND = "brand/k2"
# The bridge: the last K2 release (the 0.46.x that reads the K5 move
# marker). No K2 package goes in over K5 (all are at or below it). Read
# from its one place, brand/k2-bridge-version.txt.
BRIDGE_FILE = ROOT / "brand" / "k2-bridge-version.txt"


def bridge_version(path=BRIDGE_FILE):
    try:
        lines = [l.strip() for l in path.read_text().splitlines()]
    except OSError as e:
        fail(f"{path}: {e}")
    vals = [l for l in lines if l and not l.startswith("#")]
    if len(vals) != 1 or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", vals[0]):
        fail(f"{path}: want one x.y.z line, found {vals!r}")
    return vals[0]
# Brands that rename our own product (they ship K2's update keys:
# scripts/brand-values.mjs OWN_KEY_BRANDS): their packages take K2's place.
OWN_RENAMES = {"k5"}


def fail(msg):
    print(f"linux-brand: {msg}", file=sys.stderr)
    sys.exit(1)


def brand_dir(env=os.environ):
    d = env.get("K2_BRAND_DIR") or DEFAULT_BRAND
    p = Path(d)
    return p if p.is_absolute() else ROOT / p


def read_toml(path):
    try:
        with open(path, "rb") as f:
            return tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        fail(f"{path}: {e}")


class Brand:
    def __init__(self, folder):
        self.folder = folder
        mine = read_toml(folder / "brand.toml")
        base = read_toml(ROOT / DEFAULT_BRAND / "brand.toml")

        def get(table, key):
            v = mine.get(table, {}).get(key)
            if v is None:
                v = base.get(table, {}).get(key)
            if not isinstance(v, str) or not v:
                fail(f"{folder}/brand.toml: [{table}] {key} is missing or empty")
            return v

        self.id = mine.get("id") or fail(f"{folder}/brand.toml: no id")
        self.product = get("names", "product")
        self.company = get("names", "company")
        self.cli = get("cli", "name")
        self.desktop_id = get("package", "desktop_id")
        self.gui_binary = get("package", "gui_binary")
        self.site = get("links", "site")
        self.support_email = get("links", "support_email")
        # [look] icons: the brand's own app icons folder, never inherited
        # (brand/k2 has none: the app's own, src-tauri/icons). The same
        # rule as scripts/brand-values.mjs: inside the brand folder.
        icons = mine.get("look", {}).get("icons")
        if icons is not None:
            parts = icons.split("/") if isinstance(icons, str) else []
            if (not parts or icons.startswith("/") or "\\" in icons
                    or any(x in ("", ".", "..") for x in parts)):
                fail(f"{folder}/brand.toml: [look] icons {icons!r} must be a path inside the brand folder")
        self.icons = icons
        # K2's own names, from brand/k2 (the package this one replaces).
        self.k2_cli = base["cli"]["name"]
        self.k2_product = base["names"]["product"]
        self.k2_site = base["links"]["site"]
        # K2's packaging/arch and package-daemon-deb.sh carry brand/k2's own
        # support address in their Maintainer lines (hello@alakazamlabs.com
        # since ae7ed60423); read it, never spell it here.
        self.k2_support_email = base["links"]["support_email"]
        self.k2_gui_binary = base["package"]["gui_binary"]
        if not re.fullmatch(r"[a-z][a-z0-9]{1,11}", self.cli):
            fail(f"[cli] name {self.cli!r} is not a package name")

    @property
    def is_k2(self):
        return self.id == "k2"

    @property
    def takes_k2s_place(self):
        return self.id in OWN_RENAMES


def sub1(text, old, new, what):
    """Replace exactly one occurrence, or stop: a template drifted."""
    n = text.count(old)
    if n != 1:
        fail(f"{what}: expected one {old!r}, found {n} (packaging/arch changed: update linux-brand.py)")
    return text.replace(old, new)


# ── Arch ────────────────────────────────────────────────────────────────

INSTALL_TEMPLATE = r'''# @PKG@.install — pacman install hooks for @PRODUCT@ on Arch / Omarchy.
# Made by packaging/linux-brand.py from packaging/arch/k2.install (brand
# @ID@). The packaged files ARE the install (O22). Never wipe ~/.k2: that
# directory is user data, not package state.
#
# This package takes @K2PRODUCT@'s place (provides/replaces/conflicts @K2PKG@).
# The unit keeps its name, k2-daemon.service: pacman hands @K2PRODUCT@'s unit
# file over to this package, so a user's own enable link keeps working.

# Heartbeat S2 (W5): the wake alarm capability, as packaging/arch/k2.install.
_k2_wake_cap() {
    if command -v setcap >/dev/null 2>&1; then
        if setcap cap_wake_alarm+ep /usr/bin/k2-daemon; then
            echo "@PRODUCT@: wake alarm capability set on /usr/bin/k2-daemon (heartbeats can wake this computer)."
        else
            echo "@PRODUCT@: could not set cap_wake_alarm on /usr/bin/k2-daemon; heartbeats will not wake this computer."
        fi
    else
        echo "@PRODUCT@: setcap not found (package libcap); heartbeats will not wake this computer."
    fi
}

# The users whose systemd manager runs now (one name per line).
_k5_running_users() {
    local d uid name
    for d in /run/user/[0-9]*; do
        [ -d "$d/systemd" ] || continue
        uid="${d##*/}"
        name="$(getent passwd "$uid" 2>/dev/null | cut -d: -f1)"
        [ -n "$name" ] && echo "$name"
    done
}

# The unit swap, on install (a fresh one, or this package replacing
# @K2PRODUCT@'s): every user gets the unit, so a headless box, or a reboot
# before the app is opened, still starts the new daemon (on a server it
# keeps ~/.k2 in place; beside K5's app it waits for the app's first
# screen; it never moves K2's home without K2's switch). Then the restart.
# Best effort: never fails the transaction.
_k5_unit_swap() {
    command -v systemctl >/dev/null 2>&1 || {
        echo "@PRODUCT@: systemctl not found; enable the user unit yourself: systemctl --user enable --now k2-daemon"
        return 0
    }
    if systemctl --global enable k2-daemon.service >/dev/null 2>&1; then
        echo "@PRODUCT@: k2-daemon.service is enabled for every user (it starts at login; headless boxes: loginctl enable-linger <user>)."
    else
        echo "@PRODUCT@: could not enable k2-daemon.service for every user; enable it yourself: systemctl --user enable --now k2-daemon"
    fi
    _k5_restart_running
}

# A running k2-daemon.service is restarted onto the new binary: the old
# daemon (running from the replaced file) stops, the new one starts
# (KillMode=process: the agents stay). On install and on every upgrade.
_k5_restart_running() {
    local u
    command -v systemctl >/dev/null 2>&1 || return 0
    for u in $(_k5_running_users); do
        _k5_restart_one "$u"
    done
}

@RESTART@

post_install() {
    _k2_wake_cap
    _k5_unit_swap
    echo "@PRODUCT@: /usr/bin/@CLI@ (and /usr/bin/@K2PKG@) is the CLI; the GUI is /usr/bin/@GUI@ (desktop launcher)."
    echo "    Upgrade via pacman. Do not use '@CLI@ update' or a GitHub daemon swap."
}

post_upgrade() {
    _k2_wake_cap
    _k5_restart_running
}

pre_remove() {
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --global disable k2-daemon.service >/dev/null 2>&1 || true
    fi
}

post_remove() {
    echo "@PRODUCT@: binaries and the user unit were removed."
    echo "    User data in ~/.k2 was left in place. Delete it yourself for a full wipe."
}
'''

HOOK_TEMPLATE = '''# @PKG@: no @K2PRODUCT@ package goes in over @PRODUCT@ (packaging/linux-brand.py).
# Once @PRODUCT@ has moved the home, a @K2PRODUCT@ daemon older than the bridge
# (@FLOOR@) can't read the move marker; every @K2PRODUCT@ package is at or below it.
[Trigger]
Operation = Install
Operation = Upgrade
Type = Package
Target = @K2PKG@
Target = @K2PKG@-bin

[Action]
Description = @PRODUCT@ is installed: refusing a @K2PRODUCT@ package over it...
When = PreTransaction
Exec = /usr/lib/@PKG@/k2-floor-guard
AbortOnFail
NeedsTargets
'''

GUARD_TEMPLATE = '''#!/bin/sh
# @PKG@'s K2 floor (packaging/linux-brand.py): pacman runs this before a
# transaction that installs @K2PKG@ or @K2PKG@-bin while @PKG@ is installed
# (the hook's targets come on stdin) and stops it.
names=""
while read -r t; do
    names="$names $t"
done
[ -n "$names" ] || exit 0
echo "@PRODUCT@ took @K2PRODUCT@'s place on this computer, and may have moved its home." >&2
echo "A @K2PRODUCT@ package (${names# }) would put back a daemon at or below @FLOOR@ (the last @K2PRODUCT@)," >&2
echo "which can't read @PRODUCT@'s move and would run on its data. Refused." >&2
echo "To go back on purpose, remove @PRODUCT@ first: pacman -R @PKG@" >&2
exit 1
'''


def fill(template, b, pkg):
    out = template.replace("@RESTART@", RESTART_SH)
    for k, v in {
        "@PKG@": pkg,
        "@PRODUCT@": b.product,
        "@ID@": b.id,
        "@CLI@": b.cli,
        "@GUI@": b.gui_binary,
        "@K2PKG@": b.k2_cli,
        "@K2PRODUCT@": b.k2_product,
        "@FLOOR@": bridge_version(),
        "@LOGS@": own_log_dir(b).removeprefix("%h/"),
    }.items():
        out = out.replace(k, v)
    return out


# Where a brand that takes K2's place logs: outside both homes, as on a Mac
# (k2_client::wake::linux_log_dir_in, which reads them). systemd opens the
# files before the daemon runs: in ~/.k2 they made that folder on a computer
# that never had K2, and the daemon took it for K2's home and stayed stopped;
# beside K2 they were written into K2's home.
def own_log_dir(b):
    return f"%h/.local/state/{b.desktop_id}"


def brand_unit(text, b, what):
    """The units' text a person reads: the product's name and site, and for
    a brand that takes K2's place its own log files. Unit names, ExecStart,
    other paths and the runtime dir stay."""
    if b.takes_k2s_place:
        for s in ("stdout", "stderr"):
            text = sub1(text, f"append:%h/.k2/daemon.{s}.log\n", f"append:{own_log_dir(b)}/logs/daemon.{s}.log\n", what)
    text = sub1(text, f"Documentation={b.k2_site}", f"Documentation={b.site}", what)
    text = text.replace(f"Description={b.k2_product} daemon", f"Description={b.product} daemon")
    text = text.replace(f"for the {b.k2_product} daemon logs", f"for the {b.product} daemon logs")
    return text


def brand_home_unit(text, b, what):
    if b.takes_k2s_place:
        # The same unit name (the daemon's unit requires it); it makes the
        # log folder only, never a home.
        d = own_log_dir(b)
        return f"""# Creates {b.product}'s log folder before k2-daemon.service opens its files
# there. It makes no home: the daemon does, where its home is.
[Unit]
Description=Create the {b.product} daemon's log folder
Before=k2-daemon.service

[Service]
Type=oneshot
ExecStart=/bin/mkdir -p -m 0700 {d} {d}/logs
RemainAfterExit=yes
"""
    return sub1(text, f"for the {b.k2_product} daemon logs", f"for the {b.product} daemon logs", what)


def arch_files(b):
    """{file name: text} of the Arch package folder for brand b."""
    names = ["PKGBUILD", "k2-daemon.service", "k2-daemon-home.service", "k2.desktop", "k2.install"]
    src = {n: (ARCH / n).read_text() for n in names}
    if b.is_k2:
        return src
    pkg = b.cli
    desktop = f"{b.desktop_id}.desktop"
    out = {
        "k2-daemon.service": brand_unit(src["k2-daemon.service"], b, "k2-daemon.service"),
        "k2-daemon-home.service": brand_home_unit(src["k2-daemon-home.service"], b, "k2-daemon-home.service"),
    }
    d = src["k2.desktop"]
    d = sub1(d, f"Name={b.k2_product}\n", f"Name={b.product}\n", "k2.desktop")
    d = sub1(d, "Exec=k2-gui\n", f"Exec={b.gui_binary}\n", "k2.desktop")
    d = sub1(d, "Icon=k2\n", f"Icon={b.desktop_id}\n", "k2.desktop")
    d = sub1(d, "StartupWMClass=k2-gui\n", f"StartupWMClass={b.gui_binary}\n", "k2.desktop")
    out[desktop] = d

    p = src["PKGBUILD"]
    w = "PKGBUILD"
    p = sub1(p, f"# Maintainer: Alakazam Labs <{b.k2_support_email}>\n",
             f"# Maintainer: Alakazam Labs <{b.support_email}>\n"
             f"# Made by packaging/linux-brand.py from packaging/arch/PKGBUILD (brand {b.id}).\n", w)
    p = sub1(p, "\npkgname=k2\n", f"\npkgname={pkg}\n", w)
    # The tree's version (the committed pkgver is stale until
    # build-release-pkg.sh rewrites it; provides= reads pkgver where it
    # stands, so it must be right here).
    conf = ROOT / "src-tauri" / "tauri.conf.json"
    try:
        tree_ver = json.loads(conf.read_text())["version"]
    except (OSError, ValueError, KeyError) as e:
        fail(f"{conf}: no version ({e})")
    # A release candidate x.y.z-rc.N is pkgver x.y.zrcN (no '-' in a pkgver;
    # vercmp sorts it below x.y.z), as build-release-pkg.sh's k2_arch_pkgver.
    m = re.fullmatch(r"([0-9]+\.[0-9]+\.[0-9]+)-rc\.([1-9][0-9]*)", tree_ver)
    if m:
        tree_ver = f"{m.group(1)}rc{m.group(2)}"
    p = re.sub(r"(?m)^pkgver=.*$", f"pkgver={tree_ver}", p, count=1)
    p = sub1(p, '\nurl="https://k2.dev"\n', f'\nurl="{b.site}"\n', w)
    # The build is the brand's (0.47.0): every crate reads the brand from
    # K2_BRAND_DIR (crates/k2-brand), and the app gets the brand's Tauri
    # overlay (its name, ids, update feed, icons: scripts/brand-values.mjs
    # tauri), as the Mac release build passes it. The copied tree holds
    # brand/<id>, so the brand is ours there as here.
    p = sub1(p, "    bunx tauri build --no-bundle\n",
             f'    export K2_BRAND_DIR="brand/{b.id}"\n'
             f'    bun scripts/brand-values.mjs tauri --out "${{srcdir}}/tauri.brand.json"\n'
             f'    bunx tauri build --no-bundle --config "${{srcdir}}/tauri.brand.json" --config src-tauri/tauri.linux.conf.json\n', w)
    # (tauri.linux.conf.json last again: the overlay's app.windows would
    # otherwise replace Linux's frameless window, a merge patch replacing
    # arrays whole.)
    if b.takes_k2s_place:
        rel = (f"# {b.product} takes {b.k2_product}'s place: the same files change owner.\n"
               f"provides=(\"{b.k2_cli}=${{pkgver}}\")\n"
               f"replaces=('{b.k2_cli}' '{b.k2_cli}-bin')\n"
               f"conflicts=('{b.k2_cli}' '{b.k2_cli}-bin')\n")
    else:
        # Another product with the same file paths: never both.
        rel = f"conflicts=('{b.k2_cli}' '{b.k2_cli}-bin')\n"
    p = sub1(p, "\ninstall=k2.install\n", f"\n{rel}install={pkg}.install\n", w)
    extra_src = f"    '{desktop}'\n    '{pkg}.install'\n"
    sums = "    'SKIP'\n    'SKIP'\n"
    if b.takes_k2s_place:
        extra_src += f"    '{pkg}-k2-floor.hook'\n    'k2-floor-guard'\n"
        sums += "    'SKIP'\n    'SKIP'\n"
    p = sub1(p, "    'k2.desktop'\n    'k2.install'\n)", extra_src + ")", w)
    p = sub1(p, "sha256sums=(\n    'SKIP'\n    'SKIP'\n    'SKIP'\n    'SKIP'\n)",
             "sha256sums=(\n    'SKIP'\n    'SKIP'\n" + sums + ")", w)
    p = sub1(p, 'install -Dm644 "${srcdir}/k2.desktop" \\\n        "${pkgdir}/usr/share/applications/k2.desktop"\n',
             f'install -Dm644 "${{srcdir}}/{desktop}" \\\n        "${{pkgdir}}/usr/share/applications/{desktop}"\n', w)
    for size in ("32x32", "128x128", "256x256", "512x512"):
        p = sub1(p, f'"${{pkgdir}}/usr/share/icons/hicolor/{size}/apps/k2.png"',
                 f'"${{pkgdir}}/usr/share/icons/hicolor/{size}/apps/{b.desktop_id}.png"', w)
        # The art: the brand's own app icons ([look] icons, the same files
        # its Tauri overlay's bundle.icon names), never K2's src-tauri/icons.
        # A brand without the field keeps the app's own.
        if b.icons:
            f = b.folder / b.icons / f"{size}.png"
            if not f.is_file():
                fail(f"{b.folder}/brand.toml: [look] icons {b.icons!r} has no {size}.png (the hicolor icon)")
            p = sub1(p, f'"${{tree}}/src-tauri/icons/{size}.png"',
                     f'"${{tree}}/brand/{b.id}/{b.icons}/{size}.png"', w)
    # The brand's command beside K2's (the same script).
    tail = f'    ln -s k2 "${{pkgdir}}/usr/bin/{pkg}"\n'
    # The brand's launcher name (its .desktop file's Exec= and
    # StartupWMClass=, brand [package] gui_binary): the same GUI program
    # under the brand's name, so the menu entry runs and the window matches
    # (GTK names the window after the program name it was started as).
    if b.gui_binary != b.k2_gui_binary:
        tail += f'    ln -s /usr/lib/{b.k2_cli}/{b.k2_gui_binary} "${{pkgdir}}/usr/bin/{b.gui_binary}"\n'
    if b.takes_k2s_place:
        tail += (f'    install -Dm644 "${{srcdir}}/{pkg}-k2-floor.hook" \\\n'
                 f'        "${{pkgdir}}/usr/share/libalpm/hooks/{pkg}-k2-floor.hook"\n'
                 f'    install -Dm755 "${{srcdir}}/k2-floor-guard" \\\n'
                 f'        "${{pkgdir}}/usr/lib/{pkg}/k2-floor-guard"\n')
    p = sub1(p, '\n    install -Dm644 "${tree}/LICENSE.md" \\\n',
             "\n" + tail + '\n    install -Dm644 "${tree}/LICENSE.md" \\\n', w)
    out["PKGBUILD"] = p
    out[f"{pkg}.install"] = fill(INSTALL_TEMPLATE, b, pkg)
    if b.takes_k2s_place:
        out[f"{pkg}-k2-floor.hook"] = fill(HOOK_TEMPLATE, b, pkg)
        out["k2-floor-guard"] = fill(GUARD_TEMPLATE, b, pkg)
    return out


def write_arch(b, out):
    if out.resolve().parent.parent != ROOT:
        fail(f"--out {out} must be two folders below the repo root (the PKGBUILD finds the tree at ../..)")
    out.mkdir(parents=True, exist_ok=True)
    for name, text in arch_files(b).items():
        f = out / name
        f.write_text(text)
        f.chmod(0o755 if name == "k2-floor-guard" else 0o644)
    print(out)


# ── Debian (the daemon .deb) ────────────────────────────────────────────

POSTINST = '''#!/bin/sh
# @PKG@-daemon postinst (packaging/linux-brand.py): the unit swap, as the
# Arch package's. Respects DPKG_ROOT. Best effort: never fails the install.
set -e

@RESTART@

if [ "$1" = "configure" ] && command -v systemctl >/dev/null 2>&1; then
    systemctl --root="${DPKG_ROOT:-/}" --global enable k2-daemon.service >/dev/null 2>&1 \\
        || echo "@PRODUCT@: could not enable k2-daemon.service for every user; enable it yourself: systemctl --user enable --now k2-daemon"
    if [ -z "${DPKG_ROOT:-}" ]; then
        for d in /run/user/[0-9]*; do
            [ -d "$d/systemd" ] || continue
            u="$(getent passwd "${d##*/}" 2>/dev/null | cut -d: -f1)"
            [ -n "$u" ] || continue
            _k5_restart_one "$u"
        done
    fi
fi
exit 0
'''

# One user's daemon onto the new binary (K2's ruling, 11-24): only an
# ACTIVE k2-daemon.service is touched, a stopped one is never started;
# every step is logged (install output and the journal); a user whose
# move fails gets a line saying so. Shared by the Arch install file and the
# deb postinst (POSIX sh).
RESTART_SH = r'''# _k5_log <text>: a line in the install output and in the journal.
_k5_log() {
    echo "@PRODUCT@: $*"
    if command -v logger >/dev/null 2>&1; then logger -t @PKG@-package -- "$*" 2>/dev/null || true; fi
    return 0
}

# _k5_restart_one <user>: move that user's running daemon onto the new
# binary. With the hand-off drop-in (the unit can reload) it is a reload:
# the new binary takes the daemon over, and if it can't start, the old
# (K2) daemon keeps serving. Without it nothing is restarted (a restart
# stops K2's daemon first, and its program is already replaced): the old
# daemon keeps serving from memory, the new one starts at the next login
# or reboot, and the line says how to switch now. Nothing stays down.
_k5_restart_one() {
    _u="$1"
    systemctl --user -M "$_u@" daemon-reload >/dev/null 2>&1 || true
    # The unit's log folder: systemd opens the files before the daemon runs,
    # and k2-daemon-home.service already ran at this login with the older
    # package's text, so a restart alone would find no folder.
    _h="$(getent passwd "$_u" 2>/dev/null | cut -d: -f6)"
    if [ -n "$_h" ] && [ -d "$_h" ]; then
        runuser -u "$_u" -- mkdir -p -m 0700 "$_h/@LOGS@" "$_h/@LOGS@/logs" \
            || _k5_log "could not make $_h/@LOGS@/logs for the daemon of $_u; make it before a restart"
    fi
    if ! systemctl --user -M "$_u@" is-active --quiet k2-daemon.service 2>/dev/null; then
        _k5_log "the daemon of $_u is not running; left as it is"
        return 0
    fi
    if [ "$(systemctl --user -M "$_u@" show -p CanReload --value k2-daemon.service 2>/dev/null)" = "yes" ]; then
        if systemctl --user -M "$_u@" reload k2-daemon.service >/dev/null 2>&1; then
            _k5_log "handed the daemon of $_u over to the new binary (systemctl reload)"
        else
            _k5_log "could not hand the daemon of $_u over; it keeps running the old one until they run: systemctl --user restart k2-daemon"
        fi
        return 0
    fi
    _k5_log "the daemon of $_u keeps running the old program (its unit can't hand over); the new one starts at their next login or reboot, or now with: systemctl --user restart k2-daemon"
    return 0
}'''

POSTRM = '''#!/bin/sh
# @PKG@-daemon postrm (packaging/linux-brand.py): the global enable goes on
# remove; ~/.k2 is user data and stays.
set -e
case "$1" in
    remove|purge)
        if command -v systemctl >/dev/null 2>&1; then
            systemctl --root="${DPKG_ROOT:-/}" --global disable k2-daemon.service >/dev/null 2>&1 || true
        fi
        ;;
esac
exit 0
'''


# ── Omarchy (the -bin recipe for omacom/omarchy-pkgs) ──────────────────

OMARCHY = ROOT / "packaging" / "omarchy" / "k2-bin"
# The releases a brand's recipe follows: 0.47.0 and above (K5; K2's last
# release is 0.46.20, and k2-bin's watch stops there).
OMARCHY_PATTERN_FROM_0470 = r"v(?P<version>0\.(?:4[7-9]|[5-9][0-9]|[1-9][0-9]{2,})\.[0-9]+|[1-9][0-9]*\.[0-9]+\.[0-9]+)"


def omarchy_files(b, version, pkg_sha256):
    """{relative path: text} of the brand's <cli>-bin recipe at version,
    whose package (<cli>-<version>-x86_64.pkg.tar.zst, the release's) has
    sha256 pkg_sha256: packaging/omarchy/k2-bin rewritten. The recipe
    unpacks our package as k2-bin does; its install file is the brand's
    Arch install file (the same hooks the package carries)."""
    if b.is_k2:
        fail("omarchy: brand k2's recipe is packaging/omarchy/k2-bin itself")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or not re.fullmatch(OMARCHY_PATTERN_FROM_0470, "v" + version):
        fail(f"omarchy: version {version!r} is not a release this brand's recipe follows (0.47.0 and above)")
    if not re.fullmatch(r"[0-9a-f]{64}", pkg_sha256):
        fail("omarchy: --sha256 must be the release package's sha256 (64 lowercase hex)")
    pkg = b.cli
    name = f"{pkg}-bin"
    install = arch_files(b)[f"{pkg}.install"]
    install_sha = hashlib.sha256(install.encode()).hexdigest()
    p = (OMARCHY / "PKGBUILD").read_text()
    w = "omarchy PKGBUILD"
    p = sub1(p, "\npkgname=k2-bin\n", f"\npkgname={name}\n", w)
    p = re.sub(r"(?m)^pkgver=.*$", f"pkgver={version}", p, count=1)
    p = sub1(p, f'\nurl="https://k2.dev"\n', f'\nurl="{b.site}"\n', w)
    if b.takes_k2s_place:
        p = sub1(p, '\nprovides=("${_pkgname}=${pkgver}")\nconflicts=("${_pkgname}")\n',
                 f'\n# {b.product} takes {b.k2_product}\'s place (packaging/linux-brand.py).\n'
                 f'provides=("${{_pkgname}}=${{pkgver}}" "{b.k2_cli}=${{pkgver}}")\n'
                 f"conflicts=(\"${{_pkgname}}\" '{b.k2_cli}' '{b.k2_cli}-bin')\n"
                 f"replaces=('{b.k2_cli}' '{b.k2_cli}-bin')\n", w)
    else:
        p = sub1(p, '\nconflicts=("${_pkgname}")\n', f"\nconflicts=(\"${{_pkgname}}\" '{b.k2_cli}' '{b.k2_cli}-bin')\n", w)
    p = re.sub(r"sha256sums=\('[0-9a-f]{64}'\n            '[0-9a-f]{64}'\)",
               f"sha256sums=('{pkg_sha256}'\n            '{install_sha}')", p, count=1)
    if pkg_sha256 not in p or install_sha not in p:
        fail("omarchy: the k2-bin recipe's sha256sums changed shape: update linux-brand.py")
    meta = json.loads((OMARCHY / ".omarchy" / "package.json").read_text())
    meta["upstream"]["watch"]["pattern"] = OMARCHY_PATTERN_FROM_0470
    return {
        "PKGBUILD": p,
        f"{name}.install": install,
        ".omarchy/package.json": json.dumps(meta, indent=2) + "\n",
    }


def write_omarchy(b, version, pkg_sha256, out):
    for rel, text in omarchy_files(b, version, pkg_sha256).items():
        f = out / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)
    print(out)


def brand_deb(b, root):
    if b.is_k2:
        fail("deb: brand k2's package is scripts/package-daemon-deb.sh's own (nothing to rebrand)")
    ctl = root / "DEBIAN" / "control"
    text = ctl.read_text()
    pkg = f"{b.cli}-daemon"
    k2pkg = f"{b.k2_cli}-daemon"
    m = re.search(r"^Version: (\S+)$", text, re.M) or fail(f"{ctl}: no Version")
    version = m.group(1)
    rel = f"Conflicts: {k2pkg}\n"
    if b.takes_k2s_place:
        rel = f"Provides: {k2pkg} (= {version})\nReplaces: {k2pkg}\nConflicts: {k2pkg}\n"
    text = sub1(text, f"Package: {k2pkg}\n", f"Package: {pkg}\n" + rel, "control")
    text = sub1(text, f"Maintainer: Alakazam Labs <{b.k2_support_email}>\n", f"Maintainer: Alakazam Labs <{b.support_email}>\n", "control")
    text = sub1(text, f"Homepage: {b.k2_site}\n", f"Homepage: {b.site}\n", "control")
    text = sub1(text, f"Description: {b.k2_product} daemon", f"Description: {b.product} daemon", "control")
    text = sub1(text, f" Headless backend for {b.k2_product} by Alakazam Labs.", f" Headless backend for {b.product} by Alakazam Labs.", "control")
    text = sub1(text, f"PTYs, agents, and the local HTTP/WebSocket API that the {b.k2_product} app, CLI,",
                f"PTYs, agents, and the local HTTP/WebSocket API that the {b.product} app, CLI,", "control")
    text = sub1(text, " Not started automatically. Enable the bundled systemd user unit:\n   systemctl --user daemon-reload\n   systemctl --user enable --now k2-daemon\n",
                " The unit k2-daemon.service is enabled for every user on install.\n", "control")
    ctl.write_text(text)
    units = root / "usr" / "lib" / "systemd" / "user"
    u = units / "k2-daemon.service"
    u.write_text(brand_unit(u.read_text(), b, "k2-daemon.service"))
    h = units / "k2-daemon-home.service"
    h.write_text(brand_home_unit(h.read_text(), b, "k2-daemon-home.service"))
    for name, tpl in (("postinst", POSTINST), ("postrm", POSTRM)):
        f = root / "DEBIAN" / name
        f.write_text(fill(tpl, b, b.cli))
        f.chmod(0o755)
    print(pkg)


# ── Tauri (the app's deb and rpm) ───────────────────────────────────────

def tauri_linux(b):
    """The Linux-only overlay over tauri.conf.json + the brand's tauri overlay
    (build-linux-app.sh; never the Mac or Windows build). Brand k2: nothing,
    today's packages exactly. Another brand: its GUI program is its
    [package] gui_binary (mainBinaryName: /usr/bin/<it>, the desktop file's
    Exec and Icon, the icons' file name; src-tauri/build.rs gives the Linux
    package updater the same name), and the deb's Maintainer (bundle.
    publisher; src-tauri has no Cargo authors) is the brand's company and
    support address, never a person's and never the bundle id's second part
    (tauri's default)."""
    if b.is_k2:
        return {}
    # /usr/bin/<gui_binary> sits beside the brand's command (/usr/bin/<cli>)
    # and K2's (k2, the alias): never the same name as either.
    if not re.fullmatch(r"[a-z][a-z0-9-]{1,31}", b.gui_binary or ""):
        fail(f"[package] gui_binary {b.gui_binary!r} is not a program name")
    if b.gui_binary in (b.cli, b.k2_cli):
        fail(f"[package] gui_binary {b.gui_binary!r} is a command's name (/usr/bin/{b.gui_binary}): "
             f"the GUI program and the {b.cli} command can't share it")
    rel = [b.k2_cli]
    if b.takes_k2s_place:
        linux = {
            "deb": {"provides": rel, "replaces": rel, "conflicts": rel},
            "rpm": {"provides": rel, "obsoletes": rel, "conflicts": rel},
        }
    else:
        linux = {"deb": {"conflicts": rel}, "rpm": {"conflicts": rel}}
    return {
        "mainBinaryName": b.gui_binary,
        "bundle": {"publisher": f"{b.company} <{b.support_email}>", "linux": linux},
    }


def main(argv):
    if not argv:
        fail("usage: linux-brand.py id | arch [--out DIR] | deb PKGROOT | tauri-linux")
    b = Brand(brand_dir())
    cmd, rest = argv[0], argv[1:]
    if cmd == "id" and not rest:
        print(b.id)
    elif cmd == "arch":
        out = ROOT / "dist" / f"arch-{b.id}"
        if rest[:1] == ["--out"] and len(rest) == 2:
            out = Path(rest[1]).resolve()
        elif rest:
            fail("usage: linux-brand.py arch [--out DIR]")
        write_arch(b, out)
    elif cmd == "deb" and len(rest) == 1:
        brand_deb(b, Path(rest[0]))
    elif cmd == "tauri-linux" and not rest:
        print(json.dumps(tauri_linux(b), indent=2))
    elif cmd == "omarchy" and len(rest) == 6 and rest[0] == "--version" and rest[2] == "--sha256" and rest[4] == "--out":
        write_omarchy(b, rest[1], rest[3], Path(rest[5]).resolve())
    else:
        fail("usage: linux-brand.py id | arch [--out DIR] | deb PKGROOT | tauri-linux | omarchy --version V --sha256 S --out DIR")


if __name__ == "__main__":
    main(sys.argv[1:])
