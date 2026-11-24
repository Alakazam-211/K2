# K2 on Arch / Omarchy

Whole bundle: **GUI + `k2-daemon` + `cli/k2` + systemd user unit**. Not daemon-only, not a `.deb`.

This is the Omarchy/Arch artifact (`PKGBUILD` → `.pkg.tar.zst`). GitHub's x86_64 deb/rpm/AppImage (`app-linux.yml`) is a different SKU — do not `debtap` it.

## Install from this tree

Needs a native **Linux x86_64** Arch/Omarchy box (WebKitGTK at link; no macOS cross-compile of the GUI).

```sh
# base-devel + runtime/build deps
sudo pacman -S --needed base-devel rust clang cmake pkgconf git bun \
    webkit2gtk-4.1 gtk3 libayatana-appindicator librsvg libsecret openssl

# Source-build bakes Gmail OAuth at compile time (option_env).
# Never commit these. Repo-root `.env` is gitignored and sourced if present.
export K2_GMAIL_CLIENT_ID=...
export K2_GMAIL_CLIENT_SECRET=...

cd packaging/arch
makepkg -si
```

`makepkg` copies the parent git tree (two levels up). Run it from `packaging/arch/`, not via a Debian helper.

### After install

```sh
# Pacman IS the install. Do NOT run `k2 daemon install`
# (that fetches a second GitHub binary and writes leftover k2so-daemon names).
systemctl --user daemon-reload
systemctl --user enable --now k2-daemon
# Headless: loginctl enable-linger "$USER"

k2 whoami                  # PATH /usr/bin/k2 = bash CLI (cli/k2)
# GUI: k2-gui, or the "K2" desktop entry (Exec=k2-gui)
# Smoke: curl the daemon /boot-status — do not use `k2 daemon status` (Darwin-only).
```

Upgrade with pacman/AUR. Do not teach GitHub Shape B swap, a Tauri Linux updater, or `k2 update` overwrite for this install.

### Uninstall

```sh
sudo pacman -R k2
# ~/.k2 is left in place on purpose.
```

## Paths (O14 / O15 / O26)

| Path | What |
|---|---|
| `/usr/bin/k2` | bash CLI from `cli/k2` |
| `/usr/bin/k2-gui` | symlink → `/usr/lib/k2/k2-gui` (Tauri/WebKitGTK) |
| `/usr/lib/k2/k2-gui` | GUI binary (crate bin is still `k2` so Darwin `Contents/MacOS/k2` stays put) |
| `/usr/lib/k2/frpc` | Connect sidecar next to the GUI (not `/usr/bin/frpc`) |
| `/usr/bin/k2-daemon` | daemon |
| `/usr/bin/k2-node` | K2 Compute node agent |
| `/usr/lib/systemd/user/k2-daemon.service` | **user** unit, `ExecStart=/usr/bin/k2-daemon`. Not auto-enabled. Not `k2so-daemon`. Not a system unit. |
| `/usr/lib/systemd/user/k2-daemon-home.service` | oneshot that creates `~/.k2` before the daemon unit opens its log files (or links it to `~/.k5` when K5 moved the home and the link is missing). |

## Depends (until a real Omarchy `ldd`)

`webkit2gtk-4.1`, `gtk3` (**not gtk4**), `libayatana-appindicator`, `librsvg`, `libsecret`, `openssl`.

## OAuth (O25)

Source PKGBUILD **must** bake Gmail via `scripts/require-mail-oauth-build-env.sh` or the daemon ships `REPLACE_ME` and Google returns `invalid_client`.

A later `k2-bin` package may consume the already-baked GitHub `k2-daemon-linux-x86_64` instead of compiling the daemon. This PKGBUILD builds from this tree.

## GitHub release

The arch-box runner builds this on a release tag (`packaging/arch/build-release-pkg.sh`) and uploads `dist/k2-$VERSION-x86_64.pkg.tar.zst`. The Mac does not compile the GUI. This workflow doesn't publish to the AUR or to `pkgs.omarchy.org`.

A published package never changes bytes (`scripts/arch-upload-pkg.sh`): a rebuild of the same tag that comes out different fails instead of replacing the file. The Omarchy recipe in `packaging/omarchy/k2-bin` pins that file's sha256.

`release.sh` does not build or wait for this before the tag; the build runs alongside the other tag workflows. If it fails, `release.sh` Step 10.6 says so with the re-run command, and the release stays live without the package until then. `scripts/check-arch-pkgbuild.sh` checks the PKGBUILD sources and sums on every push.

That script runs `makepkg` without installing. `release.sh` attaches the file when it is already in `$DIST_DIR` and does not stop the tag when it is absent. No `.sig` — pacman is the install path. No Linux GUI key in `latest.json`.

## Out of this package

- Air-gap `--features airgap` (separate SKU, never this package).
- Linux GUI auto-update / `latest.json` linux keys.
- `k2 daemon status|start|stop` lifecycle CLI (Darwin/`launchctl`).
- aarch64 GUI (same PKGBUILD `arch=()` later).
- AUR name: `k2` here; rename to `k2-bin` at submit if `k2` is taken.

## Omarchy's Install > Package list

That list is `pacman -Slq`: Arch's repos plus `[omarchy]` at `pkgs.omarchy.org`, built from the `omacom/omarchy-pkgs` repo. `packaging/omarchy/k2-bin` holds the recipe for that repo. It unpacks this package from our GitHub release and builds nothing.

## Wayland / Hyprland

Omarchy default is Wayland. No `WEBKIT_*` / GSK env hacks until a real window smoke fails.

## License

`MIT` (from 0.46.10 on; releases up to 0.46.9 were `FSL-1.1-ALv2`) — see `LICENSE.md`. The package installs it to `/usr/share/licenses/k2/LICENSE.md`, as Arch requires for MIT.
