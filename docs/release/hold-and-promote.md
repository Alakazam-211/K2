# Held releases: build now, publish later

`K2_RELEASE_HOLD=1` makes `scripts/release.sh` do all the slow and signed
work of a release, then stop short of making it visible.
`scripts/release-promote.sh` makes it visible later, once a rehearsal has
passed, and needs no new signing.

## What a held run does

These all run as usual: the gates, the builds, Developer ID signing,
notarization, the update-key signatures, the Linux and Windows legs, the
release commit and the tag. The update-key signatures are the manifests'
U1/U2, the disk image's `.sig2` and the successor block.

The GitHub release `v<version>` is created as a normal published release,
not a draft, with `--latest=false`. Every asset has its public URL from that
point on. A successor note made with `k2-successor.sh make --base github` can
point at the disk image, and its `.sig2` is already on the release.

These steps are held, and left exactly as they were:

| Step | What is held |
| --- | --- |
| 8.6 | The R2 web publish: `app/<version>/`, the loader and `app/current.json`. The web client is still built and prepared (`publish-web-bundles.sh --build-only`), and a copy is kept. |
| 9, 9.5 | GitHub's Latest flag. The Windows notes edit keeps it off as well. |
| 10.65 | The `k2-feed` tag (brand k2's update feed). |
| 10.8 | K5's feeds (brand k5): the files and pointers on the download host, the `k5-feed` fallback tag, the `k5-beta-feed` tag (the beta feed) and `release-complete.json`. A release candidate (always held) is the one exception: its run moves the beta feed and nothing else, once it is green and every file is signed (`K2_BETA_FEED=0` skips it). |

The checks that only read still run. Step 10 reads the manifests at the tag
rather than at `releases/latest`, and Step 10.65 checks `releases/latest`.

### The hold record

The run ends with a record in `~/k2-release-audit/<version>/hold/`, or in
`K2_RELEASE_AUDIT_DIR`:

- `hold.json`: the version, tag, commit and brand, what each held step would
  have done, and what wasn't green.
- `assets.json`: every release asset's name, size and sha256, as GitHub
  reports them.
- `manifests/`: the published `latest.json` and `daemon-latest.json`.
- `sums/`: the `SHA256SUMS-*` files.
- `web/`: the built web client.

The summary lists what is published and what is held, then gives the
promote command.

## Promote

```sh
bash scripts/release-promote.sh <version> --dry-run   # every check, nothing published
bash scripts/release-promote.sh <version>
```

Promote does exactly the held steps, from the record, in release.sh's order:

1. **R2.** It uploads the kept web client as it is
   (`publish-web-bundles.sh --prepared`). This is skipped when the run would
   have skipped it: a maintenance line, or `K2_SKIP_WEB_PUBLISH=1`.
2. **Latest.** It runs `gh release edit --latest` only when the run would
   have made the release Latest: brand k2 on its newest line, or
   `K2_RELEASE_MAKE_LATEST=1`. It then reads the manifests at
   `releases/latest`. A K5 release is never Latest, because
   `releases/latest` stays the last K2 release for older K2 installs. In
   that case nothing changes, and the check still runs.
3. **k2-feed (brand k2).** It runs `k2-feed.sh publish`, then the
   `releases/latest` check.
4. **K5's feeds (brand k5).** It runs `k5-feed.sh dl` and `github`, then
   `beta` (installs with "Get beta updates" on move onto the release too;
   `K2_BETA_FEED=0` skips it), then `complete`. `complete` only runs when everything is green. The pointers
   still wait for K2's successor note: `dl` exits 4, and promote exits 4
   with everything else done. Run it again once the note is live.

None of these steps signs anything. Every signature was made in the held
run.

### What promote checks first

Before any step, promote checks all of the following. If any check fails,
nothing is published.

- The record is a real run's.
- The tag, both locally and on origin, is the commit the run tagged.
- The version has no deferred legs.
- No newer release of the same product is out.
- The release is published, and its assets are the held ones: the same
  names, sizes and sha256.
- The manifests are the saved ones, byte for byte.
- The kept web client is the recorded one.

One late change is accepted. The Arch package is not waited for, so it may
arrive after the hold. Promote accepts it when `SHA256SUMS-linux-x86_64.txt`
only gained that package's line, the line carries GitHub's digest, and
`linux-sums.sh check` passes.

After a deliberate fix on the release, for example re-run signing, run
`release-promote.sh <version> --record`. It records the release as it is now
and prints what changed.

### Running promote again

Running promote again is safe, because every step is idempotent. It finishes
a promote that stopped part way, and it never writes `release-complete.json`
twice.

## With other switches

- **`K2_RELEASE_RESUME`.** A held run writes `hold/requested` when it
  starts. A later run of the same version must set `K2_RELEASE_HOLD=1` to
  keep holding, or `K2_RELEASE_HOLD=0` to publish everything this time. A
  resume that leaves it unset is refused before anything runs.
- **Maintenance lines.** These work as usual. No web publish is intended,
  and Latest is only intended with `K2_RELEASE_MAKE_LATEST=1`.
- **Deferred legs.** A held run is refused when the version has deferred
  legs in `scripts/release-exceptions.tsv`, because those already hold the
  feeds and Latest.
- **Linux and Windows.** These run unchanged. Their uploads and signatures
  go to the release itself, before the record is written.

## What a hold can't hide

- The GitHub release, its tag and its notes are public on the repo's
  releases page. Anything that lists GitHub releases can show the release,
  including the website's changelog if it mirrors release bodies, and K2's
  `k2 update --app --list`.
- The release commit is on the pushed branch.
- The tag workflows still run, and attach their packages to the release.
- Watchers of the repo get GitHub's "release published" notification.

Updaters and feeds don't see the release: K2 reads `k2-feed`, K5 reads its
own feed, and older K2 installs read `releases/latest`. New visitors to the
website don't see it either.
