# K2 in Omarchy's Install > Package list

`k2-bin/` is the recipe for [`omacom/omarchy-pkgs`](https://github.com/omacom/omarchy-pkgs): copy it to `pkgbuilds/k2-bin/` in a fork and open a PR with that one package. It is kept here so our checks catch drift. Nothing in this repo publishes it.

- **No build.** The recipe unpacks our GitHub `k2-<version>-x86_64.pkg.tar.zst`, pinned by sha256. Their host builds the package and signs it with Omarchy's key, so no key or secret of ours is involved.
- **Updates.** Their bot watches our GitHub releases and bumps `pkgver` and the checksums. `min_release_age: 24h` covers the time our package takes to reach a new release (about 45 minutes), and gives us a day to pull a bad one.
- **Our promise.** A published package never changes bytes (`scripts/arch-upload-pkg.sh`). A release whose Arch build failed has no package until the build is re-run; their sync fails on that version until then, and users stay on the previous one.

## Checks

```sh
bash scripts/check-omarchy-recipe.sh                # text checks, on every push
bash tests/packaging/check-omarchy-recipe.sh        # the check fails on broken fixtures
bash tests/packaging/omarchy-recipe-build.sh        # on an Arch machine: really build it
```

## After a change to `packaging/arch/k2.install`

Copy it to `k2-bin/k2-bin.install` and update that file's sha256 in `k2-bin/PKGBUILD`. The check fails until you do. A recipe already in `omarchy-pkgs` needs the same change there.

## K5 (0.47.0 on)

K2's last release is 0.46.20, so `k2-bin`'s watch stops at `v0.46.x` (a `v0.47.0` tag is K5's, whose package is `k5-<v>-x86_64.pkg.tar.zst`; `k2-bin` must never take it as an update). K5's recipe is `k5-bin`, made from this one once its package is on a release:

```sh
K2_BRAND_DIR=brand/k5 python3 packaging/linux-brand.py omarchy --version 0.47.0 \
    --sha256 <sha256 of k5-0.47.0-x86_64.pkg.tar.zst> --out <omarchy-pkgs fork>/pkgbuilds/k5-bin
```

It unpacks K5's package, provides `k2`, replaces and conflicts `k2` and `k2-bin` (so Omarchy users move over on their next update), uses the K5 package's own install file, and watches `v0.47.0` and above. Both recipe changes go to `omacom/omarchy-pkgs` as a PR (their review); `tests/packaging/linux-brand-omarchy.sh` checks the generator.
