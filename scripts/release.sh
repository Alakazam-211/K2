#!/bin/bash
# K2 Release Script (runs on z3mbpZ or, at Rosson's choice, z3mbp: it signs with that Mac's own key; a release build is heavy on the M5, so pause other builders)
# Builds, signs, notarizes, and releases K2 with both DMG and update bundle.
# Also publishes the hosted-web SPA bundle to Cloudflare R2 (phase 3).
#
# RUN LOCATION (critical):
#   Run this on the build Mac (z3mbpZ) from a LOCAL GUI terminal session
#   (iTerm / Terminal.app under the logged-in desktop user) — NOT plain SSH.
#   SSH-only sessions hit codesign "errSecInternalComponent" (login keychain
#   "User interaction is not allowed"), often first on the frpc sidecar.
#   Durable how-to (incl. AppleScript→iTerm launcher from SSH):
#     .k2/wiki/Release - Unattended release.sh.md
#     .k2/wiki/Release - Build Sign Notarize.md
#
# RELEASE_REPO selects the GitHub repo for `gh release create` + all
# manifest/download URLs. Defaults to K2_RELEASE_REPO_DEFAULT in
# scripts/lib/release-repo.sh (the one line move day changes); override with
# K2_RELEASE_REPO=<owner/name> for a release to another repo.
#
# Prerequisites:
#   - The update keys U1 (the retired key, bridge signatures for installs
#     older than 0.46.6) and this Mac's primary key (U2 on z3mbpZ, U2b on
#     z3mbp: one key per signing Mac, never copied; installs trust both, and
#     U3, the offline backup; docs/release/updater-key-ceremony.md)
#     live with this Mac's `_k2sign` macOS user (prd-signing-user-v1; set up by
#     scripts/k2sign/install.sh). This user can't read them: each update
#     file goes to `sudo -n -u _k2sign …/k2sign sign` on stdin, and the
#     signer signs only inside a session Rosson approved ONCE (Touch ID or his
#     Mac login password)
#     at Step 1.55 (right after the fast local preflights and remote gate
#     submit, before waiting on gates, bumping, or building), bound to
#     the version, the base commit and the asset list. Every update file is signed with BOTH keys.
#     K2_SIGNER=keychain is the rollback to the stopgap (key files in
#     ~/.k2-updater, passwords in the login keychain, readable by every
#     process of this user); it is removed after two green k2sign releases.
#     TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) must NOT be set (refused).
#   - ~/Applications/K2 Release Approve.app, enrolled (scripts/k2sign/approve/).
#   - Apple signing identity in keychain (GUI login session — see above)
#   - gh CLI authenticated (or GH_TOKEN / GITHUB_TOKEN)
#
# Web-bundle publish (R2) — best-effort by default so desktop release is not
# blocked by R2 TLS warmup / missing laptop creds (Ops caveat on brand-new R2):
#   - Creds: ~/.config/cloudflare/r2.env or env R2_ACCESS_KEY_ID /
#     R2_SECRET_ACCESS_KEY / R2_ACCOUNT_ID (see scripts/publish-web-bundles.sh)
#   - Without creds: WARN + continue (publish uses --skip-if-no-creds)
#   - With creds but upload fails (TLS etc.): WARN + continue unless
#     K2_REQUIRE_WEB_PUBLISH=1, in which case the release FAILS
#   - Optional prune after publish: K2_WEB_BUNDLE_PRUNE=1
#   - GitHub Actions secrets (same names): R2_ACCOUNT_ID, R2_ACCESS_KEY_ID,
#     R2_SECRET_ACCESS_KEY (optional R2_ENDPOINT, R2_BUCKET)
#
# K5 web bundle for the relays (Step 8.65), OFF unless K2_WEB_MANIFEST_K5=1:
#   builds the K5-brand web client into out/web-bundles/k5/tree (loader/ +
#   app/<version>/), writes manifest.json (k2-connect PR #86's format;
#   serial from the version) and has the signer sign it with U2 in this
#   run's approval session (Step 1.55 names it web-bundle-manifest-k5.json):
#   manifest.json.sig2 beside it, trusted comment file:manifest.json. Needs
#   K2_SIGNER=k2sign. Nothing is uploaded: the relays fetch both from
#   wherever they are put. Without the switch nothing changes.
#
# Windows NSIS (Step 9.5), Beta from 0.47.0 — built on K2-WIN-AX41 (ssh alias
#   k2-win-ax41; code goes there as a git bundle of the tag), copied back
#   here and minisigned here for latest.json. Never signed on the box. When the
#   signer's policy has ac.enabled = on, its files are Authenticode-signed during
#   the build, through this Mac (scripts/lib/windows-sign-broker.sh).
#   ON by default from 0.46.15: K2_SKIP_WINDOWS_NSIS defaults to 0; run with
#   K2_SKIP_WINDOWS_NSIS=1 to leave Windows out. A failed build soft-fails
#   (the release goes out without it, loudly) unless K2_REQUIRE_WINDOWS_NSIS=1.
#   See scripts/windows-nsis-build.sh + wiki "Ops - Windows Build Box".
#
# Arch/Omarchy pacman — not built on this Mac and not waited on before the
#   tag. The tag push starts arch-package.yml on the k2-arch runner, alongside
#   app-linux.yml and daemon-binaries.yml; it builds
#   k2-<version>-x86_64.pkg.tar.zst and uploads it. Step 9 attaches the file
#   only if one is already in $DIST_DIR. No .sig. Do not add a Linux GUI key
#   to latest.json or daemon-latest.json. This script doesn't publish to the
#   AUR or pkgs.omarchy.org (Omarchy's bot picks the file up from the release:
#   packaging/omarchy/k2-bin). A build break shows up after the release is live; Step 10.6 says
#   so and how to re-run it (scripts/lib/linux-sums-step.sh).
#   k2-arch (40.160.54.134) is shared with Sew: send Sew `HOLD k2-arch` before
#   the tag (this script does not message Sew) and `k2-arch clear` after the
#   arch-package run ends.
#
# Linux SHA256SUMS (Step 10.6) — scripts/linux-sums.sh check. After the
#   tag, app-linux.yml and arch-package.yml each merge their packages'
#   lines into the release's SHA256SUMS-linux-x86_64.txt. Step 10.6 waits
#   (K2_LINUX_SUMS_WAIT_MIN, default 120) until all four Linux packages and
#   their lines are up and match GitHub's asset digests, else the release
#   ends with exit 1 and a re-run line. A failed Arch build is reported as
#   soon as it fails and not waited for; the rest is still checked, and the
#   script still ends with exit 1. Escape: K2_SKIP_LINUX_SUMS_CHECK=1.
#
# Deferred legs (Kessel Steward 2026-12-09): the committed
#   scripts/release-exceptions.tsv may list, for ONE version per row, the
#   Intel Mac app (Step 7.2) and/or the Linux builds as "deferred". Only
#   that file does it (no environment variable; K2_RELEASE_MAC_X64=0 under
#   brand k5 is refused, and a real run refuses an uncommitted edit). For
#   such a version the run builds without the leg, says so at the start and
#   in the summary ("⚠ NO INTEL MAC APP for <v> (exception file)",
#   "⚠ DEFERRED: ... — run <command>"), is never GitHub's Latest, moves no
#   feed (k2-feed, K5's pointers, k5-feed; release-complete.json held), and
#   adds exactly "This release is for Apple silicon Macs." to the release
#   body when Intel is deferred. Deferred Linux: no K2 Compute build (1.6c,
#   7.9c), the tag-push workflows build nothing (release-legs.yml reads the
#   same file at the tag), Step 10.5 signs only the Mac k2-node, Step 10.6
#   checks nothing; Step 0.6 (the Linux build gate) still runs. The legs are
#   added later from the same tag (scripts/release-add-deferred.sh), then
#   marked done in the file. Every other version needs every leg.
#
# Held release, "build now, publish later" (K2_RELEASE_HOLD=1, 0.47.5):
#   everything is built, signed (Developer ID, notarization, the update keys),
#   uploaded and tagged as usual, and the GitHub release v<version> is
#   created as a normal published release, never Latest, so every asset has
#   its public URL (a successor note can point at the disk image). What makes
#   the release visible to people and installs is held and left as it is:
#   the R2 web publish (8.6: the web client is built, not uploaded; a copy is
#   kept), GitHub's Latest (9, 9.5), the k2-feed tag (10.65, brand k2) and
#   K5's feeds (10.8, brand k5: dl.k5.dev's files and pointers, the k5-feed
#   tag, release-complete.json). Step 10 reads the manifests at the tag. The
#   run ends with a record in ~/k2-release-audit/<version>/hold (hold.json:
#   every asset's sha256, the manifests, the web client) and the command
#   that does exactly the held steps later, with no new signing:
#     bash scripts/release-promote.sh <version> [--dry-run]
#   It refuses when the release's assets are not the held ones. A resume of
#   a held run must say K2_RELEASE_HOLD=1 (or =0: publish everything);
#   refused with deferred legs. scripts/lib/release-hold.sh,
#   docs/release/hold-and-promote.md.
#
# Release candidates (x.y.z-rc.N, 0.47.5; scripts/lib/rc-version.sh): a
#   rehearsal of a full signed release under its own tag before x.y.z is
#   spent. Always held (as K2_RELEASE_HOLD=1; =0 is refused), created a
#   GitHub prerelease, never Latest; no stable feed, dl pointer, web manifest
#   (K2_WEB_MANIFEST_K5 refused) or successor note (K2_SUCCESSOR_JSON
#   refused); release-promote.sh refuses it. The one feed it moves is K5's
#   beta feed (Step 10.8, brand k5: the k5-beta-feed tag, read by installs
#   with "Get beta updates" on), once the run is green and every Linux file
#   is signed; K2_BETA_FEED=0 skips that (by hand later: bash
#   scripts/k5-feed.sh beta <version>). The signer orders it SemVer's way
#   (x.y.z-rc.N below x.y.z) and its approval says "test release". Testers
#   can also point a test install at the rc tag's own latest.json.
#
# The successor block (optional, default absent): K2_SUCCESSOR_JSON=<file>
#   adds a signed `successor` block to latest.json and daemon-latest.json
#   (K5 ships as a new app). Checked at Step 1.52, approved as
#   k2-successor.json at Step 1.55, signed (U2) and added at Step 8.6. The
#   file's shape: scripts/successor-block.py.
#
# Linux builds on K2 Compute (plan-ci-release-on-k2-compute-v1), switch
#   K2_LINUX_BUILDS:
#     compute (default) the compute-built Linux files ARE the release, and no
#                       release step waits on GitHub
#                       (prd-ci-release-on-compute-stage1-v1 §7):
#                       - 1.6c: submit, beside the Mac build, --tier ci:
#                         L1 (x86_64 binaries), V1 (the same again on
#                         another node), L3 (deb/rpm/AppImage), L2 (aarch64
#                         binaries, cross-compiled with zig on an x86_64
#                         node) and V2 (L2 again on another node). The
#                         binaries jobs get the OAuth values as vault
#                         secrets and run --exclusive.
#                       - 7.9c: wait, fetch, verify. V1 must reproduce L1's
#                         daemon, root helper, k2-node and engine byte for
#                         byte on another node (node_fp), V2 the same for L2.
#                       - 8.5: stage the verified files in daemon-dist.
#                       - 8.9: the release commit's tree must be the tree
#                         compute built; then the repo variable LINUX_BUILDS
#                         is set to what this run did (compute-all: GitHub
#                         builds no Linux binaries; compute: GitHub builds
#                         aarch64), right before the tag push.
#                       - 9: every staged file but the two daemons in the
#                         one gh release create.
#                       - 10.5: scripts/sign-daemon.sh <v> --from-dir
#                         <daemon-dist> --compute-verdict <audit dir> signs
#                         both daemons from the stage (the signing user
#                         checks the node-signed receipts itself, S3b) and
#                         uploads them; the sign-* scripts sign the root
#                         helper, node and engine, already on the release.
#                       - 10.6: deb/rpm/AppImage vs SHA256SUMS, checked once.
#                         The Arch package (arch-package.yml on k2-arch)
#                         follows on its own and is not waited for.
#                       FALLBACK (K2_COMPUTE_FALLBACK=1, the default): when
#                       compute can't do it (not ready at the pre-flight, a
#                       job that fails or doesn't verify, the tree check),
#                       always before the tag, release.sh says so in a
#                       banner and in the final summary and GitHub builds
#                       instead: all of Linux for an x86_64 problem, only
#                       aarch64 for an aarch64 one (Steps 10.5/10.6 then
#                       wait for GitHub, as in github mode).
#                       K2_COMPUTE_FALLBACK=0 stops the release instead.
#                       Under the signing user (K2_SIGNER=k2sign) the
#                       pre-flight needs the controller and every release
#                       node pinned (k2sign-admin pin-compute-*;
#                       k2_compute_signer_check) and the policy's aarch64
#                       lines (scripts/k2sign/install.sh from this commit).
#                       The repo variable is set by release.sh, which needs
#                       repo admin on this gh.
#     github            the GitHub workflows build Linux after the tag
#                       (the old path; the switch to use it on purpose).
#     shadow            also builds the Linux set on K2 Compute BEFORE the
#                       tag (Step 1.6c), fetches it and checks each job's
#                       signed receipt (Step 7.9c), then compares the files
#                       with the GitHub-built assets (Step 10.7, the shadow
#                       report). Publishes and signs nothing from compute; a
#                       compute problem only warns. Step 7.9c waits
#                       K2_COMPUTE_WAIT_MIN (default 120; 60 until 0.47.4, when an aarch64 build that queued behind other jobs missed it); jobs still running
#                       then are collected at Step 10.7 (up to
#                       K2_COMPUTE_LATE_WAIT_MIN more, default 60).
#   K2_COMPUTE_ARM (default compute): aarch64 on compute too (L2 + V2,
#   cross-compiled with the hash-pinned zig and cargo-zigbuild of
#   scripts/ci/cross-pins.sh; the signer must check those hashes, else the
#   pre-flight sends aarch64 to GitHub); github keeps it on GitHub.
#   Settings and node names: scripts/lib/compute-release.sh. Needs this
#   Mac's K2 as a server on the nodes with a grant (k2 compute nodes).
#   Audit: ~/k2-release-audit/<v>/compute/.
#   K2_CI_PATH (compute and shadow modes; prd-compute-build-attestations-v1
#   S1): which path builds and signs them.
#     scripts (default) the path above: compute-release.sh names the nodes,
#                       k2sign signs on hand-pinned node keys. Kept until
#                       the client path has made two green releases.
#     client            the path K2's clients use: the pre-flight asks
#                       k2-signer (project k2) which node keys a person
#                       accepted, then `k2 ci release --plan --only-keys`;
#                       1.6c submits `k2 ci release` (two runs: x86_64 +
#                       packages, aarch64) on this server's seat; 7.9c
#                       takes each run's evidence and `k2-signer rehearse
#                       k2` must pass before the tag; 8.5 stages the
#                       rehearsed files; 10.5 registers the evidence with
#                       k2-signer, which signs the daemons, and
#                       sign-root-helper/-k2-node/-app-engine sign only
#                       after k2-signer's verdict on the same bytes. A node
#                       nobody accepted is skipped, never refused. Every
#                       problem before the tag falls back to GitHub as
#                       above. Needs the setup applied at the signing Mac
#                       (k2 ci setup --plan; k2-signer-admin apply-setup)
#                       and K2_SIGNER=k2sign (its approval session).
#                       Settings: scripts/lib/ci-client-release.sh.
#
# The Intel Mac app on a macOS K2 Compute node (brand k5, Step 1.6c submit,
#   Step 7.2 collect): only with K2_INTEL_MAC_BUILD=compute (the default is
#   local, built on this Mac at Step 7.2), K2_INTEL_MAC_NODE=<node> pinned,
#   and --exclusive (Step 1.6c stops the run otherwise). A release launcher
#   that offloads sets both, e.g. K2_INTEL_MAC_BUILD=compute
#   K2_INTEL_MAC_NODE=<the 12 GB macOS node>.
#   The job gets the Gmail/Microsoft mail OAuth client values as plain job
#   env, not --secret: k2-node takes --secret only on Linux nodes, and these
#   are installed-app client credentials that ship inside every released
#   binary anyway (the owner, 2026-12-10). They go in a short-lived 0600
#   .k2/compute.toml preset, never argv or the log; Linux jobs keep
#   --secret. The partner zone list goes the same way only with
#   K2_INTEL_COMPUTE_ZONES=env, which a compute opt-in therefore needs (a
#   release always has the list). An opt-in that can't run stops the release
#   before the approval (k2_intel_compute_preflight) or at Step 1.6c, never
#   a quiet build here; the job is --tier ci with bounded queue, run and
#   Step 7.2 waits; one that fails or doesn't verify at Step 7.2 is built
#   here with a banner and a summary line (K2_INTEL_COMPUTE_FALLBACK=stop
#   stops instead). Settings: scripts/lib/release-intel-compute.sh.
#   The collect runs in the background from Step 1.6c (0.47.5-rc.6): fetch
#   and check as soon as the job ends; sign, launch check, notarize, update
#   bundle and disk image once Step 3.9's gates pass; Step 7.2 joins it and
#   falls back as above, naming the part that failed.
#   K2_RELEASE_INTEL_COLLECT_BG=0: all of it at Step 7.2, as before
#   (scripts/lib/release-mac.sh, k2_intel_collect_bg_start).
#
# Pre-flight gates (Step 0.5 + the Linux gate of 0.6), switch K2_RELEASE_GATES:
#   compute (default)  every gate is its own K2 Compute job at HEAD (plus
#                      uncommitted changes), all at once: cargo check -D
#                      warnings on Linux, full vitest on a Linux node
#                      (K2_RELEASE_VITEST_NODE pins one),
#                      typecheck:web and vite:build:web on Linux nodes; the
#                      macOS cargo check runs here beside them. One pass/fail
#                      line per gate with its job id; a failed gate stops the
#                      release with the job's --failures summary. Compute
#                      unreachable: the old local path, and it says so. A
#                      node problem on one gate: that gate runs here.
#   local              the old path: the gates one after another on this
#                      Mac, then Step 0.6's own Linux job.
#   Settings: scripts/lib/release-gates.sh.
#
# Usage:
#   ./scripts/release.sh <version>
#   Example: ./scripts/release.sh 0.25.0
#   ./scripts/release.sh --gates-only [<commit>]   only the pre-flight gates,
#       at <commit> (default HEAD): no lock, no signing, no version, nothing
#       published. For trying the gates without a release.
#   ./scripts/release.sh --dry-run <version> [notes-file]   (or K2_RELEASE_DRY=1)
#       a rehearsal of the whole release on the build Mac, while the release is
#       still being put together: the lock, every gate, the bump, the builds,
#       Developer ID signing, notarization, the VM smoke, the compute Linux
#       builds, Windows and both manifests run for real, in a scratch
#       worktree (this checkout is never touched); every publishing command
#       prints "[dry] would: ..." instead, and update-key signing is skipped
#       (a rehearsal signature would block the real one). Ends with a
#       per-step summary and DRY_EXIT=<n>. scripts/lib/release-dry.sh.
#
# Step timings: every run (real, dry, resumed) appends how long each step
# and sub-step took, machine time apart from waiting for a person, to
# ~/k2-release-audit/<version>/timings.jsonl (a rehearsal: <dry root>/
# timings/<version>/), and prints a table at the end, failed runs too.
#   scripts/release-timings.sh <version> | --last [--dry]   reads them back.
# The format and the rules: scripts/lib/release-timer.sh.

set -euo pipefail

# A rehearsal build (scripts/brand/k5-build.sh's K5_REHEARSAL, set to any
# value, even empty) is not for anyone: no release runs with it, not even a
# dry one, and nothing is signed (scripts/lib/sign-updater.sh and the
# signer refuse it too).
if [ -n "${K5_REHEARSAL+set}" ]; then
    echo "ERROR: K5_REHEARSAL is set (${K5_REHEARSAL:-empty}): a rehearsal build is not for anyone, and release.sh never runs with it. Unset it and run again." >&2
    exit 1
fi

if [ "${1:-}" = "--gates-only" ]; then
    _k2_gates_dir="$(cd "$(dirname "$0")" && pwd)"
    cd "$_k2_gates_dir/.."
    # shellcheck source=scripts/lib/rust-pin.sh
    source "$_k2_gates_dir/lib/rust-pin.sh"
    # shellcheck source=scripts/lib/compute-tier.sh
    source "$_k2_gates_dir/lib/compute-tier.sh"
    # shellcheck source=scripts/lib/linux-gate-spec.sh
    source "$_k2_gates_dir/lib/linux-gate-spec.sh"
    # shellcheck source=scripts/lib/release-gates.sh
    source "$_k2_gates_dir/lib/release-gates.sh"
    k2rg_gates_only "${2:-HEAD}"
    exit $?
fi

if [ "${1:-}" = "--check-bundle" ]; then
    _k2_cb_dir="$(cd "$(dirname "$0")" && pwd)"
    # shellcheck source=scripts/lib/release-resume.sh
    source "$_k2_cb_dir/lib/release-resume.sh"
    k2_check_last_bundle "$_k2_cb_dir/.." "${2:-}"
    exit $?
fi

# Dry release (rehearsal): --dry-run as the first argument, or
# K2_RELEASE_DRY=1. scripts/lib/release-dry.sh has what runs, what is
# skipped and what only prints "[dry] would: ...".
if [ "${1:-}" = "--dry-run" ]; then
    K2_RELEASE_DRY=1
    shift
fi
case "${K2_RELEASE_DRY:-0}" in
    0|1) K2_RELEASE_DRY="${K2_RELEASE_DRY:-0}"; export K2_RELEASE_DRY ;;
    *) echo "ERROR: K2_RELEASE_DRY must be 0 or 1 (got ${K2_RELEASE_DRY})" >&2; exit 1 ;;
esac
# shellcheck source=scripts/lib/release-dry.sh
source "$(cd "$(dirname "$0")" && pwd)/lib/release-dry.sh"
# Per-step timings (scripts/lib/release-timer.sh): every numbered step and
# its sub-steps, machine time apart from waiting for a person, to
# <audit dir>/<version>/timings.jsonl; a table at the end of every run,
# failed ones too. scripts/release-timings.sh <version> reads them back.
# The timer never stops a release, not even when it is missing.
# shellcheck source=scripts/lib/release-timer.sh
if ! source "$(cd "$(dirname "$0")" && pwd)/lib/release-timer.sh"; then
    echo "WARNING: scripts/lib/release-timer.sh did not load: this run records no step timings." >&2
    _rt_init() { :; }; _rt_step() { :; }; _rt_start() { :; }; _rt_end() { :; }
    _rt_mark() { :; }; _rt_skip() { :; }; _rt_finish() { :; }; _rt_span() { :; }
fi

# Staple with retry: after `notarytool --wait` reports Accepted, the ticket
# can take a minute to propagate to CloudKit — a premature staple fails with
# "could not find ticket" (Error 65). Retry instead of dying (killed the
# 0.40.23 release on first attempt).
staple_with_retry() {
    local target="$1"
    local attempt
    for attempt in 1 2 3 4 5; do
        if xcrun stapler staple "$target"; then
            return 0
        fi
        echo "  staple attempt ${attempt} failed (ticket not propagated yet?) — retrying in 30s..."
        sleep 30
    done
    echo "FATAL: stapling $target failed after 5 attempts" >&2
    return 1
}

VERSION="${1:-}"
NOTES_FILE="${2:-}"
if [ -z "$VERSION" ]; then
    echo "Usage: ./scripts/release.sh [--dry-run] <version> [notes-file]" >&2
    echo "Example: ./scripts/release.sh 0.25.0 release-notes.md" >&2
    echo "--dry-run (or K2_RELEASE_DRY=1): a rehearsal in a scratch worktree; nothing is published." >&2
    echo "" >&2
    echo "If notes-file is provided, its contents are used as GitHub release notes." >&2
    echo "Otherwise, a placeholder is used (edit on GitHub after release)." >&2
    exit 1
fi
# A version is x.y.z, or a release candidate x.y.z-rc.N (0.47.5): always
# held, a prerelease, never Latest, no feed or note moves
# (scripts/lib/rc-version.sh; checked again in the dry run's own run).
# shellcheck source=scripts/lib/rc-version.sh
source "$(cd "$(dirname "$0")" && pwd)/lib/rc-version.sh"
if ! k2rc_valid "$VERSION"; then
    echo "FATAL: '$VERSION' is not a version: x.y.z, or a release candidate x.y.z-rc.N (no v prefix)" >&2
    exit 1
fi
k2rc_release_preflight "$VERSION" || exit 1
_rt_init "$VERSION" "$(cd "$(dirname "$0")/.." && pwd)"
# Until the lock's trap below (and the main one at Step 0.4) replace it.
trap '_rt_finish "$?"' EXIT
_rt_step start "Lock, settings and checks before the steps"

# ── Release lock (z3mbpZ is also a K2 compute node) ──
# Its node policy has foreign_locks = ["/var/tmp/k2-release.lock"]: while
# the file exists the node takes no new jobs. Write it first, wait for a
# job already running to finish (never killed), remove it on every exit
# (only while it is still ours). scripts/release-lock.sh.
# shellcheck source=release-lock.sh
source "$(cd "$(dirname "$0")" && pwd)/release-lock.sh"
if [ "$(uname -s)" = "Darwin" ]; then
    k2_release_lock_acquire "$VERSION"
    # The later EXIT trap (below) replaces this one and also releases.
    trap '_k2_rt_rc=$?; _rt_finish "$_k2_rt_rc"; k2_release_lock_release' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    _rt_start start:node-idle "Wait for a compute job already running on this Mac"
    k2_release_wait_node_idle
    _rt_end start:node-idle
fi

# ── Dry release: the rehearsal runs in a scratch worktree, under this lock ──
# The switch execs the scratch tree's release.sh (same pid, so the lock
# stays this run's: k2_release_lock_acquire keeps a lock that names its own
# pid). Everything below then runs there.
if k2dry_on; then
    if [ "${K2_RELEASE_DRY_INNER:-0}" != 1 ]; then
        k2dry_prepare "$(cd "$(dirname "$0")/.." && pwd)" "$VERSION" "$NOTES_FILE" || exit 1
        echo "FATAL: the dry-run switch returned without starting the rehearsal" >&2
        exit 1
    fi
    k2dry_inner_check "$(cd "$(dirname "$0")/.." && pwd)" || exit 1
    trap '_k2dry_rc=$?; _rt_finish "$_k2dry_rc"; k2dry_finish "$_k2dry_rc"; k2_release_lock_release; exit "$_k2dry_rc"' EXIT
    k2dry_step start "Lock, scratch tree, .env, settings"
fi

TAG="v${VERSION}"
SIGNING_IDENTITY="Developer ID Application: LZTEK, LLC (36B8R93HXV)"
KEYCHAIN_PROFILE="K2SO-notarize"   # machine-local notarytool profile name — NOT renamed
PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/lib/release-repo.sh
source "$PROJECT_DIR/scripts/lib/release-repo.sh"
RELEASE_REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"

# ── The brand this run releases (0.46.20) ──
# K2 alone may be the repo's Latest: installs before 0.46.20 read
# releases/latest, and K5 (0.47.0, brand/k5) is released from the same repo
# with K2's update keys. So any other brand's release is created, and
# edited, with --latest=false (GH_LATEST_FLAG), Step 10.65 checks that
# releases/latest still names the last K2 release, and a brand-k2 release of
# 0.47.0 or above is refused here (scripts/k2-feed.sh preflight).
RELEASE_BRAND_ID="$(bash "$PROJECT_DIR/scripts/k2-feed.sh" brand)" \
    || { echo "FATAL: can't tell which brand this release builds (scripts/k2-feed.sh brand)" >&2; exit 1; }
bash "$PROJECT_DIR/scripts/k2-feed.sh" preflight "$VERSION" || exit 1
GH_LATEST_FLAG=()
[ "$RELEASE_BRAND_ID" = k2 ] || GH_LATEST_FLAG=(--latest=false)

# ── Release lines (scripts/lib/release-line.sh) ──
# A version whose major.minor is older than origin/main's package.json line
# (or K2_RELEASE_LINE=maintenance) is a MAINTENANCE release: Step 8.9 pushes
# release/<major.minor>, never main; Step 8.6 uploads only app/<x.y.z>/ to R2
# (never the loader or app/current.json, which stay the newest line's);
# Step 9 creates it --latest=false (K2_RELEASE_MAKE_LATEST=1: Latest, brand
# k2 only); Step 10.65 still publishes k2-feed for brand k2. The signer must
# have the line open (sudo k2sign-admin open-line <major.minor> --from-tag v<x.y.z>).
# shellcheck source=scripts/lib/release-line.sh
source "$PROJECT_DIR/scripts/lib/release-line.sh"
k2rl_init "$VERSION" || exit 1
k2rl_preflight "$RELEASE_REPO" "$RELEASE_BRAND_ID" || exit 1
k2rl_banner

# K5's own feeds. Brand k5 only: a brand-k2
# release never enters these blocks. The disk image is the successor note's
# macOS download, so it gets its own U2 signature (approved at Step 1.55,
# signed at Step 9); Step 10.8 puts the release on dl.k5.dev and the GitHub
# fallback tag, then writes release-complete.json (scripts/k5-feed.sh).
K5_DMG_ASSET=""
K5_FEEDS_FAILED=""
K5_FEEDS_HELD=""
K5_FEEDS_DEFERRED=""
# The beta feed (k5-beta-feed, Step 10.8): why it didn't move this run, for
# the summary (empty: it moved, or this run doesn't move it).
K5_BETA_NOT_MOVED=""
if [ "$RELEASE_BRAND_ID" = k5 ]; then
    K5_DMG_ASSET="$(node "$PROJECT_DIR/scripts/brand-values.mjs" shell | sed -n "s/^BRAND_PRODUCT='\\(.*\\)'\$/\\1/p")_${VERSION}_aarch64.dmg"
    [ "$K5_DMG_ASSET" = "K5_${VERSION}_aarch64.dmg" ] || { echo "FATAL: brand k5's disk image would be $K5_DMG_ASSET" >&2; exit 1; }
fi

# Notarization auth (0.39.45): prefer DIRECT App Store Connect API-key
# auth when the env provides it — the keychain profile lives in the
# data-protection keychain, which headless/agent sessions can't read
# (notarytool reports "No Keychain password item found" even though the
# profile exists/validates). Set in .env:
#   ASC_API_KEY_P8=/path/to/AuthKey_XXXX.p8
#   ASC_API_KEY_ID=XXXXXXXXXX
#   ASC_API_ISSUER=<issuer-uuid>
# Falls back to --keychain-profile K2SO-notarize when unset.
notary_auth_args() {
    if [ -n "${ASC_API_KEY_P8:-}" ] && [ -n "${ASC_API_KEY_ID:-}" ] && [ -n "${ASC_API_ISSUER:-}" ]; then
        printf '%s\n' --key "$ASC_API_KEY_P8" --key-id "$ASC_API_KEY_ID" --issuer "$ASC_API_ISSUER"
    else
        printf '%s\n' --keychain-profile "$KEYCHAIN_PROFILE"
    fi
}

# Overlapped notarization (k2-node beside the app; Steps 4 and 8.55).
# shellcheck source=scripts/lib/notary.sh
source "$PROJECT_DIR/scripts/lib/notary.sh"

# rustup installs cargo at ~/.cargo/bin, which interactive shells source
# via .zshrc / .bashrc. `bun run tauri build` spawns a non-interactive
# subshell that does NOT source those, so cargo appears missing. Prepend
# explicitly to survive that spawn path.
if [ -d "$HOME/.cargo/bin" ] && ! command -v cargo >/dev/null 2>&1; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: cargo not found on PATH. Install rustup or export PATH manually." >&2
    exit 1
fi

echo "═══════════════════════════════════════════════════"
echo "  K2 Release: ${TAG}  →  ${RELEASE_REPO}"
if k2dry_on; then echo "  DRY RUN: a rehearsal; nothing below is published"; fi
echo "═══════════════════════════════════════════════════"

# Load .env file if present (K2_GMAIL_CLIENT_ID / K2_GMAIL_CLIENT_SECRET
# for option_env! into k2-daemon mail OAuth defaults — required so Linux CI
# secrets match). It must NOT hold the signing key or its password: `set -a`
# exports everything to every build below (k2u_env_guard refuses).
if [ -f "$PROJECT_DIR/.env" ]; then
    set -a
    # shellcheck disable=SC1091
    source "$PROJECT_DIR/.env"
    set +a
    echo "Loaded .env"
fi
# The names this release gives the Mac app and its files, from the brand
# (K2_BRAND_DIR, else brand/k2: K2.app, K2.app.tar.gz, K2_<v>_aarch64.dmg,
# latest.json, ...). scripts/lib/release-names.sh lists them, and what a
# brand other than k2 needs before it may release (still dark).
# shellcheck source=scripts/lib/release-names.sh
source "$PROJECT_DIR/scripts/lib/release-names.sh"
k2rn_load "$PROJECT_DIR" "$VERSION" || exit 1
k2rn_release_check || exit 1
# The brand mark gate's brand, decided now (0.47.3): a wrong brand (k2 at
# 0.47.0+, a brand folder that isn't there) stops the release before any
# compute job or Mac build, not at Step 5 or 9a.
# shellcheck source=scripts/lib/brand-mark-gate.sh
source "$PROJECT_DIR/scripts/lib/brand-mark-gate.sh"
K2BM_PREFLIGHT_BRAND="$(k2bm_release_brand "$VERSION")" \
    || { echo "FATAL: the brand mark gate can't tell which brand ${VERSION}'s binaries must carry (above); nothing was built" >&2; exit 1; }
if [ -n "$K2BM_PREFLIGHT_BRAND" ] && [ "$K2BM_PREFLIGHT_BRAND" != "$K2RN_BRAND_ID" ]; then
    echo "FATAL: the brand mark gate wants $K2BM_PREFLIGHT_BRAND, but this release's names are brand $K2RN_BRAND_ID; nothing was built" >&2
    exit 1
fi
# The Windows scripts (windows-nsis-build.sh, windows-patch-latest-json.sh) take the
# setup's name from here rather than reading the brand again.
export K2RN_SETUP_EXE K2RN_BRAND_ID
if [ "$K2RN_BRAND_ID" != k2 ]; then
    echo "Brand ${K2RN_BRAND_ID} (${K2RN_BRAND_DIR}): ${K2RN_APP} (${K2RN_BUNDLE_ID}), ${K2RN_APP_TARBALL}, ${K2RN_DMG}, ${K2RN_APP_MANIFEST}"
fi
# ── Deferred legs (scripts/release-exceptions.tsv, Kessel Steward 12-09) ──
# A leg (the Intel Mac app, the Linux builds) is left out of this run only
# by a "deferred" row for exactly this version in the committed exception
# file, read by k2rn_load above; it is added later from the same tag
# (K2_DEFERRED_ADD_CMD). Every other version builds every leg. A real run
# reads only the committed file: an uncommitted edit stops it here.
K2_DEFERRED_ADD_CMD="bash scripts/release-add-deferred.sh ${VERSION} <intel-mac|linux>"
if [ "$K2_RELEASE_DRY" = 1 ]; then
    k2rn_exceptions_committed "$PROJECT_DIR" 2>/dev/null \
        || echo "  ⚠ [dry] scripts/release-exceptions.tsv is not as committed: a real run stops here." >&2
else
    k2rn_exceptions_committed "$PROJECT_DIR" || exit 1
fi
k2_deferred_banner() {
    [ -n "$K2RX_DEFERRED" ] || return 0
    echo ""
    echo "  ════════════════════════════════════════════════════════════════════"
    [ "$K2RN_INTEL_DEFERRED" = 1 ] && echo "  ⚠ NO INTEL MAC APP for ${VERSION} (exception file)"
    [ "$K2RN_INTEL_DEFERRED" = 1 ] && echo "      why: ${K2RX_INTEL_MAC_REASON}"
    [ "$K2RN_LINUX_DEFERRED" = 1 ] && echo "  ⚠ NO LINUX BUILDS for ${VERSION} (exception file)"
    [ "$K2RN_LINUX_DEFERRED" = 1 ] && echo "      why: ${K2RX_LINUX_REASON}"
    echo "  ⚠ DEFERRED: ${K2RX_DEFERRED} — run ${K2_DEFERRED_ADD_CMD} to add them (from the same tag)"
    echo "  This release is never GitHub's Latest, and K5's feed pointers and release-complete.json are held."
    echo "  ════════════════════════════════════════════════════════════════════"
}
k2_deferred_banner
# A release with a deferred leg is never GitHub's Latest, whatever the brand
# (releases/latest stays where it is; Kessel Steward 12-09).
if [ -n "$K2RX_DEFERRED" ]; then
    GH_LATEST_FLAG=(--latest=false)
fi
# ── Held release (K2_RELEASE_HOLD=1; scripts/lib/release-hold.sh) ──
# Last to touch GH_LATEST_FLAG: a held release is never Latest; promote
# makes it Latest later only if this run would have (K2RH_LATEST_INTENT).
# shellcheck source=scripts/lib/release-hold.sh
source "$PROJECT_DIR/scripts/lib/release-hold.sh"
k2rh_init || exit 1
# shellcheck source=scripts/require-mail-oauth-build-env.sh
source "$PROJECT_DIR/scripts/require-mail-oauth-build-env.sh"
# Shared build step (also sources macos-daemon-helper-app.sh).
# shellcheck source=scripts/lib/build-binaries.sh
source "$PROJECT_DIR/scripts/lib/build-binaries.sh"
# The Intel Mac's app (Step 7.2, 0.47.0): Steps 2–7's commands for the
# x86_64 build (Steps 3–6 below stay inline for the Apple silicon app).
# shellcheck source=scripts/lib/release-mac.sh
source "$PROJECT_DIR/scripts/lib/release-mac.sh"
# The brand's disk image background (Step 6), checked now rather than after
# notarizing: a brand with look.icons must have its own (no "Drag K2").
k2_dmg_background >/dev/null || exit 1
# Linux builds on K2 Compute (K2_LINUX_BUILDS; see "Linux builds on K2
# Compute" below).
# shellcheck source=scripts/lib/compute-release.sh
source "$PROJECT_DIR/scripts/lib/compute-release.sh"
# shellcheck source=scripts/lib/release-upload.sh
source "$PROJECT_DIR/scripts/lib/release-upload.sh"
# The client path (K2_CI_PATH=client): k2 ci release + k2-signer.
# shellcheck source=scripts/lib/ci-client-release.sh
source "$PROJECT_DIR/scripts/lib/ci-client-release.sh"
# The Rust pin (rust-toolchain.toml; Step 0.4 and the compute jobs' needs).
# shellcheck source=scripts/lib/rust-pin.sh
source "$PROJECT_DIR/scripts/lib/rust-pin.sh"
# The pre-flight gates on K2 Compute (K2_RELEASE_GATES; Step 0.5).
# shellcheck source=scripts/lib/compute-tier.sh
source "$PROJECT_DIR/scripts/lib/compute-tier.sh"
# shellcheck source=scripts/lib/linux-gate-spec.sh
source "$PROJECT_DIR/scripts/lib/linux-gate-spec.sh"
# shellcheck source=scripts/lib/release-gates.sh
source "$PROJECT_DIR/scripts/lib/release-gates.sh"
# Wait loops: one line, then dots, a status line every few minutes.
# shellcheck source=scripts/lib/wait-progress.sh
source "$PROJECT_DIR/scripts/lib/wait-progress.sh"
# Step 10.6: the Linux SHA256SUMS check, and saying so when Arch fails.
# shellcheck source=scripts/lib/linux-sums-step.sh
source "$PROJECT_DIR/scripts/lib/linux-sums-step.sh"
# Gmail is required OOTB (a customer box hit invalid_client). MS is optional unless set above.
require_mail_oauth_build_env
# The partner zone list (cross-brand sign-in, 0.46.20) is required too: from
# this Mac's .env (VITE_K2_SERVED_ZONES, never printed); it reaches the
# Linux app as a vault secret, Windows as a copied file, the web bundle
# from this shell. A release app without it signs in to no partner server.
# shellcheck source=scripts/require-served-zones-build-env.sh
source "$PROJECT_DIR/scripts/require-served-zones-build-env.sh"
require_served_zones_build_env

# The update-signing key is read only inside scripts/lib/sign-updater.sh,
# at each signing step (prd-security-sweep-0464-v1 SS2/A7). Refuse to run
# when it was exported (an old .env line or shell profile): every build
# script, test and package in this run would inherit it.
# shellcheck source=scripts/lib/sign-updater.sh
source "$PROJECT_DIR/scripts/lib/sign-updater.sh"
k2u_env_guard
# Test seams only. A release verifies every signature against THIS
# checkout's public keys and takes the Linux release commit from THIS
# checkout's tag; a leftover override (a test shell, .env) would move either
# somewhere else without a word.
for _k2_seam in K2_UPDATER_SRC_ROOT K2_SIGN_SOURCE_DIR K2SIGN_TEST_ROOT K2_SIGN_APPROVE_CMD K2SA_HELPER K2SA_OPEN K2SA_NOTIFY K2SA_PHONE_CMD K2_SIGNER_CMD K2_SIGNER_TEST_ROOT K2_WIN_SIGN_CMD K2_AC_GATE_ROOTS K2_WIN_SMOKE_ARGS K2_AC_POLICY_FILE K2_AC_7ZZ K2_GH_BIN; do
    if [ -n "${!_k2_seam:-}" ]; then
        echo "ERROR: $_k2_seam is set (${!_k2_seam}). It is a test seam: a release checks signatures and the release tag against this checkout only. Unset it and run again." >&2
        exit 1
    fi
done
unset _k2_seam
# The Windows signing hold (scripts/lib/windows-sign-broker.sh) is this run's
# own, set at Step 0.5 while the gate jobs run; never one from the caller.
unset K2_WIN_SIGN_HOLD
# So is Step 2's stop check (a command name): never one from the caller.
unset K2_MAC_BUILD_STOP_CHECK
K2_SIGNER="${K2_SIGNER:-k2sign}"
case "$K2_SIGNER" in
    k2sign|keychain) export K2_SIGNER ;;
    *) echo "ERROR: K2_SIGNER must be k2sign or keychain (got $K2_SIGNER)" >&2; exit 1 ;;
esac
# The K5 web bundle's manifest (Step 8.65): only the signing user checks a
# manifest before it signs it, so the keychain stopgap never signs one.
K2_WEB_MANIFEST_K5="${K2_WEB_MANIFEST_K5:-0}"
case "$K2_WEB_MANIFEST_K5" in
    0) ;;
    1) [ "$K2_SIGNER" = k2sign ] || { echo "ERROR: K2_WEB_MANIFEST_K5=1 needs K2_SIGNER=k2sign (the signing user checks the manifest before it signs it)" >&2; exit 1; } ;;
    *) echo "ERROR: K2_WEB_MANIFEST_K5 must be 0 or 1 (got $K2_WEB_MANIFEST_K5)" >&2; exit 1 ;;
esac
# shellcheck source=scripts/lib/sign-approve.sh
source "$PROJECT_DIR/scripts/lib/sign-approve.sh"
# Dry run: placeholders for the update-key signatures and no approval
# session (scripts/lib/release-dry.sh says why). Nothing in a real run.
k2dry_install_overrides

cd "$PROJECT_DIR"

# shellcheck source=scripts/lib/release-preflight.sh
source "$PROJECT_DIR/scripts/lib/release-preflight.sh"
# Free-space preflight (default 45 GB) before any build or Step 1.55 approval
# card. Never deletes anything; lists the biggest target/ folders when low.
k2_release_check_free_space "$PROJECT_DIR" || exit 1
# The macOS check's own target dir (scripts/lib/release-gates.sh), cold:
# its first full check needs room of its own (K2_RELEASE_MAC_CHECK_FREE_GB,
# default 20), on its own mount when K2_RELEASE_MAC_CHECK_DIR is elsewhere.
if [ -z "${K2_RELEASE_RESUME:-}" ] && [ "$(k2rg_mode)" = compute ] && [ "${K2_RELEASE_MAC_CHECK:-local}" = local ] \
    && k2rg_mac_check_bg_on && k2rg_mac_check_cold "$PROJECT_DIR"; then
    k2_release_check_extra_space "$PROJECT_DIR" "$(k2rg_mac_check_dir "$PROJECT_DIR")" "${K2_RELEASE_MAC_CHECK_FREE_GB:-20}" "the macOS check's first build" || exit 1
fi

# shellcheck source=scripts/lib/release-resume.sh
source "$PROJECT_DIR/scripts/lib/release-resume.sh"
# shellcheck source=scripts/lib/release-pin-hashes.sh
source "$PROJECT_DIR/scripts/lib/release-pin-hashes.sh"
# shellcheck source=scripts/lib/release-intel-compute.sh
source "$PROJECT_DIR/scripts/lib/release-intel-compute.sh"
K2_BUILD_RECORD="$PROJECT_DIR/$K2RR_RECORD_REL"
K2_SIGN_PINS_FILE="${K2_SIGN_PINS_FILE:-$PROJECT_DIR/$K2RP_PINS_REL}"

# Resume after a successful build+notarize when a later step flakes or a
# check script was fixed without touching built inputs:
#   K2_RELEASE_RESUME=5    — reuse built/signed/notarized .app (verified vs build record); run 5+
#   K2_RELEASE_RESUME=6    — reuse verified .app + Step 5 tarball/sigs; run 6+
#   K2_RELEASE_RESUME=7    — reuse verified .app + tarball + Step 6 DMG; run 7+
#   K2_RELEASE_RESUME=7.5  — skip 0.5–7; run pairing smoke + publish
#   K2_RELEASE_RESUME=8    — skip 0.5–7.5; publish only
# Either way Step 1.55 (the signing approval) still runs: same base reuses
# the session; a script-fix commit prompts a quick --replace approval.
SKIP_BUILD=0
SKIP_SMOKE=0
RESUME_STEP=0
case "${K2_RELEASE_RESUME:-}" in
  "") ;;
  5)   RESUME_STEP=5 ;;
  6)   RESUME_STEP=6 ;;
  7)   RESUME_STEP=7 ;;
  7.5) SKIP_BUILD=1 ;;
  8)   SKIP_BUILD=1; SKIP_SMOKE=1 ;;
  *)
    echo "ERROR: K2_RELEASE_RESUME must be 5, 6, 7, 7.5 or 8 (got ${K2_RELEASE_RESUME})" >&2
    exit 1
    ;;
esac
if [ "$RESUME_STEP" -ge 5 ]; then
    k2_resume_verify "$K2_BUILD_RECORD" "$PROJECT_DIR" "$RESUME_STEP" "$VERSION" "$K2RN_BRAND_ID" \
        "target/release/bundle/macos/${K2RN_APP}" \
        "target/release/bundle/macos/${K2RN_APP_TARBALL}" \
        "target/release/bundle/dmg/${K2RN_DMG}" || exit 1
    echo "K2_RELEASE_RESUME=${K2_RELEASE_RESUME} — reusing verified signed+notarized ${K2RN_APP}; starting at Step ${RESUME_STEP}"
fi
if [ "$SKIP_BUILD" = 1 ]; then
    DMG_RESUME="target/release/bundle/dmg/${K2RN_DMG}"
    if [ ! -f "$DMG_RESUME" ]; then
        echo "ERROR: K2_RELEASE_RESUME=${K2_RELEASE_RESUME} but missing $DMG_RESUME" >&2
        exit 1
    fi
    echo "K2_RELEASE_RESUME=${K2_RELEASE_RESUME} — skipping build/sign/notarize; using $DMG_RESUME"
fi
if [ -z "${K2_RELEASE_RESUME:-}" ] || [ "${RESUME_STEP:-0}" = 5 ]; then
    k2_release_pin_reset "$K2_SIGN_PINS_FILE" "$VERSION" || exit 1
fi

# The files Step 8.9 commits as the release commit. The shadow compute builds
# use HEAD plus these same files, so they build what will be tagged.
RELEASE_COMMIT_FILES=(
    package.json src-tauri/tauri.conf.json cli/k2 cli/src/prelude.sh Cargo.lock
    src-tauri/Cargo.toml crates/k2-core/Cargo.toml crates/k2-daemon/Cargo.toml
    crates/k2-menubar/Cargo.toml crates/k2-client/Cargo.toml
    WHATS_NEW.md
    NOTICE.md resources/THIRD-PARTY-NOTICES.md
)
# Version-bump files Step 1 / 1.6c mutate (RELEASE_COMMIT_FILES minus
# WHATS_NEW.md, which operators often edit by hand before running release.sh;
# WHATS_NEW.md is only restored on pre-8.9 exit if Step 1.5 ran whatsnew.sh build).
RELEASE_BUMP_FILES=(
    package.json src-tauri/tauri.conf.json cli/k2 cli/src/prelude.sh Cargo.lock
    src-tauri/Cargo.toml crates/k2-core/Cargo.toml crates/k2-daemon/Cargo.toml
    crates/k2-menubar/Cargo.toml crates/k2-client/Cargo.toml
    NOTICE.md resources/THIRD-PARTY-NOTICES.md
)
# Tracked brand-generated files that a non-k2 build (viteBrandValues in
# Step 2 / 7.2 / 8.6 / 8.65, or k2_mac_brand_begin) rewrites in the checkout.
# Step 8.9 never commits them, so leaving them switched to K5 poisons the next
# run's Step 0.5 vitest gates (~400 brand-text tests fail).
RELEASE_BRAND_GENERATED_FILES=(
    src/renderer/lib/brand.generated.ts
    src/renderer/lib/hosts.generated.ts
    src-tauri/Info.plist
)
RELEASE_LEFTOVER_FILES=(
    "${RELEASE_BUMP_FILES[@]}"
    "${RELEASE_BRAND_GENERATED_FILES[@]}"
)
K2_RELEASE_TOUCHED_BUMP=0
K2_RELEASE_TOUCHED_WHATSNEW=0
K2_RELEASE_COMMITTED_89=0
K2_RELEASE_CLEAN_WHATSNEW=0
K2_RELEASE_CLEAN_BRAND_FILES=()

k2_release_is_leftover_file() {
    local f
    for f in "${RELEASE_LEFTOVER_FILES[@]}"; do
        [ "$f" = "$1" ] && return 0
    done
    return 1
}

# Snapshot which brand-generated files and WHATS_NEW.md started clean so
# EXIT cleanup only restores files this run itself dirtied.
k2_release_snapshot_clean_files() {
    local f
    K2_RELEASE_CLEAN_BRAND_FILES=()
    for f in "${RELEASE_BRAND_GENERATED_FILES[@]}"; do
        if git -C "$PROJECT_DIR" ls-files --error-unmatch -- "$f" >/dev/null 2>&1 \
            && git -C "$PROJECT_DIR" diff --quiet HEAD -- "$f" 2>/dev/null; then
            K2_RELEASE_CLEAN_BRAND_FILES+=("$f")
        fi
    done
    K2_RELEASE_CLEAN_WHATSNEW=0
    if git -C "$PROJECT_DIR" ls-files --error-unmatch -- WHATS_NEW.md >/dev/null 2>&1 \
        && git -C "$PROJECT_DIR" diff --quiet HEAD -- WHATS_NEW.md 2>/dev/null; then
        K2_RELEASE_CLEAN_WHATSNEW=1
    fi
}

# Preflight (before Step 0.5 submits compute jobs and before Step 1.55 asks
# for approval): catch uncommitted bump/brand leftovers from an earlier failed
# or killed release run. Leftovers make k2rg_submit_all pass --dirty and fail
# brand-text vitest tests against HEAD + dirty K5 brand files.
# Default: refuse loudly with the exact leftover list and recovery command.
# K2_RELEASE_CLEAN_LEFTOVERS=1: restore ONLY when every dirty tracked file
# (aside from an optional hand-edited WHATS_NEW.md) is in RELEASE_LEFTOVER_FILES;
# if any other tracked file is dirty, still refuse rather than partially wiping.
k2_release_leftovers_preflight() {
    local dirty leftovers=() others=() f
    dirty="$(git -C "$PROJECT_DIR" diff --name-only HEAD 2>/dev/null || true)"
    while IFS= read -r f; do
        [ -n "$f" ] || continue
        [ "$f" = "WHATS_NEW.md" ] && continue
        if k2_release_is_leftover_file "$f"; then
            leftovers+=("$f")
        else
            others+=("$f")
        fi
    done <<< "$dirty"

    if [ "${#leftovers[@]}" -gt 0 ]; then
        if [ "${K2_RELEASE_CLEAN_LEFTOVERS:-0}" = 1 ]; then
            if [ "${#others[@]}" -gt 0 ]; then
                echo "FATAL: K2_RELEASE_CLEAN_LEFTOVERS=1 refused: checkout has both release leftovers and other uncommitted changes:" >&2
                printf '  leftover: %s\n' "${leftovers[@]}" >&2
                printf '  other:    %s\n' "${others[@]}" >&2
                echo "  Commit, stash, or restore them by hand, then re-run." >&2
                return 1
            fi
            git -C "$PROJECT_DIR" reset -q HEAD -- "${leftovers[@]}" 2>/dev/null || true
            git -C "$PROJECT_DIR" checkout -- "${leftovers[@]}"
            echo "  Cleaned ${#leftovers[@]} release bump/brand leftover file(s) back to HEAD (K2_RELEASE_CLEAN_LEFTOVERS=1)."
        else
            echo "FATAL: checkout has ${#leftovers[@]} uncommitted release bump/brand leftover file(s) from an earlier run:" >&2
            printf '  - %s\n' "${leftovers[@]}" >&2
            if [ "${#others[@]}" -gt 0 ]; then
                echo "  (plus ${#others[@]} other uncommitted tracked file(s): ${others[*]})" >&2
            fi
            echo "  Step 0.5 gates would test HEAD plus these uncommitted files (breaking brand-text vitest tests)." >&2
            echo "  Restore them first:" >&2
            echo "    git checkout -- ${leftovers[*]}" >&2
            if [ "${#others[@]}" -eq 0 ]; then
                echo "  Or re-run with K2_RELEASE_CLEAN_LEFTOVERS=1 to restore these exact leftovers automatically." >&2
            fi
            return 1
        fi
    fi
    k2_release_snapshot_clean_files
}

# Apply Step 1's version bump and notice tag updates to the working tree.
# Shared with Step 8.9 so a K2_RELEASE_RESUME=7.5|8 run after a restored
# pre-8.9 failure still commits the bumped version.
k2_release_apply_version_bump() {
    K2_RELEASE_TOUCHED_BUMP=1
    sed -i '' "s/\"version\": \"[^\"]*\"/\"version\": \"${VERSION}\"/" package.json src-tauri/tauri.conf.json
    sed -i '' "s/^version = \"[^\"]*\"/version = \"${VERSION}\"/" \
        src-tauri/Cargo.toml \
        crates/k2-core/Cargo.toml \
        crates/k2-daemon/Cargo.toml \
        crates/k2-menubar/Cargo.toml \
        crates/k2-client/Cargo.toml
    # cli/k2 is built from cli/src (scripts/build-cli.sh): the version line is
    # in the prelude part, and the join puts it into cli/k2.
    sed -i '' "s/K2_CLI_VERSION=\"[^\"]*\"/K2_CLI_VERSION=\"${VERSION}\"/" cli/src/prelude.sh
    bash scripts/build-cli.sh
    # The third-party notices link to K2's source at this release's tag (the
    # Public Suffix List, the MPL-2.0 shiki grammars' files): NOTICE.md and its
    # copy in resources/THIRD-PARTY-NOTICES.md, which every package ships as is.
    bash scripts/check-third-party-notices.sh --set-tag "${VERSION}"
}

# A resumed run (K2_RELEASE_RESUME=5|6|7|7.5|8) starts from a checkout the
# failed run put back (pre-8.9 cleanup: the bump files and WHATS_NEW.md), so
# before any step builds, sends or checks something at this version it
# brings back everything Steps 1 and 1.5 did, once: the version bump,
# Cargo.lock (cargo update --workspace --offline; fatal, never a stale lock)
# and WHATS_NEW.md (whatsnew.sh build). Nothing to do on the release commit
# itself (a resume after Step 8.9). Every caller goes through here: the
# resume paths before Step 1.6c / 7.5, and Step 7.9c before it resubmits.
K2_RELEASE_RESUME_BUMPED=0
k2_release_resume_bump_once() {
    [ "$K2_RELEASE_RESUME_BUMPED" = 0 ] || return 0
    if [ "$(git log -1 --format=%s HEAD)" = "chore(release): ${TAG}" ]; then
        K2_RELEASE_RESUME_BUMPED=1
        return 0
    fi
    if ! grep -q "\"version\": \"${VERSION}\"" package.json; then
        echo "  Resumed run: re-applying the version bump for ${VERSION} (the failed run put it back)..."
        k2_release_apply_version_bump
    fi
    local err
    err="$(mktemp "${TMPDIR:-/tmp}/k2-resume-lock.XXXXXX")"
    if ! cargo update --workspace --offline >/dev/null 2>"$err"; then
        echo "FATAL: cargo update --workspace --offline failed on the resumed run ($(head -c 300 "$err")): nothing is built at ${VERSION} with a stale Cargo.lock" >&2
        rm -f "$err"
        return 1
    fi
    rm -f "$err"
    if [ -d "whatsnew.d/${VERSION}" ]; then
        K2_RELEASE_TOUCHED_WHATSNEW=1
        bash scripts/whatsnew.sh build "${VERSION}" || { echo "FATAL: whatsnew.sh build ${VERSION} failed on the resumed run (above)" >&2; return 1; }
    fi
    K2_RELEASE_RESUME_BUMPED=1
}

# On any pre-8.9 exit (non-dry-run), restore tracked bump files Step 1 / 1.5
# mutated so the next run's Step 0.5 gates never see dirty bump leftovers.
# Also always restore tracked brand-generated files (brand.generated.ts,
# hosts.generated.ts, Info.plist) that started clean — Step 8.9 never commits
# them, so leaving them switched to K5 would poison the next run too.
k2_release_restore_leftovers() {
    [ "${K2_RELEASE_DRY:-0}" = 1 ] && return 0
    local restore=() f
    if [ "${K2_RELEASE_TOUCHED_BUMP:-0}" = 1 ] && [ "${K2_RELEASE_COMMITTED_89:-0}" = 0 ]; then
        for f in "${RELEASE_BUMP_FILES[@]}"; do
            if git -C "$PROJECT_DIR" ls-files --error-unmatch -- "$f" >/dev/null 2>&1 \
                && ! git -C "$PROJECT_DIR" diff --quiet HEAD -- "$f" 2>/dev/null; then
                restore+=("$f")
            fi
        done
    fi
    if [ "${K2_RELEASE_TOUCHED_WHATSNEW:-0}" = 1 ] && [ "${K2_RELEASE_CLEAN_WHATSNEW:-0}" = 1 ] && [ "${K2_RELEASE_COMMITTED_89:-0}" = 0 ]; then
        if ! git -C "$PROJECT_DIR" diff --quiet HEAD -- WHATS_NEW.md 2>/dev/null; then
            restore+=("WHATS_NEW.md")
        fi
    fi
    if [ "${#K2_RELEASE_CLEAN_BRAND_FILES[@]}" -gt 0 ]; then
        for f in "${K2_RELEASE_CLEAN_BRAND_FILES[@]}"; do
            if ! git -C "$PROJECT_DIR" diff --quiet HEAD -- "$f" 2>/dev/null; then
                restore+=("$f")
            fi
        done
    fi
    if [ "${#restore[@]}" -gt 0 ]; then
        git -C "$PROJECT_DIR" reset -q HEAD -- "${restore[@]}" 2>/dev/null || true
        if git -C "$PROJECT_DIR" checkout -- "${restore[@]}" 2>/dev/null; then
            echo "  Restored ${#restore[@]} release bump/brand file(s) to HEAD (clean checkout for the next run)." >&2
        else
            echo "  ⚠ could not restore release bump/brand file(s): ${restore[*]}" >&2
        fi
    fi
}

# A commit object for the release commit without touching HEAD or the
# real index: HEAD's tree plus the working-tree copies of
# RELEASE_COMMIT_FILES. The shadow compute builds use it.
k2_release_preview_commit() {
    local tmpd tree
    tmpd="$(mktemp -d -t k2-release-preview)"
    GIT_INDEX_FILE="$tmpd/index" git read-tree HEAD
    GIT_INDEX_FILE="$tmpd/index" git add -- "${RELEASE_COMMIT_FILES[@]}"
    tree="$(GIT_INDEX_FILE="$tmpd/index" git write-tree)"
    rm -rf "$tmpd"
    git commit-tree "$tree" -p HEAD -m "release preview ${TAG} (pre-tag builds only; never pushed to main)"
}

# ── Linux builds on K2 Compute (see the header; K2_LINUX_BUILDS) ──
_k2_lb_given="${K2_LINUX_BUILDS:-}"
K2_LINUX_BUILDS="${K2_LINUX_BUILDS:-compute}"
export K2_LINUX_BUILDS
case "$K2_LINUX_BUILDS" in
    github|shadow|compute) ;;
    *)
        echo "ERROR: K2_LINUX_BUILDS must be compute, github or shadow (got ${K2_LINUX_BUILDS})" >&2
        exit 1
        ;;
esac
# Deferred Linux (a "linux deferred" row for this version in the committed
# scripts/release-exceptions.tsv; never from the environment, which can't
# name "deferred" above): no Linux is built anywhere for this run. K2
# Compute submits nothing (1.6c/7.9c skip: k2_compute_on is false), the
# tag-push workflows exit at their gate job (they read the same file at
# the tag), Step 10.5 signs only the Mac k2-node, Step 10.6 checks nothing,
# and no linux-* feed entry is written. Step 0.6 (the Linux build gate, a
# cargo check of the code on a compute node; nothing shipped) still runs.
if [ "$K2RN_LINUX_DEFERRED" = 1 ]; then
    case "$_k2_lb_given" in
        ""|compute) ;;
        *) echo "ERROR: K2_LINUX_BUILDS=${_k2_lb_given}, but scripts/release-exceptions.tsv defers ${VERSION}'s Linux builds: the file decides; unset K2_LINUX_BUILDS" >&2; exit 1 ;;
    esac
    K2_LINUX_BUILDS=deferred
fi
unset _k2_lb_given
# aarch64 on compute needs the hash-pinned cross toolchain (zig,
# cargo-zigbuild) and a signer that checks those hashes (Steward 11-11):
# the pre-flight sends aarch64 to GitHub when the signer doesn't
# (k2_compute_signer_check). K2_COMPUTE_ARM=github keeps it there (brand k2 only).
_k2_arm_given="${K2_COMPUTE_ARM:-}"
K2_COMPUTE_ARM="${K2_COMPUTE_ARM:-compute}"
export K2_COMPUTE_ARM
case "$K2_COMPUTE_ARM" in
    compute|github) ;;
    *)
        echo "ERROR: K2_COMPUTE_ARM must be compute or github (got ${K2_COMPUTE_ARM})" >&2
        exit 1
        ;;
esac
# Brand k5 / non-k2 (R0): Linux builds on K2 Compute only (no GitHub Linux —
# .github/workflows/app-linux.yml refuses 0.47.0+ tags). Refuse github/shadow
# unless deferred in scripts/release-exceptions.tsv, and fail closed by default
# (K2_COMPUTE_FALLBACK=0) instead of falling back to GitHub.
if [ "${K2RN_BRAND_ID:-k2}" != k2 ] && [ "$K2_LINUX_BUILDS" != deferred ]; then
    if [ "$K2_LINUX_BUILDS" != compute ]; then
        echo "ERROR: brand ${K2RN_BRAND_ID} builds Linux on K2 Compute only (K2_LINUX_BUILDS=${K2_LINUX_BUILDS} is refused: app-linux.yml refuses K5/0.47.0+ tags)." >&2
        echo "  Use K2_LINUX_BUILDS=compute, or defer Linux for ${VERSION} in scripts/release-exceptions.tsv." >&2
        exit 1
    fi
    if [ "$_k2_arm_given" = github ]; then
        echo "ERROR: brand ${K2RN_BRAND_ID} builds Linux aarch64 on K2 Compute only (K2_COMPUTE_ARM=github is refused)." >&2
        echo "  Use K2_COMPUTE_ARM=compute, or defer Linux for ${VERSION} in scripts/release-exceptions.tsv." >&2
        exit 1
    fi
fi
unset _k2_arm_given
# Which path builds and signs them (see the header): scripts or client.
K2_CI_PATH="${K2_CI_PATH:-scripts}"
export K2_CI_PATH
case "$K2_CI_PATH" in
    scripts|client) ;;
    *) echo "ERROR: K2_CI_PATH must be scripts or client (got ${K2_CI_PATH})" >&2; exit 1 ;;
esac
k2_ci_client() { [ "$K2_CI_PATH" = client ]; }
_k2_fb_default=1
[ "${K2RN_BRAND_ID:-k2}" != k2 ] && _k2_fb_default=0
K2_COMPUTE_FALLBACK="${K2_COMPUTE_FALLBACK:-$_k2_fb_default}"
unset _k2_fb_default
case "$K2_COMPUTE_FALLBACK" in
    0|1) ;;
    *) echo "ERROR: K2_COMPUTE_FALLBACK must be 1 or 0 (got ${K2_COMPUTE_FALLBACK})" >&2; exit 1 ;;
esac
K2_SHADOW_STATE=""
K2_SHADOW_NOTE=""
K2_SHADOW_LATE=0
# What fell back to GitHub and why ("" = nothing did). Said loudly when it
# happens and again in the final summary.
K2_COMPUTE_FELL_BACK=""

# Compute mode under the signing user (K2_SIGNER=k2sign, prd-signing-user-v1
# S3b): at Step 10.5 the signer takes the node-signed receipts (L1 and V1,
# plus L2 and V2 for aarch64) and checks them against the node keys and
# controller IT pinned. Those nodes and the controller must be pinned there,
# and each verify job must run on its own node: the signer requires the dual
# build. Read-only (k2sign compute-pins). <arch>: x86_64 or aarch64.
k2_compute_signer_check() {
    local arch="${1:-x86_64}" l1 v1 lab vlab pins
    if [ "$arch" = aarch64 ]; then
        l1="$(k2cr_arm_node)" v1="$(k2cr_arm_verify_node)" lab=L2 vlab=V2
    else
        l1="$(k2cr_x86_node)" v1="$(k2cr_verify_node)" lab=L1 vlab=V1
    fi
    if [ "${K2_COMPUTE_OAUTH:-secret}" != secret ]; then
        echo "ERROR: K2_COMPUTE_OAUTH=${K2_COMPUTE_OAUTH}, but the signing user signs a compute-built daemon only from" >&2
        echo "  secret jobs (the OAuth values from the vault): a job with them in --env may share the node's caches." >&2
        return 1
    fi
    if [ -z "$v1" ]; then
        echo "ERROR: no $vlab node, but the signing user (K2_SIGNER=k2sign) signs a compute-built" >&2
        echo "  daemon only with the dual build on a second node. Name a verify node, or use K2_LINUX_BUILDS=shadow." >&2
        return 1
    fi
    if ! pins="$(k2u_compute_pins)"; then
        echo "ERROR: the signing user can't list its K2 Compute pins (k2sign compute-pins). Re-run" >&2
        echo "  scripts/k2sign/install.sh from this commit (S3b), then pin the nodes (docs/release/updater-key-ceremony.md)." >&2
        return 1
    fi
    # aarch64: the signer must check the cross toolchain hashes, and pin
    # the same ones as this checkout (scripts/ci/cross-pins.sh).
    local zig="" zb="" bdir=""
    # The brand folder every compute job builds (0.47.3): the signer's
    # policy must list it (compute_brand_dirs), or it refuses the daemons.
    case "${K2_BRAND_DIR:-}" in ""|brand/k2|brand/k2/) ;; *) bdir="${K2_BRAND_DIR%/}" ;; esac
    if [ "$arch" = aarch64 ]; then
        zig="$(sed -n 's/^K2_CROSS_ZIG_SHA256_X86_64="\([0-9a-f]*\)"$/\1/p' "$PROJECT_DIR/scripts/ci/cross-pins.sh" 2>/dev/null)"
        zb="$(sed -n 's/^K2_CROSS_ZIGBUILD_CRATE_SHA256="\([0-9a-f]*\)"$/\1/p' "$PROJECT_DIR/scripts/ci/cross-pins.sh" 2>/dev/null)"
    fi
    python3 -I - "$pins" "$l1" "$v1" "$lab" "$vlab" "$arch" "$zig" "$zb" "$bdir" <<'PY'
import json, os, sys
p, l1, v1, lab, vlab = json.loads(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
arch, zig, zb, bdir = sys.argv[6], sys.argv[7], sys.argv[8], sys.argv[9]
names = {n["name"] for n in p.get("nodes") or []}
bad = []
if bdir and bdir not in (p.get("brand_dirs") or []):
    bad.append("the signing user doesn't take compute builds of %s (its compute_brand_dirs: %s): re-run "
               "sudo bash scripts/k2sign/install.sh from this commit" % (bdir, " ".join(p.get("brand_dirs") or []) or "none"))
if arch == "aarch64":
    cross = p.get("aarch64_cross")
    if not isinstance(cross, dict):
        bad.append("the signing user doesn't check the aarch64 cross toolchain hashes (an older signer): re-run "
                   "sudo bash scripts/k2sign/install.sh from this commit")
    elif not zig or not zb:
        bad.append("this checkout's scripts/ci/cross-pins.sh has no zig / cargo-zigbuild hashes")
    else:
        if cross.get("zig_tarball_sha256") != zig:
            bad.append("the signing user pins another zig tarball (%s…) than scripts/ci/cross-pins.sh (%s…)"
                       % (str(cross.get("zig_tarball_sha256"))[:12], zig[:12]))
        if cross.get("cargo_zigbuild_crate_sha256") != zb:
            bad.append("the signing user pins another cargo-zigbuild crate (%s…) than scripts/ci/cross-pins.sh (%s…)"
                       % (str(cross.get("cargo_zigbuild_crate_sha256"))[:12], zb[:12]))
if not p.get("controller"):
    bad.append("no controller pinned: sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-controller <controller_fp read on a node> /Users/%s/.k2/tunnel-key.pem" % os.environ.get("USER", "<you>"))
if l1 == v1:
    bad.append("%s and %s are both %s: the dual build needs two nodes" % (lab, vlab, l1))
for role, n in ((lab, l1), (vlab, v1)):
    if n not in names:
        bad.append("%s's node %s is not pinned: sudo /usr/local/libexec/k2sign/k2sign-admin pin-compute-node %s /abs/path/%s.pem <its node_fp, read on the node>" % (role, n, n, n))
if bad:
    print("ERROR: K2_LINUX_BUILDS=compute: the signing user would refuse the compute-built daemon at Step 10.5:", file=sys.stderr)
    for b in bad:
        print("  - " + b, file=sys.stderr)
    sys.exit(1)
print("  Signing user: compute builds from %s %s and %s %s for controller %s… (prd-signing-user-v1 S3b)." % (lab, l1, vlab, v1, p["controller"][:16]))
PY
}

# The repo variable LINUX_BUILDS tells the tag-push workflows who builds
# Linux: "compute-all" = daemon-binaries.yml builds nothing and app-linux.yml
# skips (this run built x86_64 AND aarch64 on compute); "compute" = only
# aarch64 builds on GitHub (x86_64 on compute); anything else or unset =
# GitHub builds both. release.sh sets it itself, right before the tag push
# (k2_linux_builds_set_var), to what this run really did, so a fallback can't
# leave GitHub building nothing.
k2_linux_builds_want_var() {
    # Deferred Linux: GitHub builds no Linux binaries either (compute-all),
    # on top of the workflows' own gate on the committed exception file.
    if [ "$K2_LINUX_BUILDS" = deferred ]; then
        printf 'compute-all'
    elif [ "$K2_LINUX_BUILDS" = compute ]; then
        if [ "$K2_COMPUTE_ARM" = compute ]; then printf 'compute-all'; else printf 'compute'; fi
    else
        printf 'github'
    fi
}
k2_linux_builds_get_var() { gh variable get LINUX_BUILDS --repo "$RELEASE_REPO" 2>/dev/null || true; }
# 0 = the variable already says <want> (unset counts as github).
k2_linux_builds_var_is() {
    local cur
    cur="$(k2_linux_builds_get_var)"
    [ "$cur" = "$1" ] || { [ -z "$cur" ] && [ "$1" = github ]; }
}
# 0 = this gh may set repo variables (repo admin).
k2_linux_builds_can_set_var() {
    [ "$(gh api "repos/$RELEASE_REPO" --jq .permissions.admin 2>/dev/null || true)" = "true" ]
}

# Every check compute mode needs before any build, for one arch. Non-zero,
# with the reasons on stderr, when that arch can't come from compute.
k2_compute_ready() {
    local arch="$1"
    if [ "$arch" = x86_64 ]; then
        case "${K2_COMPUTE_OAUTH:-secret}" in
            secret|env) ;;
            *)
                echo "ERROR: K2_LINUX_BUILDS=compute needs K2_COMPUTE_OAUTH=secret (got ${K2_COMPUTE_OAUTH}):" >&2
                echo "  a daemon built without the Gmail OAuth values must never ship." >&2
                return 1
                ;;
        esac
        # V1 on L1's node is no second build, whoever signs (Step 1.6c
        # refuses it too, in every mode).
        local l1 v1
        l1="$(k2cr_x86_node)" v1="$(k2cr_verify_node)"
        if [ -n "$v1" ] && [ "$l1" = "$v1" ]; then
            echo "  ✗ L1 and V1 are both on $l1: the dual build needs two nodes. Set K2_COMPUTE_VERIFY_NODE to another node." >&2
            return 1
        fi
        if [ "${K2_COMPUTE_EXCLUSIVE:-1}" != 1 ]; then
            echo "ERROR: K2_LINUX_BUILDS=compute needs the release builds --exclusive (K2_COMPUTE_EXCLUSIVE=${K2_COMPUTE_EXCLUSIVE}):" >&2
            echo "  the signing user refuses a build that other jobs could have run beside." >&2
            return 1
        fi
    else
        k2cr_check_arm_nodes || return 1
    fi
    # The signing user signs a compute-built daemon only on the node-signed
    # receipts it checks itself (prd-signing-user-v1 S3b). Find out now, not
    # at Step 10.5 after the release is live.
    if [ "$K2_SIGNER" = "k2sign" ]; then
        k2_compute_signer_check "$arch" || return 1
    fi
}

k2_shadow_warn() {
    echo "  ⚠ shadow (K2 Compute): $*" >&2
    K2_SHADOW_NOTE="${K2_SHADOW_NOTE:+$K2_SHADOW_NOTE; }$*"
}

# A K2 Compute problem with the x86_64 builds: GitHub builds all of Linux
# instead (compute mode; k2_compute_fallback), a warning in shadow mode.
k2_compute_problem() {
    if [ "$K2_LINUX_BUILDS" = "compute" ]; then
        k2_compute_fallback all "$*"
        return 0
    fi
    k2_shadow_warn "$*"
}

k2_compute_on() { [ "$K2_LINUX_BUILDS" = "shadow" ] || [ "$K2_LINUX_BUILDS" = "compute" ]; }

# The end of the release (K2_COMPUTE_FALLBACK=0 only): always before the
# tag, so nothing committed, tagged or published.
k2_compute_fatal() {
    echo "" >&2
    echo "  FATAL (K2 Compute, stage 1): $*" >&2
    [ -n "$K2_SHADOW_STATE" ] && echo "  FATAL: audit: ${K2_SHADOW_STATE}/summary.txt" >&2
    echo "  FATAL: nothing was pushed, tagged or published (K2_COMPUTE_FALLBACK=0)." >&2
    if [ "${K2RN_BRAND_ID:-k2}" != k2 ]; then
        echo "  FATAL: Fix the compute issue above and re-run: ./scripts/release.sh ${VERSION}" >&2
    elif [ -f "$PROJECT_DIR/target/release/bundle/dmg/${K2RN_DMG}" ]; then
        # The Mac build and notarization are done: reuse them.
        echo "  FATAL: Fix it and re-run, or let GitHub build Linux:" >&2
        echo "  FATAL:   K2_LINUX_BUILDS=github K2_RELEASE_RESUME=8 ./scripts/release.sh ${VERSION}   (8 = publish only; keeps this Mac build)" >&2
    else
        echo "  FATAL: Fix it and re-run, or let GitHub build Linux:" >&2
        echo "  FATAL:   K2_LINUX_BUILDS=github ./scripts/release.sh ${VERSION}" >&2
    fi
    exit 1
}

# Files an earlier compute run staged in DIST_DIR go (only those, never
# outside DIST_DIR), so an old build never rides along with a later release.
k2_compute_unstage() {
    # DIST_DIR is set at Step 8.5; before it nothing was staged this run.
    [ -n "${DIST_DIR:-}" ] || return 0
    local marker="$DIST_DIR/.compute-staged" f
    [ -f "$marker" ] || return 0
    while IFS= read -r f; do
        case "$f" in ""|*/*) continue ;; esac
        rm -f "$DIST_DIR/$f" "$DIST_DIR/$f.sig"
    done < "$marker"
    rm -f "$marker"
}

# Say it plainly, once: what goes to GitHub instead and why. <scope>: all
# (x86_64 and aarch64) or arm (aarch64 only). Only ever before the tag.
# K2_COMPUTE_FALLBACK=0: stop the release instead (nothing pushed yet).
k2_compute_fallback() {
    local scope="$1" _fb_default=1
    shift
    [ "${K2RN_BRAND_ID:-k2}" != k2 ] && _fb_default=0
    if [ "${K2_COMPUTE_FALLBACK:-$_fb_default}" != 1 ]; then
        k2_compute_fatal "$*"
    fi
    local what="Linux x86_64 AND aarch64"
    [ "$scope" = arm ] && what="Linux aarch64"
    {
        echo ""
        echo "  ════════════════════════════════════════════════════════════════════"
        echo "  ⚠⚠ K2 COMPUTE FAILED: ${what} FALL BACK TO GITHUB FOR THIS RELEASE ⚠⚠"
        echo "  why: $*"
        [ -n "$K2_SHADOW_STATE" ] && echo "  audit: ${K2_SHADOW_STATE}/summary.txt"
        echo "  GitHub's workflows build ${what} after the tag, and Steps 10.5/10.6 wait"
        echo "  for them (about 60-120 min more). Nothing was pushed or tagged yet."
        echo "  To stop instead next time: K2_COMPUTE_FALLBACK=0."
        echo "  ════════════════════════════════════════════════════════════════════"
        echo ""
    } >&2
    K2_COMPUTE_FELL_BACK="${K2_COMPUTE_FELL_BACK:+$K2_COMPUTE_FELL_BACK; }${what}: $*"
    if [ "$scope" = arm ]; then
        k2cr_cancel_arm || true
        K2_COMPUTE_ARM=github
    else
        k2cr_cancel_open || true
        k2ccr_cancel_open || true
        K2_LINUX_BUILDS=github
        K2_COMPUTE_ARM=github
        k2_compute_unstage
    fi
}

# The client path's pre-flight (K2_CI_PATH=client): the signing user and
# k2-signer must be ready for project k2, and `k2 ci release --plan` must
# place each set on node keys the signer accepted. Compute mode falls back
# like the scripts path; shadow mode only warns.
k2_ci_client_preflight() {
    local err="${TMPDIR:-/tmp}/k2-ci-client-ready.$$" rc=0 arm=0
    if [ "$K2_SIGNER" != k2sign ]; then
        k2_compute_problem "K2_CI_PATH=client needs K2_SIGNER=k2sign (k2-signer works under k2sign's approval session for project k2)"
        return 0
    fi
    [ "$K2_COMPUTE_ARM" = compute ] && arm=1
    K2CR_STATE="${K2_RELEASE_AUDIT_DIR:-$HOME/k2-release-audit}/${VERSION}/compute"
    mkdir -p "$K2CR_STATE"
    k2ccr_preflight "$VERSION" "$arm" 2>"$err" || rc=$?
    cat "$err" >&2
    case "$rc" in
        0) ;;
        2)
            if [ "$K2_LINUX_BUILDS" = compute ]; then
                k2_compute_fallback arm "the client path can't build aarch64: $(grep -m1 ERROR "$err" | sed 's/^ERROR: //')"
            else
                k2_shadow_warn "client path: no aarch64: $(grep -m1 ERROR "$err" | sed 's/^ERROR: //')"
                K2_COMPUTE_ARM=github
            fi
            ;;
        *) k2_compute_problem "the client path isn't ready: $(grep -m1 ERROR "$err" | sed 's/^ERROR: //')" ;;
    esac
    rm -f "$err"
}

# Pre-flight (before any build): can this run build Linux on compute, and
# can it tell GitHub so? Compute mode falls back to GitHub (loudly) when it
# can't; K2_COMPUTE_FALLBACK=0 stops instead.
k2_linux_builds_preflight() {
    local err="${TMPDIR:-/tmp}/k2-compute-ready.$$"
    if k2_compute_on && k2_ci_client; then
        k2_ci_client_preflight
    elif [ "$K2_LINUX_BUILDS" = "compute" ]; then
        local _arm_asked="$K2_COMPUTE_ARM"
        if ! k2_compute_ready x86_64 2>"$err"; then
            cat "$err" >&2
            k2_compute_fallback all "not ready for compute builds: $(grep -m1 -E 'ERROR|✗|- ' "$err" | sed 's/^ *//')"
        elif [ "$K2_COMPUTE_ARM" = compute ] && k2cr_arm_on && ! k2_compute_ready aarch64 2>"$err"; then
            cat "$err" >&2
            k2_compute_fallback arm "not ready for the aarch64 compute builds: $(grep -m1 -E 'ERROR|✗|- ' "$err" | sed 's/^ *//')"
        elif ! k2cr_arm_on; then
            K2_COMPUTE_ARM=github
        fi
        rm -f "$err"
        # Every release node the signing user hasn't pinned (L1, V1, L2, V2),
        # all at once with the root ceremony per node, still before any build:
        # the per-arch checks above stop at the first arch that fails. Only
        # names them (they decided); skipped when the node layout itself is
        # wrong (no V1, or V1 on L1's node), which needs no pins to see.
        if [ "$K2_SIGNER" = k2sign ] && [ -n "$(k2cr_verify_node)" ] && [ "$(k2cr_x86_node)" != "$(k2cr_verify_node)" ]; then
            local _pins
            # The nodes this run asked for (a fallback above may have moved aarch64 off).
            if _pins="$(k2u_compute_pins 2>/dev/null)"; then K2_COMPUTE_ARM="$_arm_asked" k2cr_pins_report "$_pins" || true; fi
        fi
    fi
    if [ "$K2_LINUX_BUILDS" = "compute" ] && ! k2_ci_client && [ -z "$(k2cr_verify_node)" ]; then
        echo "  ⚠⚠ K2_COMPUTE_VERIFY_NODE=none: NO dual build. The daemon, the root helper, k2-node and the App engine" >&2
        echo "  ⚠⚠ ship from ONE node's word (plan §6). Use it only when a release node is down." >&2
    fi
    # The repo variable is set right before the tag push. Make sure this gh
    # can set it, or that it already says what this run will need.
    local want
    want="$(k2_linux_builds_want_var)"
    if ! k2_linux_builds_var_is "$want" && ! k2_linux_builds_can_set_var; then
        if [ "$K2_LINUX_BUILDS" = compute ] && k2_linux_builds_var_is github; then
            k2_compute_fallback all "this gh can't set the repo variable LINUX_BUILDS to ${want} (needs repo admin): gh variable set LINUX_BUILDS -b ${want} --repo $RELEASE_REPO"
        else
            echo "ERROR: the repo variable LINUX_BUILDS is '$(k2_linux_builds_get_var)', this run needs '${want}', and this gh can't set it" >&2
            echo "  (needs repo admin). Set it, then run again: gh variable set LINUX_BUILDS -b ${want} --repo $RELEASE_REPO" >&2
            exit 1
        fi
    fi
    case "$K2_LINUX_BUILDS" in
        compute)
            if k2_ci_client; then
                echo "  Linux x86_64$([ "$K2_COMPUTE_ARM" = compute ] && echo " and aarch64"): K2 Compute, client path (k2 ci release on the seat, nodes the signer accepted; k2-signer checks and signs the daemons). Arch: GitHub (k2-arch), not waited for."
            elif [ "$K2_COMPUTE_ARM" = compute ]; then
                echo "  Linux x86_64 and aarch64: K2 Compute ($(k2cr_x86_node)+$(k2cr_verify_node), $(k2cr_arm_node)+$(k2cr_arm_verify_node); L3 ${K2_COMPUTE_APP_NODE:-${K2_COMPUTE_NODE:-k2n8-vin}}). Arch: GitHub (k2-arch), not waited for."
            else
                echo "  Linux x86_64: K2 Compute; aarch64 and Arch: GitHub (K2_COMPUTE_ARM=github)."
            fi
            ;;
        shadow) echo "  Linux: GitHub (shadow builds on K2 Compute$(k2_ci_client && echo ", client path: rehearsed by k2-signer"), compared at Step 10.7)." ;;
        github) echo "  Linux: GitHub (K2_LINUX_BUILDS=github)." ;;
        deferred) echo "  ⚠ Linux: DEFERRED for ${VERSION} (scripts/release-exceptions.tsv): nothing is built on K2 Compute, and the tag-push workflows build nothing (their gate job reads the same file at the tag)." ;;
    esac
}
k2dry_step 0.3 "Linux builds pre-flight (compute ready, repo variable settable)"
_rt_step 0.3 "Linux builds pre-flight"
k2_linux_builds_preflight

# Right before the tag push (from k2_shadow_tree_check): the repo variable
# says what this run really did, so GitHub builds exactly the rest.
k2_linux_builds_set_var() {
    local want got
    want="$(k2_linux_builds_want_var)"
    if k2_linux_builds_var_is "$want"; then
        echo "  repo variable LINUX_BUILDS: ${want} (GitHub builds $(k2_linux_builds_github_part "$want"))."
        return 0
    fi
    if [ "${K2_RELEASE_DRY:-0}" = 1 ]; then
        k2dry_would "gh variable set LINUX_BUILDS -b ${want} --repo $RELEASE_REPO (it reads '$(k2_linux_builds_get_var)' now; GitHub would build $(k2_linux_builds_github_part "$want"))"
        return 0
    fi
    if ! gh variable set LINUX_BUILDS -b "$want" --repo "$RELEASE_REPO" >/dev/null 2>&1; then
        echo "FATAL: could not set the repo variable LINUX_BUILDS to ${want}; nothing was pushed or tagged." >&2
        echo "  Set it by hand, then re-run: gh variable set LINUX_BUILDS -b ${want} --repo $RELEASE_REPO" >&2
        exit 1
    fi
    got="$(k2_linux_builds_get_var)"
    if [ "$got" != "$want" ]; then
        echo "FATAL: the repo variable LINUX_BUILDS reads '${got}' after setting it to ${want}; nothing was pushed or tagged." >&2
        exit 1
    fi
    echo "  repo variable LINUX_BUILDS set to ${want} (GitHub builds $(k2_linux_builds_github_part "$want"))."
}
k2_linux_builds_github_part() {
    case "$1" in
        compute-all) printf 'no Linux binaries; Arch on k2-arch' ;;
        compute) printf 'Linux aarch64 and Arch' ;;
        *) printf 'every Linux file' ;;
    esac
}

# Step 1.6c. The release commit's tree must be final now, so the lock
# file gets the bumped workspace versions here (Step 2 would write the
# same lines). Shadow: never fatal. Compute: a problem sends Linux to
# GitHub (k2_compute_problem), before the Mac build.
k2_shadow_start() {
    k2_compute_on || return 0
    echo ""
    if [ "$K2_LINUX_BUILDS" = "compute" ]; then
        echo "Step 1.6c: Linux builds on K2 Compute (COMPUTE: these files are the release)..."
    else
        echo "Step 1.6c: Linux builds on K2 Compute (SHADOW: GitHub stays the source of truth)..."
    fi
    if ! cargo update --workspace --offline >/dev/null 2>"/tmp/k2-shadow-lock-${VERSION}.err"; then
        k2_compute_problem "cargo update --workspace --offline failed ($(head -c 200 "/tmp/k2-shadow-lock-${VERSION}.err")); the tagged tree may differ"
        k2_compute_on || return 0
    fi
    local commit
    if ! commit="$(k2_release_preview_commit)"; then
        k2_compute_problem "could not make the release preview commit; no compute builds"
        return 0
    fi
    K2_SHADOW_COMMIT="$commit"
    K2_SHADOW_STATE="${K2_RELEASE_AUDIT_DIR:-$HOME/k2-release-audit}/${VERSION}/compute"
    if ! k2cr_init "$VERSION" "$commit" "$K2_SHADOW_STATE" "$PROJECT_DIR/target/compute-dist/${VERSION}"; then
        local failed="$K2_SHADOW_STATE"
        K2_SHADOW_STATE=""
        k2_compute_problem "could not set up $failed"
        return 0
    fi
    echo "  Release commit ${commit:0:12} (tree ${K2CR_TREE:0:12}); audit ${K2_SHADOW_STATE}"
    if k2_ci_client; then
        if [ -z "$K2CCR_KEYS" ]; then
            # A K2_RELEASE_RESUME run: the pre-flight's answer is gone.
            local arm=0
            [ "$K2_COMPUTE_ARM" = compute ] && arm=1
            k2ccr_preflight "$VERSION" "$arm" >/dev/null || { k2_compute_problem "the client path isn't ready (k2-signer preflight)"; return 0; }
        fi
        if ! k2ccr_submit "$VERSION" "$commit"; then
            k2_compute_problem "k2 ci release did not submit the x86_64 set"
            k2_compute_on || return 0
        fi
        if [ "$K2_LINUX_BUILDS" = compute ] && [ "$K2_COMPUTE_ARM" = compute ] && [ "${K2CR_ARM_SUBMIT_OK:-}" != 1 ]; then
            k2_compute_fallback arm "k2 ci release did not submit the aarch64 set"
        fi
        return 0
    fi
    if ! k2cr_submit_release_set; then
        k2_compute_problem "not every compute job was submitted"
        k2_compute_on || return 0
    fi
    if [ "$K2_LINUX_BUILDS" = compute ] && [ "$K2_COMPUTE_ARM" = compute ] && [ "${K2CR_ARM_SUBMIT_OK:-}" != 1 ]; then
        k2_compute_fallback arm "the aarch64 jobs (L2, V2) were not submitted"
    fi
    # Each job is fetched and checked as soon as it ends, while the Mac
    # build runs (0.47.6); Step 7.9c uses what is ready and decides as
    # before. K2_COMPUTE_ROLLING_FETCH=0: all of it at Step 7.9c.
    k2cr_rolling_start
}

# After k2cr_collect: each job a rolling worker fetched and checked, in the
# timings (when it ran, in the background).
k2_rolling_spans() {
    [ -n "${K2_SHADOW_STATE:-}" ] && [ -s "$K2_SHADOW_STATE/rolling.used" ] || return 0
    local label t0 t1
    while IFS=$'\t' read -r label t0 t1; do
        [ -n "$label" ] || continue
        _rt_span "7.9c:bg-$label" "$label fetched + checked as soon as it ended (in the background)" "$t0" "$t1"
    done < "$K2_SHADOW_STATE/rolling.used"
}

# Step 7.9c on the client path: wait for the k2 ci release runs, take
# their evidence and have k2-signer rehearse it, all before the tag.
k2_ci_client_collect() {
    if [ -z "$K2_SHADOW_STATE" ] || [ -z "$(k2ccr_runs 2>/dev/null)" ]; then
        if [ "$K2_LINUX_BUILDS" = "compute" ]; then
            echo "  No k2 ci release runs from this run (a K2_RELEASE_RESUME run): submitting them now."
            # At this version, never the put-back one (as k2_shadow_collect).
            k2_release_resume_bump_once || exit 1
            k2_shadow_start
            k2_compute_on || return 0
        else
            k2_shadow_warn "no k2 ci release runs to collect"
            return 0
        fi
    fi
    local t0
    t0=$(date +%s)
    _rt_start 7.9c:compute-wait "Wait for the k2 ci release runs"
    if ! k2ccr_wait "${K2_COMPUTE_WAIT_MIN:-120}"; then
        _rt_end 7.9c:compute-wait timeout
        k2_compute_problem "k2 ci release runs not done in ${K2_COMPUTE_WAIT_MIN:-120} min"
        return 0
    fi
    _rt_end 7.9c:compute-wait
    _rt_start 7.9c:fetch-verify "Take the runs' evidence; k2-signer rehearses it"
    k2ccr_collect || true
    _rt_end 7.9c:fetch-verify
    if [ "${K2CR_X86_OK:-}" != 1 ]; then
        k2_compute_problem "the x86_64 set did not pass k2-signer's rehearsal (see ${K2_SHADOW_STATE}/summary.txt)"
        return 0
    fi
    if [ "$K2_COMPUTE_ARM" = compute ] && [ "${K2CR_ARM_OK:-}" != 1 ]; then
        if [ "$K2_LINUX_BUILDS" = compute ]; then
            k2_compute_fallback arm "the aarch64 set did not pass k2-signer's rehearsal (see ${K2_SHADOW_STATE}/summary.txt)"
        else
            k2_shadow_warn "the aarch64 set did not pass k2-signer's rehearsal"
        fi
    fi
    echo "  waited $(( ($(date +%s) - t0) / 60 )) min after the Mac build."
}

# Step 7.9c: wait, fetch, verify. Shadow: never fatal. Compute: an x86_64
# problem sends all of Linux to GitHub, an aarch64 one only aarch64; a
# K2_RELEASE_RESUME run (no jobs: the first run's exit cancelled them)
# submits them now and waits.
k2_shadow_collect() {
    k2_compute_on || return 0
    echo ""
    echo "Step 7.9c: K2 Compute Linux builds: wait, fetch, verify (${K2_LINUX_BUILDS})..."
    if k2_ci_client; then
        k2_ci_client_collect
        return 0
    fi
    if [ -z "$K2_SHADOW_STATE" ] || [ ! -s "$K2_SHADOW_STATE/jobs.tsv" ]; then
        if [ "$K2_LINUX_BUILDS" = "compute" ]; then
            echo "  No compute jobs from this run (a K2_RELEASE_RESUME run): submitting them now."
            # The preview commit is HEAD plus the working tree's bump files,
            # and a resume starts from a clean checkout (the failed run put
            # them back), so bump first or the jobs build the old version
            # (0.47.4's first resume: every Linux file said 0.47.3). The
            # resume path already did (k2_release_resume_bump_once: bump,
            # Cargo.lock, WHATS_NEW.md); this only makes sure.
            k2_release_resume_bump_once || exit 1
            k2_shadow_start
            k2_compute_on || return 0
        else
            k2_shadow_warn "no compute jobs to collect (not submitted, or a K2_RELEASE_RESUME run)"
            return 0
        fi
    fi
    local t0
    t0=$(date +%s)
    if [ "$K2_LINUX_BUILDS" = "shadow" ]; then
        _rt_start 7.9c:compute-wait "Wait for the K2 Compute Linux jobs"
        if ! k2cr_wait "${K2_COMPUTE_WAIT_MIN:-120}"; then
            _rt_end 7.9c:compute-wait timeout
            # Shadow never holds the release up: collect at Step 10.7 instead,
            # after GitHub's builds.
            echo "  compute jobs still running after ${K2_COMPUTE_WAIT_MIN:-120} min; collected at Step 10.7 instead."
            K2_SHADOW_LATE=1
            return 0
        fi
        _rt_end 7.9c:compute-wait
        _rt_start 7.9c:fetch-verify "Fetch the K2 Compute builds and verify them"
        k2cr_collect || k2_shadow_warn "not every compute build verified (see ${K2_SHADOW_STATE}/summary.txt)"
        _rt_end 7.9c:fetch-verify
        k2_rolling_spans
    else
        # Compute: these files are the release, so a problem sends them to
        # GitHub here, before the tag.
        _rt_start 7.9c:compute-wait "Wait for the K2 Compute Linux jobs"
        if ! k2cr_wait "${K2_COMPUTE_WAIT_MIN:-120}"; then
            _rt_end 7.9c:compute-wait timeout
            k2_compute_problem "jobs not done in ${K2_COMPUTE_WAIT_MIN:-120} min"
            return 0
        fi
        _rt_end 7.9c:compute-wait
        _rt_start 7.9c:fetch-verify "Fetch the K2 Compute builds and verify them"
        k2cr_collect || true
        _rt_end 7.9c:fetch-verify
        k2_rolling_spans
        if [ "${K2CR_X86_OK:-}" != 1 ]; then
            k2_compute_problem "the x86_64 builds did not all verify (see ${K2_SHADOW_STATE}/summary.txt)"
            return 0
        fi
        if [ ! -s "$K2_SHADOW_STATE/V1.verdict.json" ] && [ -n "$(k2cr_verify_node)" ]; then
            k2_compute_problem "no V1 verdict: the dual build didn't run"
            return 0
        fi
        if [ "$K2_COMPUTE_ARM" = compute ] && [ "${K2CR_ARM_OK:-}" != 1 ]; then
            k2_compute_fallback arm "the aarch64 builds (L2, V2) did not all verify (see ${K2_SHADOW_STATE}/summary.txt)"
        fi
    fi
    echo "  waited $(( ($(date +%s) - t0) / 60 )) min after the Mac build."
}

# Before Step 8.9 pushes: the repo variable says what this run did, and the
# commit about to be tagged must have the tree compute built. Compute: a
# tree mismatch sends Linux to GitHub (nothing pushed yet). Shadow: a warning.
k2_shadow_tree_check() {
    if k2_compute_on && [ -n "$K2_SHADOW_STATE" ]; then
        local tagged
        # K2_RELEASE_TREE_REF: a dry run's release commit (a commit object
        # only; Step 8.9). Otherwise HEAD, the release commit just made.
        tagged="$(git rev-parse "${K2_RELEASE_TREE_REF:-HEAD}^{tree}")"
        if [ "$tagged" = "$K2CR_TREE" ]; then
            echo "  ✓ the release commit's tree is the tree K2 Compute built (${tagged:0:12})." | tee -a "$K2_SHADOW_STATE/summary.txt"
        else
            echo "  ✗ release tree ${tagged:0:12} != compute-built tree ${K2CR_TREE:0:12}" | tee -a "$K2_SHADOW_STATE/summary.txt"
            k2_compute_problem "the release commit's tree differs from the one compute built"
        fi
    fi
    k2_linux_builds_set_var
}

# Step 8.5 (compute): the verified Linux files go into DIST_DIR, where the
# manifest, signing and Step 9 pick them up (x86_64, and aarch64 unless it
# fell back). Files a previous compute run staged are removed first in every
# mode.
k2_compute_stage() {
    k2_compute_unstage
    [ "$K2_LINUX_BUILDS" = "compute" ] || return 0
    if k2_ci_client; then
        if ! k2ccr_stage "$DIST_DIR"; then
            k2_compute_problem "staging the rehearsed files failed"
            return 0
        fi
    elif ! k2cr_stage "$DIST_DIR"; then
        k2_compute_problem "staging the compute-built files failed"
        return 0
    fi
    cp "$K2_SHADOW_STATE/staged.txt" "$DIST_DIR/.compute-staged"
}

# Step 10.7: compare with the GitHub-built assets (they exist after 10.5/10.6).
k2_shadow_report() {
    if [ "$K2_LINUX_BUILDS" = "compute" ]; then
        echo ""
        if [ "$K2_COMPUTE_ARM" = compute ]; then
            echo "  Linux x86_64 and aarch64 came from K2 Compute; audit: ${K2_SHADOW_STATE} (summary.txt, verdicts, receipts)."
        else
            echo "  Linux x86_64 came from K2 Compute, aarch64 from GitHub; audit: ${K2_SHADOW_STATE} (summary.txt, verdicts, receipts)."
        fi
        [ -n "${K2CR_STATE:-}" ] && k2cr_job_times
        return 0
    fi
    [ "$K2_LINUX_BUILDS" = "shadow" ] || return 0
    if k2_ci_client; then
        echo ""
        echo "Step 10.7: Shadow report (client path): k2-signer's rehearsal of the k2 ci release evidence"
        if [ "${K2CR_COLLECTED:-0}" = 1 ]; then
            echo "  rehearsal passed: x86_64 ${K2CR_X86_OK:-0}, aarch64 ${K2CR_ARM_OK:--}; bundle $(k2ccr_bundle)"
        else
            echo "  no rehearsal passed (see ${K2_SHADOW_STATE:-the audit dir}/summary.txt)"
        fi
        [ -n "$K2_SHADOW_NOTE" ] && echo "  shadow notes: $K2_SHADOW_NOTE"
        return 0
    fi
    echo ""
    echo "Step 10.7: Shadow report, K2 Compute vs GitHub Linux assets..."
    if [ "${K2_RELEASE_DRY:-0}" = 1 ]; then
        k2dry_skip_step "the shadow report compares with the release's GitHub-built assets (no release in a rehearsal); audit: ${K2_SHADOW_STATE:-none}"
        return 0
    fi
    if [ "$K2_SHADOW_LATE" = "1" ] && [ -n "$K2_SHADOW_STATE" ]; then
        echo "  collecting the compute jobs Step 7.9c left running (up to ${K2_COMPUTE_LATE_WAIT_MIN:-60} min more)..."
        _rt_start 10.7:compute-late-wait "Wait for the compute jobs 7.9c left running, fetch, verify"
        k2cr_wait "${K2_COMPUTE_LATE_WAIT_MIN:-60}" || k2_shadow_warn "jobs still not done after ${K2_COMPUTE_LATE_WAIT_MIN:-60} more min"
        k2cr_collect || k2_shadow_warn "not every compute build verified (see ${K2_SHADOW_STATE}/summary.txt)"
        _rt_end 10.7:compute-late-wait
    fi
    if [ -z "$K2_SHADOW_STATE" ] || [ "${K2CR_COLLECTED:-0}" != "1" ]; then
        k2_shadow_warn "nothing collected; no report"
    else
        k2cr_compare_github "$TAG" || k2_shadow_warn "shadow compare failed"
        echo "  Audit: ${K2_SHADOW_STATE} (summary.txt, shadow-report.json)"
    fi
    [ -n "$K2_SHADOW_NOTE" ] && echo "  shadow notes: $K2_SHADOW_NOTE"
    return 0
}

# ── Windows NSIS on AX41 in background (R2: start at Step 1.6c, collect at Step 9.5) ──
# Keeps exactly one AX41 builder:
#  - Pre-fetches dfn3 and Windows frpc.exe synchronously BEFORE spawning AX41
#    and BEFORE Step 2 so the two builds never race on src-tauri/dfn3 or
#    src-tauri/binaries/frpc-x86_64-pc-windows-msvc.exe.
#  - Ships the Step 1.6c preview commit (same tree Step 8.9 will commit/tag);
#    Step 9.5 verifies tree parity before uploading and NEVER spawns a second
#    AX41 build on mismatch.
#  - On any failure/abort before Step 9.5, k2_windows_bg_kill stops the local
#    subshell (+ broker) and runs bounded best-effort -Prepare on AX41.
#  - On K2_RELEASE_RESUME, reuses a finished matching installer (.built-<v>.meta)
#    so AX41 is not invoked twice against the same k2sign session.
K2_WINDOWS_EARLY="${K2_WINDOWS_EARLY:-1}"
K2_SHADOW_COMMIT=""
K2_WIN_BG_STARTED=0
K2_WIN_BG_PID=""
K2_WIN_BG_RC=""
K2_WIN_BG_LOG=""
K2_WIN_BUILD_COMMIT=""
K2_WIN_BUILD_TREE=""

# k2_windows_write_meta <tree>: dist-windows/.built-<v>.meta for the setup
# just built from <tree> (its sha256), so a K2_RELEASE_RESUME run reuses it
# (k2_windows_reuse_check) instead of building it again.
k2_windows_write_meta() {
    local tree="$1" setup_path="$PROJECT_DIR/dist-windows/${K2RN_SETUP_EXE}" sha
    [ -n "$tree" ] && [ -f "$setup_path" ] && ! k2dry_on || return 0
    sha="$(shasum -a 256 "$setup_path" | awk '{print $1}')"
    printf 'version=%s\nbrand=%s\ntree=%s\nsetup=%s\nsha256=%s\n' \
        "$VERSION" "${K2RN_BRAND_ID:-k2}" "$tree" "$K2RN_SETUP_EXE" "$sha" \
        > "$PROJECT_DIR/dist-windows/.built-${VERSION}.meta"
}

k2_windows_bg_start() {
    [ "${K2_SKIP_WINDOWS_NSIS:-0}" != "1" ] || return 0
    [ "${K2_WINDOWS_EARLY:-1}" = "1" ] || return 0
    K2_WIN_BG_STARTED=1
    K2_WIN_BG_PID=""
    K2_WIN_BG_RC=""

    local commit="${K2_SHADOW_COMMIT:-}"
    if [ -z "$commit" ]; then
        if ! cargo update --workspace --offline >/dev/null 2>"/tmp/k2-win-lock-${VERSION}.err"; then
            echo "  WARNING: cargo update --workspace --offline failed before Windows start ($(head -c 200 "/tmp/k2-win-lock-${VERSION}.err"))" >&2
            K2_WIN_BG_RC=1
            return 0
        fi
        if ! commit="$(k2_release_preview_commit)"; then
            echo "  WARNING: could not create release preview commit for Windows build" >&2
            K2_WIN_BG_RC=1
            return 0
        fi
    fi
    K2_WIN_BUILD_COMMIT="$commit"
    K2_WIN_BUILD_TREE="$(git rev-parse "${commit}^{tree}")"
    # A resumed run (K2_RELEASE_RESUME): the first run's finished setup, when
    # it was built from this same tree, is the one to ship. Its build used
    # the same signing session, so the box isn't asked a second time.
    if [ -n "${K2_RELEASE_RESUME:-}" ] && k2_windows_reuse_check "$K2_WIN_BUILD_TREE"; then
        K2_WIN_BG_RC=0
        return 0
    fi
    rm -f "$PROJECT_DIR/dist-windows/.built-${VERSION}.meta"

    echo ""
    echo "Step 1.6c: Pre-fetching dfn3 + Windows frpc, then starting Windows NSIS on ${K2_WINDOWS_SSH_HOST:-k2-win-ax41} in background..."
    if ! "$PROJECT_DIR/scripts/fetch-dfn3.sh"; then
        echo "  WARNING: fetch-dfn3.sh failed before Windows start; Windows build skipped." >&2
        K2_WIN_BG_RC=1
        return 0
    fi
    if ! FRPC_TARGET_TRIPLE="x86_64-pc-windows-msvc" "$PROJECT_DIR/scripts/fetch-frpc.sh"; then
        echo "  WARNING: fetch-frpc.sh (windows) failed before Windows start; Windows build skipped." >&2
        K2_WIN_BG_RC=1
        return 0
    fi
    mkdir -p "$PROJECT_DIR/dist-windows"
    K2_WIN_BG_LOG="$PROJECT_DIR/dist-windows/.build-${VERSION}.log"
    : > "$K2_WIN_BG_LOG"
    (
        K2_WINDOWS_REF="$K2_WIN_BUILD_COMMIT" "$PROJECT_DIR/scripts/windows-nsis-build.sh" "$VERSION" || exit $?
        # Finished: recorded now, not only at Step 9.5, so a run that stops
        # in between can resume without a second build.
        k2_windows_write_meta "$K2_WIN_BUILD_TREE"
    ) >"$K2_WIN_BG_LOG" 2>&1 </dev/null &
    K2_WIN_BG_PID=$!
    echo "  Windows NSIS (AX41) started in background (pid ${K2_WIN_BG_PID}, commit ${K2_WIN_BUILD_COMMIT:0:12}, tree ${K2_WIN_BUILD_TREE:0:12}); collected at Step 9.5."
}

k2_windows_bg_wait() {
    local rc=0 tagged_tree
    if [ -n "${K2_WIN_BG_PID:-}" ]; then
        echo "  Waiting for background Windows NSIS build (pid ${K2_WIN_BG_PID})..."
        wait "$K2_WIN_BG_PID" || rc=$?
        K2_WIN_BG_PID=""
        K2_WIN_BG_RC="$rc"
    else
        rc="${K2_WIN_BG_RC:-1}"
    fi
    if [ -n "${K2_WIN_BG_LOG:-}" ] && [ -s "$K2_WIN_BG_LOG" ]; then
        cat "$K2_WIN_BG_LOG"
    fi
    tagged_tree="$(git rev-parse "${K2_RELEASE_TREE_REF:-HEAD}^{tree}" 2>/dev/null || true)"
    if [ "$rc" -eq 0 ] && [ -n "${K2_WIN_BUILD_TREE:-}" ] && [ "$tagged_tree" != "$K2_WIN_BUILD_TREE" ]; then
        echo "  WARNING: Windows NSIS built tree ${K2_WIN_BUILD_TREE:0:12} at Step 1.6c, but Step 8.9 tagged ${tagged_tree:0:12}; refusing to upload (not spawning a second AX41 build)." >&2
        rc=1
    fi
    if [ "$rc" -eq 0 ]; then k2_windows_write_meta "$tagged_tree"; fi
    return "$rc"
}

k2_windows_bg_kill() {
    [ -n "${K2_WIN_BG_PID:-}" ] || return 0
    local still_running=0
    kill -0 "$K2_WIN_BG_PID" 2>/dev/null && still_running=1
    k2_kill_tree "$K2_WIN_BG_PID"
    wait "$K2_WIN_BG_PID" 2>/dev/null || true
    K2_WIN_BG_PID=""
    if [ "$still_running" = 1 ] && ! k2dry_on; then
        # The box keeps compiling when its ssh drops: stop it the way the
        # build script itself addresses the box (K2_WINDOWS_SSH_HOST,
        # K2_WINDOWS_REMOTE_DIR, K2_WINDOWS_TARGET_DIR: -Prepare), and say
        # so if it can't (it then still holds the box's target folder).
        "$PROJECT_DIR/scripts/windows-nsis-build.sh" --stop "$VERSION" </dev/null 2>&1 | sed 's/^/  /' >&2 \
            || echo "  ⚠ the Windows build may still be running on the box: the next build's -Prepare stops it" >&2
    fi
}

# k2_windows_reuse_check [tree]: 0 when dist-windows holds a finished setup
# for this version and brand, built from [tree] (default: the tagged tree),
# with the recorded sha256.
k2_windows_reuse_check() {
    local want_tree="${1:-}"
    local meta="$PROJECT_DIR/dist-windows/.built-${VERSION}.meta"
    local setup_path="$PROJECT_DIR/dist-windows/${K2RN_SETUP_EXE}"
    local sums_path="$PROJECT_DIR/dist-windows/SHA256SUMS-windows-x86_64.txt"
    [ -f "$meta" ] && [ -f "$setup_path" ] && [ -f "$sums_path" ] || return 1
    local m_ver m_brand m_tree m_setup m_sha tagged_tree got_sha
    m_ver="$(sed -n 's/^version=//p' "$meta")"
    m_brand="$(sed -n 's/^brand=//p' "$meta")"
    m_tree="$(sed -n 's/^tree=//p' "$meta")"
    m_setup="$(sed -n 's/^setup=//p' "$meta")"
    m_sha="$(sed -n 's/^sha256=//p' "$meta")"
    tagged_tree="${want_tree:-$(git rev-parse "${K2_RELEASE_TREE_REF:-HEAD}^{tree}" 2>/dev/null || true)}"
    got_sha="$(shasum -a 256 "$setup_path" | awk '{print $1}')"
    [ "$m_ver" = "$VERSION" ] && [ "$m_brand" = "${K2RN_BRAND_ID:-k2}" ] \
        && [ "$m_tree" = "$tagged_tree" ] && [ "$m_setup" = "$K2RN_SETUP_EXE" ] \
        && [ "$m_sha" = "$got_sha" ] || return 1
    echo "  Reusing finished Windows NSIS setup from earlier run (sha256 ${got_sha:0:12}…, tree ${tagged_tree:0:12}); skipping duplicate AX41 build."
    return 0
}

K2_STEP105_PIDS=()
k2_step105_kill() {
    local _p
    if [ "${#K2_STEP105_PIDS[@]}" -gt 0 ]; then
        for _p in "${K2_STEP105_PIDS[@]}"; do
            [ -n "$_p" ] && k2_kill_tree "$_p"
        done
        K2_STEP105_PIDS=()
    fi
}

# ── Step 0.5's gate jobs, waited on in the background (0.47.5) ──
# The gate jobs (sent before the approval) used to be waited on at Step 0.5,
# before the version bump, so Steps 1–3 (the Mac build, ~40 min) waited
# ~9 min for nothing. Now a watcher subshell waits for them (k2rg_wait_all)
# while Steps 1–3 run, and Step 3.9 collects its answer before anything goes
# to Apple. In between:
#  - k2_gates_bg_poll after Steps 2 and 3: a gate that already failed stops
#    the run there, not at Step 3.9;
#  - the Windows build (started at Step 1.6c) signs nothing while the gates
#    run: K2_WIN_SIGN_HOLD (scripts/lib/windows-sign-broker.sh) holds its
#    signing broker until every gate passed on compute and refuses the
#    build if one failed. A node problem (a gate rerun here at Step 3.9)
#    keeps the hold until then;
#  - the EXIT trap kills the watcher (k2_gates_bg_kill) and cancels the jobs.
# A gate failure stops the run with the same lines as before (the gate's
# own ✗ line and its log, the summary, "FATAL: a pre-flight gate failed").
# K2_RELEASE_GATES=local (or compute unreachable) runs the gates here at
# Step 0.5 as before: they use this Mac, so they don't overlap the build.
K2_GATES_BG_PID=""
K2_GATES_BG_DONE=0
k2_gates_bg_start() {
    [ -n "${K2RG_STATE:-}" ] && [ -d "$K2RG_STATE" ] || { echo "FATAL: no gate jobs to wait on (k2rg_begin didn't run)." >&2; return 1; }
    rm -f "$K2RG_STATE/wait.rc" "$K2RG_STATE/wait.vars"
    echo pending > "$K2RG_STATE/windows-sign.hold"
    export K2_WIN_SIGN_HOLD="$K2RG_STATE/windows-sign.hold"
    (
        _rc=0
        k2rg_wait_all || _rc=$?
        printf 'K2RG_INFRA=%q\nK2RG_LINUX_OK=%q\nK2RG_LINUX_JOB=%q\n' "$K2RG_INFRA" "$K2RG_LINUX_OK" "$K2RG_LINUX_JOB" > "$K2RG_STATE/wait.vars"
        if [ "$_rc" != 0 ]; then
            echo failed > "$K2_WIN_SIGN_HOLD"
        fi
        # Keep K2_WIN_SIGN_HOLD pending even if compute gates pass mid-Step 2:
        # Step 3.9 (k2_gates_bg_collect) releases the hold only after Mac Step 2,
        # Step 3 signing, Step 3.5 AMFI launch check, and all gates have passed
        # (B8: prevents the Windows build box burning k2sign unused=false while Mac is still building).
        # Last: its presence says the rest is written.
        echo "$_rc" > "$K2RG_STATE/wait.rc"
    ) > "$K2RG_STATE/wait.log" 2>&1 </dev/null &
    K2_GATES_BG_PID=$!
    echo "  The gate jobs run on while Steps 1–3 build (pid ${K2_GATES_BG_PID}; log $K2RG_STATE/wait.log);"
    echo "  Step 3.9 collects them before anything goes to Apple. The Windows build signs nothing until they pass."
}

# Step 3.9 (and k2_gates_bg_poll): wait for the watcher, print its gate
# lines, FATAL on a failure, run any gate a node couldn't here, then Step
# 0.6's Linux gate unless cargo-linux passed on compute.
k2_gates_bg_collect() { # [the step it runs in, for the timings; default 3.9]
    local rc=0 g at="${1:-3.9}"
    if [ "$K2_GATES_BG_DONE" = 1 ]; then return 0; fi
    [ -n "${K2_GATES_BG_PID:-}" ] || { echo "FATAL: the gate jobs were never waited on (no watcher from Step 0.5)." >&2; exit 1; }
    # The macOS check here (in the background since Step 0.5), first.
    k2_mac_check_collect "$at"
    echo "  waiting for the gate jobs (submitted before the approval)..."
    _rt_start "$at:gate-jobs" "Wait for the gate jobs on K2 Compute"
    wait "$K2_GATES_BG_PID" 2>/dev/null || true
    K2_GATES_BG_PID=""
    if [ -s "$K2RG_STATE/wait.log" ]; then cat "$K2RG_STATE/wait.log"; fi
    if [ -f "$K2RG_STATE/wait.rc" ] && [ -f "$K2RG_STATE/wait.vars" ]; then
        rc="$(cat "$K2RG_STATE/wait.rc")"
        # shellcheck disable=SC1091
        source "$K2RG_STATE/wait.vars"
    else
        echo "  ✗ the gate watcher ended without an answer (killed?)." >&2
        rc=1
    fi
    _rt_end "$at:gate-jobs" "$rc"
    if [ "$rc" != 0 ]; then
        k2rg_summary
        echo "FATAL: a pre-flight gate failed (above). Nothing was notarized, tagged or published." >&2
        exit 1
    fi
    # By now this checkout is bumped (Step 1) and branded (Step 2) and
    # Step 3.6's build holds its target/: a rerun tests the gates' commit in
    # a clean worktree of its own (k2rg_local_clean), like the job would.
    for g in $K2RG_INFRA; do
        echo "  $g: a node problem on K2 Compute, so it runs here instead..."
        k2rg_local_clean "$g"
        if [ "$g" = cargo-linux ]; then K2RG_LINUX_OK=1; K2RG_LINUX_JOB=here; fi
        echo "  ✓ $g here"
    done
    k2rg_summary
    echo "  Pre-flight gates passed."
    # Step 0.6's Linux build gate: cargo-linux is one of the jobs.
    if [ "${K2RG_LINUX_OK:-0}" = 1 ]; then
        echo "  Linux build gate (Step 0.6): passed with the gates (cargo-linux, job ${K2RG_LINUX_JOB})."
    else
        k2rg_local_clean cargo-linux
    fi
    k2rg_local_clean_done
    # Every gate passed: the Windows build may sign.
    rm -f "$K2RG_STATE/windows-sign.hold"
    K2_GATES_BG_DONE=1
}

# Non-blocking: if the watcher has its answer and a gate failed, collect now
# (FATAL). Otherwise 0, and the run goes on.
k2_gates_bg_poll() {
    if k2rg_mac_check_bg_failed; then
        echo ""
        echo "  The macOS check failed while Step ${1:-?} ran:"
        k2_gates_bg_collect "${1:-3.9}"
    fi
    [ -n "${K2_GATES_BG_PID:-}" ] || return 0
    [ -f "$K2RG_STATE/wait.rc" ] || return 0
    [ "$(cat "$K2RG_STATE/wait.rc")" = 0 ] && return 0
    echo ""
    echo "  A pre-flight gate failed while Step ${1:-?} ran:"
    k2_gates_bg_collect "${1:-3.9}"
}

# The macOS check here (scripts/lib/release-gates.sh "The macOS check
# beside the release"): wait for it, its line, FATAL when it failed. At
# Step 0.5 (k2rg_mac_check_join_at said 0.5, or it already failed) or 3.9.
# Nothing to do when it isn't running in the background (or was collected).
k2_mac_check_collect() { # <the step it runs in, for the timings>
    [ -n "${K2RG_MAC_BG_DIR:-}" ] || return 0
    local at="$1" mrc=0
    echo "  waiting for the macOS check here (in the background since Step 0.5)..."
    _rt_start "$at:mac-check" "Wait for the macOS check, cargo-macos (here, in the background since Step 0.5)"
    k2rg_mac_check_bg_join || mrc=$?
    _rt_end "$at:mac-check" "$mrc"
    _rt_span "$at:mac-check-bg" "macOS check, cargo-macos, here (ran in the background)" "$K2RG_MAC_BG_T0" "$K2RG_MAC_BG_T1" "$mrc"
    if [ "$mrc" != 0 ]; then
        [ -z "${K2RG_STATE:-}" ] || [ ! -e "$K2RG_STATE/windows-sign.hold" ] || echo failed > "$K2RG_STATE/windows-sign.hold"
        echo "FATAL: the macOS cargo check failed (above). Nothing was notarized, tagged or published." >&2
        exit 1
    fi
    K2RG_MAC_BG_DIR=""
}

k2_gates_bg_kill() {
    [ -n "${K2_GATES_BG_PID:-}" ] || return 0
    k2_kill_tree "$K2_GATES_BG_PID"
    wait "$K2_GATES_BG_PID" 2>/dev/null || true
    K2_GATES_BG_PID=""
}

# Step 2's stop check (K2_MAC_BUILD_STOP_CHECK, scripts/lib/build-binaries.sh;
# 0.47.6): the build used to run to its end (~30 min) before a gate that
# failed early was seen at the poll after it. 0 = stop the build now: the
# macOS check or a gate job already failed. Step 2 signs nothing (Step 3
# does), so a stop leaves only build files in target/; the EXIT trap then
# cancels the jobs and restores the bump as for any failed run.
# `k2_release_build_stop_check report` (after the build is stopped) prints
# the failure the way Step 3.9 would.
k2_release_build_stop_check() {
    if [ "${1:-}" = report ]; then
        if k2rg_mac_check_bg_failed; then
            k2rg_mac_check_bg_join || true
            echo failed > "$K2RG_STATE/windows-sign.hold" 2>/dev/null || true
            echo "FATAL: the macOS cargo check failed (above). Nothing was notarized, tagged or published." >&2
        else
            wait "$K2_GATES_BG_PID" 2>/dev/null || true
            K2_GATES_BG_PID=""
            if [ -s "$K2RG_STATE/wait.log" ]; then cat "$K2RG_STATE/wait.log"; fi
            k2rg_summary || true
            echo "FATAL: a pre-flight gate failed (above). Nothing was notarized, tagged or published." >&2
        fi
        return 0
    fi
    if k2rg_mac_check_bg_failed; then
        echo ""
        echo "  The macOS check failed while Step 2 built: stopping the build now (nothing is signed yet)."
        return 0
    fi
    if [ -n "${K2_GATES_BG_PID:-}" ] && [ -f "$K2RG_STATE/wait.rc" ] && [ "$(cat "$K2RG_STATE/wait.rc")" != 0 ]; then
        echo ""
        echo "  A pre-flight gate failed while Step 2 built: stopping the build now (nothing is signed yet)."
        return 0
    fi
    return 1
}

# ── Web SPA pre-build during Step 4/7 Apple notary waits (Rank #7) ──
# Runs `publish-web-bundles.sh <ver> --build-only` strictly between Step 2
# (finished) and Step 7.2 (joined before Intel `tauri build` starts) so
# vite:build:web NEVER races with tauri build's brand.generated.ts /
# hosts.generated.ts writes. Step 8.6 reuses the prepared output.
K2_WEB_PREBUILD_PID=""
K2_WEB_PREBUILD_LOG=""
k2_web_prebuild_start() {
    [ "${K2_WEB_PREBUILD_EARLY:-1}" = "1" ] || return 0
    k2dry_on && return 0
    k2rl_skip_web && return 0
    K2_WEB_PREBUILD_LOG="$PROJECT_DIR/target/release/web-prebuild.log"
    mkdir -p "$(dirname "$K2_WEB_PREBUILD_LOG")"
    "$PROJECT_DIR/scripts/publish-web-bundles.sh" "$VERSION" --build-only \
        >"$K2_WEB_PREBUILD_LOG" 2>&1 </dev/null &
    K2_WEB_PREBUILD_PID=$!
    echo "  Web SPA pre-build started in background (pid ${K2_WEB_PREBUILD_PID}; overlapped with Step 4/7 Apple notary waits)."
}

k2_web_prebuild_wait() {
    [ -n "${K2_WEB_PREBUILD_PID:-}" ] || return 0
    local rc=0
    wait "$K2_WEB_PREBUILD_PID" 2>/dev/null || rc=$?
    K2_WEB_PREBUILD_PID=""
    if [ "$rc" -eq 0 ]; then
        echo "  Web SPA pre-build finished (Step 8.6 will reuse it)."
    else
        echo "  WARNING: background web SPA pre-build exited rc=$rc (log: ${K2_WEB_PREBUILD_LOG}); Step 8.6 will retry." >&2
    fi
}

k2_web_prebuild_kill() {
    [ -n "${K2_WEB_PREBUILD_PID:-}" ] || return 0
    k2_kill_tree "$K2_WEB_PREBUILD_PID"
    wait "$K2_WEB_PREBUILD_PID" 2>/dev/null || true
    K2_WEB_PREBUILD_PID=""
}

# ── Step 7.5's VM smoke in the background (0.47.6) ──
# The clean-VM pairing smoke needs only the stapled Apple silicon DMG, and
# what follows it until Step 8.6 (7.9c's Linux collect, the Intel DMG's
# notarization, 8.5's staging, 8.55's k2-node notarization) is mostly
# waiting. So Step 7.5 starts it in the background (after the standalone
# daemon build is done, as before: they don't share the Mac's memory), and
# it is joined at the end of Step 8.55, before Step 8.6's R2 upload, the
# update signatures (Step 8) and the tag: a failed smoke stops the release
# where it did before, before anything is uploaded, signed or tagged.
# Its output is kept in a log and shown when it is joined.
# K2_RELEASE_VM_SMOKE_BG=0: in the foreground at Step 7.5, as before.
K2_VM_SMOKE_PID=""
K2_VM_SMOKE_DIR=""
k2_vm_smoke_bg_start() { # <the smoke's command…>
    K2_VM_SMOKE_DIR="$PROJECT_DIR/target/release/vm-smoke-bg"
    rm -rf "$K2_VM_SMOKE_DIR"
    mkdir -p "$K2_VM_SMOKE_DIR"
    date +%s > "$K2_VM_SMOKE_DIR/t0"
    (
        set +e
        "$@"
        rc=$?
        date +%s > "$K2_VM_SMOKE_DIR/t1"
        echo "$rc" > "$K2_VM_SMOKE_DIR/rc.tmp" && mv "$K2_VM_SMOKE_DIR/rc.tmp" "$K2_VM_SMOKE_DIR/rc"
    ) > "$K2_VM_SMOKE_DIR/log" 2>&1 </dev/null &
    K2_VM_SMOKE_PID=$!
    echo "  The VM pairing smoke runs in the background (pid ${K2_VM_SMOKE_PID}; log $K2_VM_SMOKE_DIR/log);"
    echo "  it is collected before Step 8.6, before anything is uploaded, signed or tagged."
}
# Wait for it, show its log, FATAL when it failed. Nothing to do when it
# didn't run in the background.
k2_vm_smoke_bg_join() {
    [ -n "${K2_VM_SMOKE_DIR:-}" ] || return 0
    local rc t0 t1
    echo ""
    echo "  Waiting for the VM pairing smoke (Step 7.5, in the background)..."
    _rt_start 8.55:vm-smoke-wait "Wait for the VM pairing smoke (Step 7.5, in the background)"
    if [ -n "$K2_VM_SMOKE_PID" ]; then
        wait "$K2_VM_SMOKE_PID" 2>/dev/null || true
        K2_VM_SMOKE_PID=""
    fi
    rc="$(cat "$K2_VM_SMOKE_DIR/rc" 2>/dev/null || echo 1)"
    case "$rc" in ""|*[!0-9]*) rc=1 ;; esac
    _rt_end 8.55:vm-smoke-wait "$rc"
    t0="$(cat "$K2_VM_SMOKE_DIR/t0" 2>/dev/null || true)"
    t1="$(cat "$K2_VM_SMOKE_DIR/t1" 2>/dev/null || date +%s)"
    _rt_span 7.5:vm-smoke "VM pairing smoke (ran in the background from Step 7.5)" "$t0" "$t1" "$rc"
    echo "  --- VM pairing smoke (Step 7.5) ---"
    sed 's/^/  | /' "$K2_VM_SMOKE_DIR/log" 2>/dev/null || true
    K2_VM_SMOKE_DIR=""
    if [ "$rc" != 0 ]; then
        echo "  FATAL: the clean-VM pairing smoke failed (rc=$rc, above). No update signature, R2 upload, tag or GitHub release was made." >&2
        exit 1
    fi
    echo "  ✓ VM pairing smoke passed."
}
# The EXIT trap: stop it so the smoke script's own cleanup stops and deletes
# its VM. TERM goes to the smoke script itself (its TERM trap exits through
# cleanup, which ignores TERM), then to the command it was running at that
# moment (read before, so cleanup's own tart commands are never hit); then
# up to K2_VM_SMOKE_KILL_GRACE seconds (60) for cleanup, and only then KILL.
k2_vm_smoke_bg_kill() {
    [ -n "${K2_VM_SMOKE_PID:-}" ] || return 0
    local smoke kids k i=0 grace="${K2_VM_SMOKE_KILL_GRACE:-60}"
    smoke="$(pgrep -P "$K2_VM_SMOKE_PID" 2>/dev/null | head -n 1)"
    if [ -n "$smoke" ]; then
        kids="$(pgrep -P "$smoke" 2>/dev/null || true)"
        kill -TERM "$smoke" 2>/dev/null || true
        for k in $kids; do k2_kill_tree "$k"; done
        while kill -0 "$smoke" 2>/dev/null && [ "$i" -lt $((grace * 10)) ]; do sleep 0.1; i=$((i + 1)); done
        if kill -0 "$smoke" 2>/dev/null; then
            echo "  the VM smoke did not stop within ${grace}s: killed (its VM may be left: tart list)" >&2
            k2_kill_tree_hard "$smoke" 1
        fi
    fi
    k2_kill_tree_hard "$K2_VM_SMOKE_PID" 3
    wait "$K2_VM_SMOKE_PID" 2>/dev/null || true
    K2_VM_SMOKE_PID=""
}

# EXIT trap: stop shadow jobs nobody will read, a background standalone
# daemon build nobody will collect (Step 3.6), and drop the release lock.
# (The name is left over from the pre-tag Arch gate.)
k2_arch_gate_on_exit() {
    local rc=$?
    # A second Ctrl-C / TERM while this runs must not cut it short: the
    # cleanup below would be skipped and the release lock left (0.47.6).
    trap '' INT TERM
    # This Mac's own processes first (fast, bounded), then what needs the
    # network (SSH to the Windows box, compute and GitHub calls).
    k2_standalone_macos_daemon_kill || true
    k2_step105_kill || true
    k2_web_prebuild_kill || true
    k2_mac_build_kill || true
    k2_vm_smoke_bg_kill || true
    k2_intel_collect_bg_kill || true
    k2cr_rolling_kill || true
    k2rg_mac_check_bg_kill || true
    k2_gates_bg_kill || true
    k2rg_cancel_open || true
    k2_windows_bg_kill || true
    k2_intel_compute_cancel || true
    if k2_compute_on; then
        k2cr_cancel_open || true
        k2ccr_cancel_open || true
    fi
    k2_upload_kill || true
    k2rg_local_clean_done || true
    k2_release_restore_leftovers || true
    # The step timings: close what is open, write the end, print the table.
    _rt_finish "$rc"
    # Dry run: the per-step summary and DRY_EXIT (scripts/lib/release-dry.sh).
    if [ "${K2_RELEASE_DRY:-0}" = 1 ]; then k2dry_finish "$rc"; fi
    k2_release_lock_release
    exit "$rc"
}
trap k2_arch_gate_on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ── Step 0.4: Rust pin (rust-toolchain.toml) ──
k2dry_step 0.4 "Rust toolchain pin"
_rt_step 0.4 "Rust toolchain pin"
# Every build of this release (here, the K2 Compute nodes, GitHub) uses the
# same rustc. scripts/lib/rust-pin.sh. Escape: K2_SKIP_RUST_PIN_CHECK=1.
echo ""
echo "Step 0.4: Rust toolchain pin..."
k2_rust_pin_check
# Step 2 builds the k5 command's program universal (arm64 + x86_64): the
# pinned Rust needs both targets here, checked before anything is built.
k2_mac_k5_cli_targets_check || exit 1

# ── Step 0.45: Update-signing preflight (SS1/SS2) ──
k2dry_step 0.45 "Update-signing preflight + key copies test"
_rt_step 0.45 "Update-signing preflight + key copies test"
# Before any build, and on resumed runs too (Step 8.5 and 10.5 still sign):
# the key file (0600 in a 0700 dir), its keychain password, minisign, a
# self-test signature that verifies with the source tree's public key, and
# no TAURI_SIGNING_* secrets left on GitHub.
echo ""
echo "Step 0.45: Update-signing preflight..."
# The update keys must agree in every verifier copy (k2-release-keys
# `copies` test: lib.rs, cli/k2, install-daemon.sh, tauri.conf.json). A
# dropped copy would ship installs that can't verify this release.
CARGO_INCREMENTAL=0 cargo test -p k2-release-keys
bash "$PROJECT_DIR/scripts/sign-daemon.sh" --preflight "$VERSION"

# Windows is decided here (not at Step 9.5) because the approval (Step 1.55)
# names it.
# On by default (0.46.15); K2_SKIP_WINDOWS_NSIS=1 leaves it out.
export K2_SKIP_WINDOWS_NSIS="${K2_SKIP_WINDOWS_NSIS:-0}"

# ── Fast preflights & remote gate submit (before the signing approval) ──
# Fail fast on cheap local checks (~15–30 s) and kick off the remote K2 Compute
# gate jobs so they run in parallel while the human taps Face ID / Touch ID at
# Step 1.55 right below. The version bump (1) and WHATS_NEW build (1.5) run
# AFTER approval; on K2 Compute the gate jobs keep running through Steps 1–3
# and are collected at Step 3.9, so a failed gate exits before anything is
# notarized, tagged, published or Authenticode-signed (the EXIT trap restores
# the bump files; the unused session simply expires or is replaced via
# --replace on the fix commit). K2_RELEASE_GATES=local waits at Step 0.5.
# Record brand-generated files that started clean even on SKIP_BUILD=1 resumes
# (Step 8.6/8.65 may rewrite brand.generated.ts / hosts.generated.ts).
k2_release_snapshot_clean_files

K2_GATES_WHERE=""
if [ "$SKIP_BUILD" = 0 ]; then
# ── Step 0.55: Root-helper signing preflight (prd-k2-root-helper-v1 §9.1) ──
k2dry_step 0.55 "Root-helper key preflights (helper, k2-node, engine)"
_rt_step 0.55 "Root-helper key preflights (helper, k2-node, engine)"
# The helper is signed after CI builds it (Step 10.5) with the SEPARATE
# root-helper key that lives only on this Mac. Fail now, not after a
# 30-minute build, if the key / keychain password / RELEASE_KEYS are not
# ready. Escape (no root-helper signature this release; boxes keep their
# current helper): K2_SKIP_ROOT_HELPER_SIGN=1 (loud).
echo ""
if [ "${K2_SKIP_ROOT_HELPER_SIGN:-0}" = "1" ]; then
    echo "  WARNING: K2_SKIP_ROOT_HELPER_SIGN=1 — this release's k2-root-helper will NOT be signed;" >&2
    echo "  WARNING: auto-heal and install-root-helper.sh --version refuse unsigned assets." >&2
else
    echo "Step 0.55: Root-helper signing preflight..."
    bash "$PROJECT_DIR/scripts/sign-root-helper.sh" --preflight
fi
# k2-node (prd-k2-node-admin-v1 §8.1) is signed with the SAME root-helper key
# at Step 10.5: nodes self-update only to builds signed by it. Escape (no
# k2-node signature this release; nodes and `k2 compute local enable`
# downloads refuse the unsigned assets, nothing breaks): K2_SKIP_K2_NODE_SIGN=1.
if [ "${K2_SKIP_K2_NODE_SIGN:-0}" = "1" ]; then
    echo "  WARNING: K2_SKIP_K2_NODE_SIGN=1 — this release's k2-node assets will NOT be signed;" >&2
    echo "  WARNING: compute nodes can't update to it and Linux daemons can't download it." >&2
else
    echo "Step 0.55: k2-node signing preflight (root-helper key)..."
    bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --preflight
fi
# k2-app-engine (prd-k2-app-runtime-v1 §10.6, S11) is signed with the SAME
# root-helper key at Step 10.5: the root helper installs only builds signed
# by it. Escape (no engine signature this release; `apps install-engine`
# and the daemon's download refuse the unsigned assets, guarded Apps stay
# on the installed engine): K2_SKIP_APP_ENGINE_SIGN=1.
if [ "${K2_SKIP_APP_ENGINE_SIGN:-0}" = "1" ]; then
    echo "  WARNING: K2_SKIP_APP_ENGINE_SIGN=1 — this release's k2-app-engine assets will NOT be signed;" >&2
    echo "  WARNING: boxes can't install or update the App engine from it." >&2
else
    echo "Step 0.55: k2-app-engine signing preflight (root-helper key)..."
    bash "$PROJECT_DIR/scripts/sign-app-engine.sh" --preflight
fi

# Read-only WHATS_NEW preflight (fail fast before bothering the human for approval;
# whatsnew.sh build still runs at Step 1.5 after gates pass so a failed gate leaves
# the working tree untouched).
if [ ! -f "WHATS_NEW.md" ]; then
    echo "  ERROR: WHATS_NEW.md not found at repo root." >&2
    echo "  Create it before releasing — see existing entries for format." >&2
    exit 1
fi
if [ -d "whatsnew.d/${VERSION}" ]; then
    bash scripts/whatsnew.sh check "${VERSION}"
elif ! grep -qE "^## ${VERSION//./\\.} " WHATS_NEW.md; then
    echo "  ERROR: WHATS_NEW.md has no '## ${VERSION} — ...' section." >&2
    echo "" >&2
    echo "  Every release needs a user-facing changelog entry. Add a" >&2
    echo "  section like:" >&2
    echo "" >&2
    echo "    ## ${VERSION} — Short headline" >&2
    echo "" >&2
    echo "    Friendly 1–3 paragraph description of what changed for" >&2
    echo "    end users. Lead with what they'll notice, not implementation" >&2
    echo "    detail. The Tauri app shows this in a popup on first launch" >&2
    echo "    after this version installs." >&2
    echo "" >&2
    echo "  Then re-run: ./scripts/release.sh ${VERSION} ${NOTES_FILE:-<notes-file>}" >&2
    exit 1
fi

# Catch leftover bump/brand files from an earlier failed/killed release run
# BEFORE Step 0.5 submits compute jobs or Step 1.55 prompts for approval.
k2_release_leftovers_preflight || exit 1
# An opted-in Intel compute leg (K2_INTEL_MAC_BUILD=compute) that can't run
# stops the release here, not with a quiet local build at Step 7.2.
k2_intel_compute_preflight || exit 1

# ── Step 0.5 (submit): fast local checks + submit remote compute gates ──
# No private name in what the CLI prints; the release needs the list
# (K2_PRIVATE_NAMES_FILE, default ~/.k2-release/private-names.salted).
if k2dry_on; then echo "  [dry] would: K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh"
else K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh || { echo "FATAL: the private-names gate failed (above)." >&2; exit 1; }; fi
# The generic card's K and N rows against the Steward's private verb list
# (K2_VERB_LIST, default .k2/prds/owner-card-verbs-0471.md): a release
# needs the list, so a missing one fails here, never skips.
if k2dry_on; then echo "  [dry] would: K2_VERB_LIST_REQUIRED=1 bash scripts/permission-cards/verb-list-gate.sh"
else K2_VERB_LIST_REQUIRED=1 bash scripts/permission-cards/verb-list-gate.sh || { echo "FATAL: the verb-list gate failed (above)." >&2; exit 1; }; fi
# The CLIs' own folder trust dialogs still read the way K2's detector knows
# (0.46.20, crates/k2-daemon/src/trust_dialog_wording.txt): every pinned
# string must be in the Claude, Codex, Gemini and cursor-agent installed on
# this Mac. Here, never on a node (the nodes don't have the CLIs). A string
# gone or a CLI missing stops the release.
if k2dry_on; then echo "  [dry] would: bash scripts/ci/trust-dialog-wording.sh"
else bash scripts/ci/trust-dialog-wording.sh || { echo "FATAL: the trust dialog wording gate failed (above): a CLI reworded its folder trust dialog, or isn't installed here. Copy its new strings into crates/k2-daemon/src/trust_dialog_wording.txt (and the detector in classify_routes.rs), or install it." >&2; exit 1; }; fi
# The release and update tooling's own tests (0.47.6): this script's
# compute wiring (Steps 8.5-10.6) and update signing plus the installers'
# signature checks. Bash, stubbed: temp homes, a stub keychain, throwaway
# keys, no network, no cargo. Here, never on a node: ~4 min on a fast Mac
# (release-compute-mode 12 s, updater-signing 3m43s). checks.sh web was their
# only runner and posted nothing, so both went red unseen (12-12 to 12-16).
# A fresh run only (a resume from Step 5 on skips them, like the gate jobs).
# Each runs under env -i with an allowlist: HOME, PATH, TMPDIR, the locale,
# USER, LOGNAME and SHELL, never this run's settings (K2RN_BRAND_ID=k5 turned
# 20 rows red), its signing variables or its tokens. A red one stops the
# release, named, with its FAIL lines.
k2_release_tooling_tests() {
    local t log v
    local keep=()
    for v in HOME PATH TMPDIR LANG LC_ALL LC_CTYPE USER LOGNAME SHELL; do
        [ -n "${!v:-}" ] && keep+=("$v=${!v}")
    done
    for t in tests/packaging/release-compute-mode.sh tests/packaging/updater-signing.sh; do
        if k2dry_on; then echo "  [dry] would: bash $t"; continue; fi
        echo "  $t..."
        log="$(mktemp -t k2-release-tooling-XXXXXX)"
        if env -i ${keep[@]+"${keep[@]}"} bash "$PROJECT_DIR/$t" >"$log" 2>&1; then
            tail -n 1 "$log" | sed 's/^/    /'
            rm -f "$log"
        else
            { grep -E '^ *FAIL' "$log" || true; tail -n 3 "$log"; } | sed 's/^/    /' >&2
            echo "FATAL: the release tooling test $t failed (above; its whole output: $log)." >&2
            return 1
        fi
    done
}
if [ "${RESUME_STEP:-0}" -lt 5 ]; then
k2_release_tooling_tests || exit 1
K2_GATES_WHERE="$(k2rg_mode)"
if [ "$K2_GATES_WHERE" = compute ] && ! k2rg_reachable; then
    echo "  K2 Compute is unreachable ($K2RG_WHY):"
    echo "  running the gates here, one after another (the old path, K2_RELEASE_GATES=local)."
    K2_GATES_WHERE=local
fi
if [ "$K2_GATES_WHERE" = compute ]; then
    k2rg_begin "$(git rev-parse HEAD)" release
    k2rg_submit_rc=0
    k2rg_submit_all || k2rg_submit_rc=$?
    if [ "$k2rg_submit_rc" = 2 ]; then
        # 0.47.6: no granted node is free for the vitest shards outside the
        # release's build nodes (above). Not the local gates: fix the
        # grants, or K2_RELEASE_VITEST_ALLOW_FALLBACK=1.
        k2rg_cancel_open
        echo "FATAL: the vitest shards have no granted node outside K2_RELEASE_VITEST_AVOID (above); the release stops here." >&2
        exit 1
    elif [ "$k2rg_submit_rc" != 0 ]; then
        k2rg_cancel_open
        echo "  K2 Compute refused a gate job (above): running the gates here, one after another (the old path)."
        K2_GATES_WHERE=local
    fi
fi
# The macOS check (cargo-macos, here) starts now too, in the background, in
# a checkout of its own at this commit plus the uncommitted files (0.47.6;
# scripts/lib/release-gates.sh "The macOS check beside the release"): it
# runs while the approval waits and Steps 1-3 build, and Step 3.9 collects
# it before anything goes to Apple. K2_RELEASE_MAC_CHECK_BG=0, or a
# checkout that can't be set up: the foreground check at Step 0.5.
if [ "$K2_GATES_WHERE" = compute ] && [ "$(_k2rg_mac_where)" = local ] && k2rg_mac_check_bg_on; then
    k2rg_mac_check_bg_start "$PROJECT_DIR" \
        || echo "  (the macOS check runs here at Step 0.5 instead, in the foreground)"
fi
fi
else
    # A resumed run: the first run ran the preflights and never submits new gate jobs.
    _rt_skip 0.55
fi # SKIP_BUILD (fast preflights and remote gate submit before approval)

# ── Step 1.52: the successor block, checked before the approval (optional) ──
# K2_SUCCESSOR_JSON=<file>: this release's latest.json and daemon-latest.json
# carry a signed `successor` block (K5 ships as a new app; the shape is in
# scripts/successor-block.py and crates/k2-release-keys/src/successor.rs).
# Unset (the default): no block, nothing changes.
if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then
    echo ""
    echo "Step 1.52: Successor block ${K2_SUCCESSOR_JSON}..."
    [ -f "$K2_SUCCESSOR_JSON" ] || { echo "FATAL: K2_SUCCESSOR_JSON=$K2_SUCCESSOR_JSON is not a file" >&2; exit 1; }
    K2_SUCCESSOR_JSON="$(cd "$(dirname "$K2_SUCCESSOR_JSON")" && pwd)/$(basename "$K2_SUCCESSOR_JSON")"
    python3 -I "$PROJECT_DIR/scripts/successor-block.py" canonical "$K2_SUCCESSOR_JSON" >/dev/null \
        || { echo "FATAL: K2_SUCCESSOR_JSON is not a successor block K2 would show (above)" >&2; exit 1; }
    # The bridge set (plan-release-from-m5 C2): the note and K5's disk image
    # must be signed by U2 or U3, the only keys K2 0.46.20 will ever trust.
    _succ_kid="$(k2u_slot_key_id u2)" || { echo "FATAL: can't tell which update key this Mac signs with (above)" >&2; exit 1; }
    k2u_bridge_key_ok "$_succ_kid" "this Mac's update key" \
        || { echo "FATAL: K2_SUCCESSOR_JSON: successor signing runs on z3mbpZ (above)" >&2; exit 1; }
    echo "  The block is well formed; Step 8.6 signs it (U2) into both manifests."
fi

# ── Step 1.55: Signing approval, once: phone Face ID, Touch ID or password (prd-signing-user-v1 S2) ──
k2dry_step 1.55 "Signing approval (skipped in a rehearsal)"
_rt_step 1.55 "Signing approval"
# Right after the fast local preflights (0.4, 0.45, 0.55, WHATS_NEW check,
# private-names, trust-dialog, the release tooling tests, 1.52) and remote gate
# submission, so the person taps Face ID while still at the keyboard (~4 min
# in, nearly all of it updater-signing.sh; ~30 s before 0.47.6) instead of waiting 20+ min
# for gates while a 15-min phone card expires. Remote compute gates run in
# parallel; the version bump (Step 1) and all builds happen strictly AFTER
# approval, the gates are collected at Step 3.9, and a failed gate exits with
# nothing notarized, tagged or published (the unused session expires or is
# replaced via --replace on the fix commit).
# A missed prompt times out (K2_SIGN_APPROVE_TIMEOUT_MIN, default 15, matching
# policy challenge_minutes) and the EXIT trap cancels the submitted gate jobs.
# The session binds this version, the pre-bump base commit (HEAD now; HEAD^ on
# a resume after Step 8.9's release commit) and the asset list (after
# scripts/release-exceptions.tsv loaded above), for 12 h, covering
# K2_RELEASE_RESUME (resumed runs skip both SKIP_BUILD blocks but still reach
# here and reuse the session) and by-hand sign-daemon.sh re-runs; after that
# it asks to RE-APPROVE. K2_SIGNER=keychain skips it.
echo ""
echo "Step 1.55: Signing approval (Touch ID or your Mac login password)..."
if [ "$K2_SIGNER" = k2sign ]; then
    K2_SIGN_BASE="$(git rev-parse HEAD)"
    # A resumed run after Step 8.9 sits on the release commit: its parent
    # is the base the session was approved for.
    if [ "$(git log -1 --format=%s HEAD)" = "chore(release): ${TAG}" ]; then
        K2_SIGN_BASE="$(git rev-parse HEAD^)"
    fi
    K2_SIGN_ASSETS=("$K2RN_APP_TARBALL" k2-daemon-macos-aarch64)
    # The Linux daemons and k5-cli, unless this version's Linux builds are
    # deferred (scripts/release-exceptions.tsv): then they aren't built, and
    # the approval doesn't name them.
    if [ "$K2RN_LINUX_DEFERRED" != 1 ]; then
        K2_SIGN_ASSETS+=(k2-daemon-linux-x86_64 k2-daemon-linux-aarch64 k5-cli-linux-x86_64 k5-cli-linux-aarch64)
    fi
    # The Intel Mac's update bundle and daemon (Step 7.2), when the brand
    # ships the Intel app.
    if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
        K2_SIGN_ASSETS+=("$K2RN_APP_TARBALL_X64" k2-daemon-macos-x86_64)
    fi
    if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
        # Step 8.65's manifest: named here, so the approval covers it.
        K2_SIGN_ASSETS+=(web-bundle-manifest-k5.json)
    fi
    # The successor block (Step 8.6), approved by name like every asset.
    if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then
        K2_SIGN_ASSETS+=(k2-successor.json)
    fi
    # Brand k5: the disk image the successor note downloads (Step 9 signs it).
    [ -z "${K5_DMG_ASSET:-}" ] || K2_SIGN_ASSETS+=("$K5_DMG_ASSET")
    # ...and the Intel Mac's disk image when the brand builds one (Step 7.2).
    if [ -n "${K5_DMG_ASSET:-}" ] && [ "${K2RN_MAC_X64:-0}" = 1 ]; then K2_SIGN_ASSETS+=("$K2RN_DMG_X64"); fi
    if [ "${K2_SKIP_WINDOWS_NSIS}" != "1" ]; then
        K2_SIGN_ASSETS+=(--windows setup.exe "$K2RN_SETUP_EXE")
        # Windows code signing follows the signer's policy (ac.enabled), never an env
        # var, so a release can't quietly ship unsigned once it's on. Prove the Azure
        # path now, before the approval and before any build; it costs one signature.
        # A signer that can't answer stops here: failing to ask is not the same as off.
        K2_AC_STATUS="$(k2u_k2sign status "$VERSION")" || { echo "ERROR: k2sign status failed (above), so this release can't tell whether Windows code signing is on. Nothing was built." >&2; exit 1; }
        K2_AC_ON=0
        case "$(printf '%s' "$K2_AC_STATUS" | k2sa_status_field ac_enabled)" in
            true)
                K2_AC_ON=1
                echo "  Windows code signing is on: checking the Azure path (one test signature)..."
                k2u_k2sign ac-selfcheck >/dev/null || { echo "ERROR: k2sign ac-selfcheck failed (above). Nothing was built." >&2; exit 1; }
                ;;
            false) ;;
            *) echo "ERROR: k2sign status doesn't say whether Windows code signing is on. Nothing was built." >&2; exit 1 ;;
        esac
    fi
    _rt_start 1.55:approval "Waiting for a person to approve the signing (Touch ID, password or phone)" waiting
    k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1
    _rt_end 1.55:approval
    K2_SIGN_APPROVAL_DONE=1
else
    echo "  K2_SIGNER=keychain (rollback): no approval session; the stopgap signs as this user."
    K2_SIGN_APPROVAL_DONE=1
fi

# ── The names Steps 3–7.2 share ──
# Set here, before the fresh-run and K2_RELEASE_RESUME=5|6|7 paths split:
# a resumed run skips Steps 3–4, where they used to be set first, and under
# set -u its Step 7 notarization and Step 7.2 (the Intel app) then stopped
# on an unbound name, after Step 1.6c had already sent the Linux and
# Windows builds. Steps 3, 3.6 and 4 still set (and check) them as before.
ENTITLEMENTS="${PROJECT_DIR}/src-tauri/entitlements.plist"
DAEMON_ENTITLEMENTS="${PROJECT_DIR}/src-tauri/entitlements-daemon.plist"
STANDALONE_STAGE="$PROJECT_DIR/target/release/standalone-daemon"
NOTARY_AUTH=()
while IFS= read -r arg; do NOTARY_AUTH+=("$arg"); done < <(notary_auth_args)
# Poll the background standalone daemon build only when one was started
# (Step 3.6 of this run): a resumed run has none, and builds it at Step 8.5.
k2_standalone_poll_started() {
    [ -n "${K2_STANDALONE_PID:-}" ] || [ -n "${K2_STANDALONE_RC:-}" ] || return 0
    k2_standalone_macos_daemon_poll "$STANDALONE_STAGE"
}

if [ "$SKIP_BUILD" = 0 ]; then
if [ "${RESUME_STEP:-0}" -lt 5 ]; then
# ── Step 0.5: Pre-flight quality gates (wait + local macOS check, or local fallback) ──
k2dry_step 0.5 "Pre-flight gates (cargo, typecheck, vitest, vite:build:web)"
_rt_step 0.5 "Pre-flight gates (cargo, typecheck, vitest, vite:build:web)"
# Added at 0.40.31 when the tree first reached warning-zero / typecheck-zero.
# Fail the release before anything leaves this Mac if regressions slipped in.
# On K2 Compute (the default) the jobs are waited on in the background from
# here and collected at Step 3.9, before Step 4 sends anything to Apple
# (k2_gates_bg_start above has the why); the local paths wait here.
# NOTE: bare `tsc --noEmit` is vacuous here (root tsconfig has files:[] +
# references) — typecheck:web (tsconfig.web.json) is the real renderer check.
# typecheck:web runs tsc-rs (pinned, TS 7 rules; docs/typecheck.md).
# vite:build:web is the hosted-SPA production build (vite.config.web.ts) —
# typecheck alone does not prove the Vite graph / CSS / assets still bundle.
# R2 publish is Step 8.6 and stays best-effort; this gate is build-only.
# The local commands (k2rg_local in scripts/lib/release-gates.sh) use the
# same mac build env as the release build (scripts/lib/build-binaries.sh):
# SDKROOT from xcrun, the cmake policy floor, and no half-configured cmake
# dirs. Without it the check build's vendored cmake (llama-cpp-sys) picked
# the Command Line Tools' default SDK, which on macOS 27 the Xcode 26.5 ld
# rejects ("tapi: unknown architecture"): 0.46.3 attempt 1 died here.
echo ""
echo "Step 0.5: Pre-flight gates (cargo -D warnings, typecheck:web (tsc-rs), vitest, vite:build:web)..."
if [ "$K2_GATES_WHERE" = local ]; then
    k2rg_local_all
else
    if [ "$(_k2rg_mac_where)" = local ] && [ -n "${K2RG_MAC_BG_DIR:-}" ]; then
        if [ "${K2RG_MAC_BG_JOIN:-3.9}" = 0.5 ] || k2rg_mac_check_bg_failed; then
            # Under 24 GiB (or a cold target dir): it overlapped the approval
            # only; collected now, before the bump, the submits and the build.
            k2_mac_check_collect 0.5
        else
            echo "  cargo-macos: running here in the background since before the approval (its own checkout"
            echo "  and target dir); Step 3.9 collects it, and a failure stops the run as soon as it is seen."
        fi
    elif [ "$(_k2rg_mac_where)" = local ]; then
        # In the foreground (K2_RELEASE_MAC_CHECK_BG=0): it shares this
        # Mac's target/ with Step 2 and must check the tree before the
        # version bump changes every crate.
        echo "  cargo-macos: here, beside the jobs (cargo check -D warnings)..."
        k2rg_local cargo-macos
        echo "  ✓ cargo-macos      here"
    fi
    k2_gates_bg_start || exit 1
fi

# ── Step 0.6: Linux build gate (a K2 Compute job; K2_LINUX_GATE=ssh = the old box) ──
k2dry_step 0.6 "Linux build gate"
_rt_step 0.6 "Linux build gate"
# Shared with scripts/build-app.sh — full rationale and settings live in
# scripts/linux-build-gate.sh: `cargo check --workspace --all-targets`
# (the k2 crate too) at HEAD on a Linux node, --tier ci, the pinned Rust.
# No GitHub runner is involved. Escape: K2_SKIP_LINUX_GATE=1 (loud).
# On K2 Compute it is the cargo-linux gate job: Step 3.9 checks it with the
# others (and runs this script there if that job had a node problem).
echo ""
echo "Step 0.6: Linux build gate..."
if [ "$K2_GATES_WHERE" = compute ]; then
    echo "  cargo-linux is one of the gate jobs: checked with them at Step 3.9."
elif [ "${K2RG_LINUX_OK:-0}" = 1 ]; then
    echo "  passed in Step 0.5 (cargo-linux, job ${K2RG_LINUX_JOB})."
else
"$PROJECT_DIR/scripts/linux-build-gate.sh"
fi

# ── Step 1: Bump version ──
k2dry_step 1 "Version bump (scratch tree only)"
_rt_step 1 "Version bump"
echo ""
echo "Step 1: Bumping version to ${VERSION}..."
k2_release_apply_version_bump
echo "  Done."

# ── Step 1.5: Verify WHATS_NEW.md has an entry for this version ──
k2dry_step 1.5 "WHATS_NEW.md entry"
_rt_step 1.5 "WHATS_NEW.md entry"
#
# 0.38.7 release-script contract: every released version MUST have a
# matching `## <version>` header in WHATS_NEW.md (the user-facing
# changelog the Tauri popup displays on first launch after update).
#
# Checked read-only before approval above; here (after gates pass) any
# whatsnew.d/<version> fragments are joined into WHATS_NEW.md and re-verified
# before Step 1.6c builds.
echo ""
echo "Step 1.5: Verifying WHATS_NEW.md has an entry for ${VERSION}..."
if [ ! -f "WHATS_NEW.md" ]; then
    echo "  ERROR: WHATS_NEW.md not found at repo root." >&2
    echo "  Create it before releasing — see existing entries for format." >&2
    exit 1
fi
# What's New from fragments (scripts/whatsnew.sh): a version that has a
# whatsnew.d/<version> folder is checked and joined into WHATS_NEW.md
# here. A version with no folder is hand-written in WHATS_NEW.md, as before.
if [ -d "whatsnew.d/${VERSION}" ]; then
    echo "  whatsnew.d/${VERSION}: checking the fragments and writing the section..."
    bash scripts/whatsnew.sh check "${VERSION}"
    K2_RELEASE_TOUCHED_WHATSNEW=1
    bash scripts/whatsnew.sh build "${VERSION}"
fi
if ! grep -qE "^## ${VERSION//./\\.} " WHATS_NEW.md; then
    echo "  ERROR: WHATS_NEW.md has no '## ${VERSION} — ...' section." >&2
    echo "" >&2
    echo "  Every release needs a user-facing changelog entry. Add a" >&2
    echo "  section like:" >&2
    echo "" >&2
    echo "    ## ${VERSION} — Short headline" >&2
    echo "" >&2
    echo "    Friendly 1–3 paragraph description of what changed for" >&2
    echo "    end users. Lead with what they'll notice, not implementation" >&2
    echo "    detail. The Tauri app shows this in a popup on first launch" >&2
    echo "    after this version installs." >&2
    echo "" >&2
    echo "  Then re-run: ./scripts/release.sh ${VERSION} ${NOTES_FILE:-<notes-file>}" >&2
    exit 1
fi
echo "  Found '## ${VERSION}' entry. OK to proceed."

# ── Step 1.6c: Linux (K2 Compute) + Windows (AX41) builds, + the Intel Mac's
# app on compute only when K2_INTEL_MAC_BUILD=compute (opt-in; default local:
# Step 7.2 builds it on this Mac). Compute mode needs K2_INTEL_MAC_NODE and
# runs --exclusive; scripts/lib/release-intel-compute.sh. ──
k2dry_step 1.6c "Linux (K2 Compute) + Windows (AX41) builds (submit)"
_rt_step 1.6c "Linux (K2 Compute) + Windows (AX41) builds (submit)"
k2_shadow_start
k2_windows_bg_start
k2_intel_compute_start || exit 1
# The Intel app's collect in the background (K2_RELEASE_INTEL_COLLECT_BG=0:
# at Step 7.2): it signs and notarizes only after Step 3.9 (k2_intel_collect_bg_go).
k2_intel_collect_bg_start "$SIGNING_IDENTITY" "$ENTITLEMENTS" "$DAEMON_ENTITLEMENTS" "${NOTARY_AUTH[@]}" || exit 1

# ── Step 2: Build K2.app + every sidecar binary ──
k2dry_step 2 "Build K2.app + sidecars"
_rt_step 2 "Build K2.app + sidecars"
#
# One shared build step for dev-build.sh, build-app.sh and release.sh:
# scripts/lib/build-binaries.sh. It runs `tauri build` (frontend + the `k2`
# Tauri crate + bundle, in its own target dir target/tauri) AT THE SAME
# TIME as the build of k2-daemon + k2-power-helper, k2-ptyd, k2-export,
# k2-node, k2-menubar and k2-deskd in release mode, in ONE cargo call
# (K2_MAC_SIDECAR_CARGO_ARGS: one feature resolution, so the shared crates
# compile once; Step 8.5 reuses them), and copies them in: `tauri build`
# copies only its own primary bin into the bundle. The sidecars are the
# long pole (17–21 min); the tauri build (4–7.5) runs inside that.
# K2_MAC_BUILD_PARALLEL=0 runs them one after the other as before.
#
# k2-daemon is a peer binary to the main Tauri app that owns the
# persistent-agent runtime (launched by launchd, outlives the Tauri
# process). Since 0.43.2 it ships in a nested background-only helper
# app, `Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon`, so
# Activity Monitor shows the K2 icon + "K2 Daemon". The app finds it
# via `k2_core::daemon_lifecycle::bundled_daemon_path` (plist install
# + heal); sidecars stay in `Contents/MacOS/`. k2-ptyd (PRD
# prd-k2-ptyd-v1 §7.1), the PTY host the daemon launches so agents can
# outlive it, is nested beside k2-daemon (the daemon looks next to its
# own exe), signed inside k2_daemon_helper_sign (hardened runtime, no
# entitlements), notarized with the app below. Own version line:
# release.sh never bumps crates/k2-ptyd. k2-node rides inside K2.app so
# Settings → Compute installs it; k2-menubar is staged to ~/.k2/bin on
# first GUI open. Hardened-runtime signing in Step 3 covers them all.
# The k5 command's program, Contents/MacOS/k5-cli (universal, its own cargo
# call after the sidecars), ships off by default: only the owner's switch
# runs it (k2-client's cli_install decides).
# OAuth client id/secret already required + exported (require_mail_oauth_build_env).
echo ""
echo "Step 2: Building release (K2.app + sidecars)..."
export APPLE_SIGNING_IDENTITY="$SIGNING_IDENTITY"
export APPLE_TEAM_ID="36B8R93HXV"
# A gate job or the macOS check that fails while the build runs stops it
# then (k2_release_build_stop_check), not after it; only when they run in
# the background (compute gates).
# Step 2's alone (cleared right after; the Intel and standalone builds
# later have none).
if [ -n "${K2_GATES_BG_PID:-}" ] || [ -n "${K2RG_MAC_BG_PID:-}" ]; then
    K2_MAC_BUILD_STOP_CHECK=k2_release_build_stop_check
fi
k2_build_mac_binaries "target/release/bundle/macos/${K2RN_APP}"
unset K2_MAC_BUILD_STOP_CHECK
echo "  Build complete."
# A gate that failed at the build's very end stops the run here (k2_gates_bg_poll).
k2_gates_bg_poll 2

# ── Step 3: Sign with hardened runtime ──
k2dry_step 3 "Developer ID signing (hardened runtime)"
_rt_step 3 "Developer ID signing (hardened runtime)"
echo ""
echo "Step 3: Signing with hardened runtime..."
# 0.37.9: pass --entitlements so codesign attaches our requested
# capabilities (audio-input for Apple Dictation, JIT/library
# validation relaxations for wry/WKWebView). Without this, the
# hardened runtime denies audio access and Fn-Fn silently fails.
ENTITLEMENTS="${PROJECT_DIR}/src-tauri/entitlements.plist"
if [ ! -f "$ENTITLEMENTS" ]; then
    echo "  FATAL: entitlements file not found at $ENTITLEMENTS" >&2
    exit 1
fi
# Inner binaries first (Apple requires sub-binaries signed before the
# outer bundle, otherwise codesign rejects with 'resource fork … not
# allowed').
# The k5 command's program first: the same Developer ID, its own identifier
# (dev.k2.app.k5-cli, never the daemon's), hardened runtime, no
# entitlements and so no keychain access group. Notarized with the app.
# Its universal file has an x86_64 slice the linker leaves unsigned, and
# signing Contents/MacOS/k2 (the bundle's main executable) refuses unsigned
# code beside it ("code object is not signed at all ... k5-cli").
k2_k5_cli_sign "target/release/bundle/macos/${K2RN_APP}" "$SIGNING_IDENTITY" || exit 1
# Nested K2 Daemon.app: its own, smaller entitlements (K2 vault KV6/VS14).
DAEMON_ENTITLEMENTS="${PROJECT_DIR}/src-tauri/entitlements-daemon.plist"
[ -f "$DAEMON_ENTITLEMENTS" ] || { echo "  FATAL: daemon entitlements not found at $DAEMON_ENTITLEMENTS" >&2; exit 1; }
k2_daemon_helper_sign "target/release/bundle/macos/${K2RN_APP}" "$SIGNING_IDENTITY" "$DAEMON_ENTITLEMENTS"
# Nested K2 Screen.app (remote desktop): hardened runtime, no entitlements.
k2_screen_helper_sign "target/release/bundle/macos/${K2RN_APP}" "$SIGNING_IDENTITY"
# Nested K5 Handover.app (brand k5): runtime,kill,hard,library, no entitlements.
if k5_handover_wanted; then k5_handover_sign "target/release/bundle/macos/${K2RN_APP}" "$SIGNING_IDENTITY" || exit 1; fi
codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS" \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-menubar"
codesign --force --options runtime --timestamp \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-power-helper"
codesign --force --options runtime --timestamp \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-node"
# frpc tunnel sidecar (Tauri externalBin → Contents/MacOS/frpc). Re-sign
# with hardened runtime so the binary the app stages to ~/.k2/bin/frpc
# is notarization-covered and runs without a Gatekeeper quarantine block.
FRPC_BIN="target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/frpc"
if [ -x "$FRPC_BIN" ]; then
    codesign --force --options runtime --timestamp \
        --sign "$SIGNING_IDENTITY" \
        "$FRPC_BIN"
    echo "  Signed frpc sidecar."
else
    echo "  WARNING: frpc sidecar not found at $FRPC_BIN — K2 Connect host" >&2
    echo "  setup will require a manual frpc install. Did fetch-frpc.sh run?" >&2
fi
# The main program after every program beside it, then the bundle (the
# Intel leg's k2_mac_sign_app signs in the same order; its x86_64 sidecars
# come out of the cross build unsigned, so main-first fails there).
codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS" \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2" || exit 1
codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS" \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/macos/${K2RN_APP}"
echo "  Signed (main + K2 Daemon.app + k2-ptyd + k2-export + k2-deckrender + k2-scenerender + K2 Screen.app + k5-cli + frpc + bundle) with entitlements."
k2_daemon_helper_verify "target/release/bundle/macos/${K2RN_APP}"
k2_daemon_helper_verify_signed "target/release/bundle/macos/${K2RN_APP}"
k2_k5_cli_verify_signed "target/release/bundle/macos/${K2RN_APP}" || exit 1
# K2 Screen: identifier, runtime, team, no forbidden entitlement, and the
# AMFI exec check (it matters most once a provisioning profile rides in it).
k2_screen_helper_verify "target/release/bundle/macos/${K2RN_APP}"
k2_screen_helper_verify_signed "target/release/bundle/macos/${K2RN_APP}"
# K5 Handover.app: the flags K2 0.46.20 checks (brand k5); none elsewhere (C11).
if k5_handover_wanted; then
    k5_handover_verify "target/release/bundle/macos/${K2RN_APP}" || exit 1
    k5_handover_verify_signed "target/release/bundle/macos/${K2RN_APP}" || exit 1
else
    k5_handover_verify_absent "target/release/bundle/macos/${K2RN_APP}" || exit 1
fi
# The bridge's strings check (PRD bridge 6.4, T2c): no program in the signed
# bundle holds the handover's test-rig successor or a debug k2-deskd's
# marker; in a partner build (K2_BRAND_DIR), none of the switch's words
# either (T23). Reads only. The DMG is made from this same bundle (Step 6).
k2_bridge_strings_check "target/release/bundle/macos/${K2RN_APP}" || exit 1
# The shell CLI where the switch and the command links look, and in brand
# k5 the switch's own lookup run in this signed app (0.47.1: K5 0.47.0's
# switch looked for _up_/cli/k5, which no bundle had). Reads only.
k2_bundled_script_check "target/release/bundle/macos/${K2RN_APP}" || exit 1
k2_gates_bg_poll 3

# ── Step 3.5: Launch smoke-test — catch AMFI exec rejections (0.40.6 regression) ──
k2dry_step 3.5 "Launch smoke-test (AMFI)"
_rt_step 3.5 "Launch smoke-test (AMFI)"
# A signed Developer-ID app carrying a RESTRICTED entitlement (e.g.
# keychain-access-groups) with NO embedded provisioning profile is SIGKILL'd by
# AMFI at exec — it notarizes fine but users get the Finder "K2 can't be opened"
# dialog. `tauri dev` never enforces this, so it slips past dev testing. Exec the
# freshly-signed binary here and FAIL the release if AMFI kills it (rc 137),
# BEFORE wasting a notarization round-trip or publishing an un-launchable build.
echo ""
echo "Step 3.5: Launch smoke-test (AMFI exec check)..."
# `k2 --version` prints and exits before the app starts (0.46.6), so this
# check never runs the daemon version check from an uninstalled bundle
# (that used to kickstart the running daemon). Exit 0 = launchable.
SMOKE_BIN="target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2"
"$SMOKE_BIN" --version >/tmp/k2-smoke.out 2>&1 &
SMOKE_PID=$!
sleep 2
if kill -0 "$SMOKE_PID" 2>/dev/null; then
    # Alive past the AMFI exec check = launchable. A GUI app ignores SIGTERM and
    # never exits on its own, so SIGKILL it + its children and do NOT `wait` —
    # waiting on a SIGTERM-ignoring GUI hangs the release until the harness
    # timeout (the 0.40.6 re-release failure). kill -9 is uncatchable.
    # disown first so bash does not print "<pid> Killed: 9" for our own kill.
    disown "$SMOKE_PID" 2>/dev/null || true
    pkill -9 -P "$SMOKE_PID" 2>/dev/null || true
    kill -9 "$SMOKE_PID" 2>/dev/null || true
    echo "  ✓ App survived exec (not AMFI-killed) — launchable. Smoke check stopped (expected)."
else
    SMOKE_RC=0; wait "$SMOKE_PID" 2>/dev/null || SMOKE_RC=$?
    if [ "$SMOKE_RC" -eq 137 ]; then
        echo "  FATAL: signed app was SIGKILL'd at launch (137 = AMFI) — almost certainly a" >&2
        echo "  restricted entitlement without a provisioning profile. NOT releasing." >&2
        echo "  Check src-tauri/entitlements.plist. smoke output:" >&2
        head -c 400 /tmp/k2-smoke.out >&2; echo "" >&2
        exit 1
    fi
    # `--version` exits 0 and prints "k2 <version>" (version_flag_output).
    # Any other exit (a Rust panic's 101, SIGSEGV's 139, 1) or another
    # version is a bundle that does not work, not one that launched.
    if [ "$SMOKE_RC" -ne 0 ] || ! grep -qwF -- "$VERSION" /tmp/k2-smoke.out; then
        echo "  FATAL: the signed app's \`k2 --version\` exited rc=$SMOKE_RC; it must exit 0 and print ${VERSION}." >&2
        echo "  NOT releasing. smoke output:" >&2
        head -c 400 /tmp/k2-smoke.out >&2; echo "" >&2
        exit 1
    fi
    echo "  ✓ App exec exited 0 and printed ${VERSION} — launchable past AMFI."
fi

# ── Step 3.6: Start what can run during the notarization waits (0.46.13) ──
k2dry_step 3.6 "Standalone daemon build (background)"
_rt_step 3.6 "Standalone daemon build (starts in the background)"
# Steps 4–7.5 are mostly waiting on Apple (three notarizations, 3–5 min
# each) with the CPU idle, so:
#  - Step 8.5's standalone daemon (packed from the app's nested k2-daemon
#    with the signed k2-ptyd and k2-export injected into __K2EMBED via
#    k2-embed-pack, or the legacy cargo fallback under
#    K2_STANDALONE_EMBED_MODE=cargo) runs in the background from here, from
#    copies of those signed files. Step 8.5 waits for it and checks the copies
#    are byte for byte the ones in the shipped (stapled) app. Polled after
#    Steps 4 and 7, so a failed pack stops the release early.
#    K2_STANDALONE_DAEMON_EARLY=0 runs it at Step 8.5 in the foreground.
#  - k2-node's own notarization (Step 8.55) is submitted at Step 4 beside
#    the app's (below) and collected at Step 8.55.
# Nothing here signs or publishes anything; the order of every signing,
# notarizing and approval step is unchanged.
STANDALONE_STAGE="$PROJECT_DIR/target/release/standalone-daemon"
if [ "${K2_STANDALONE_DAEMON_EARLY:-1}" = "1" ]; then
    echo ""
    echo "Step 3.6: Standalone daemon build in the background..."
    k2_standalone_macos_daemon_start "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$STANDALONE_STAGE" "$PROJECT_DIR" || exit 1
fi

# ── Step 3.9: Collect the pre-flight gate jobs (sent before the approval) ──
k2dry_step 3.9 "Pre-flight gates collected (before anything goes to Apple)"
_rt_step 3.9 "Pre-flight gates collected"
# The latest safe point to wait for the gates (0.47.5): everything before
# here stays on this Mac or on our own nodes and is undone by a failed run.
# The version bump (Step 1) is restored by the EXIT trap; the compute builds
# (1.6c) are cancelled; the Mac build (2), Developer ID signing (3: a local
# signature plus a timestamp; nothing is submitted), the launch check (3.5) and the standalone
# daemon build (3.6) leave only files in target/. The Windows build (1.6c)
# signs nothing while the gates run (K2_WIN_SIGN_HOLD). Step 4 is the
# first step that leaves a mark outside: Apple's notary service logs each
# submission against our team; after it come the tag, the release and the
# update signatures. The standalone daemon build (3.6) runs on while we wait.
# K2_RELEASE_GATES=local (or compute unreachable): the gates ran at 0.5/0.6.
echo ""
echo "Step 3.9: Pre-flight gates (the K2 Compute jobs sent at Step 0.5)..."
if [ "$K2_GATES_WHERE" = compute ]; then
    k2_gates_bg_collect
else
    echo "  ran here at Steps 0.5 and 0.6."
fi
# The gates passed: the Intel app's background collect may now sign and
# notarize, as Step 4 does for the Apple silicon app.
k2_intel_collect_bg_go

# ── Step 4: Notarize app via ZIP ──
k2dry_step 4 "Notarize + staple the app (k2-node submitted)"
_rt_step 4 "Notarize + staple the app (k2-node submitted)"
echo ""
echo "Step 4: Notarizing app..."
# k2-node (Step 8.55's standalone asset) goes in first, without waiting: it
# is the binary Step 3 signed inside K2.app, checked the way Step 8.55
# checks it, from a copy Step 8.55 compares byte for byte before it uses
# the result. K2_SKIP_NODE_NOTARIZE=1 skips it, as before.
NODE_MAC_ASSET="k2-node-macos-aarch64"
NODE_NOTARY_ID=""
NODE_NOTARY_COPY="$PROJECT_DIR/target/release/node-notary/$NODE_MAC_ASSET"
_rt_start 4:node-submit "Submit k2-node for notarization (collected at 8.55)"
if [ "${K2_SKIP_NODE_NOTARIZE:-0}" != "1" ]; then
    rm -rf "$(dirname "$NODE_NOTARY_COPY")"
    mkdir -p "$(dirname "$NODE_NOTARY_COPY")"
    cp "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-node" "$NODE_NOTARY_COPY"
    chmod 0755 "$NODE_NOTARY_COPY"
    codesign --verify --strict \
        -R '=anchor apple generic and certificate leaf[subject.OU] = "36B8R93HXV"' \
        "$NODE_NOTARY_COPY" \
        || { echo "  FATAL: k2-node in K2.app is not signed with K2's Developer ID" >&2; exit 1; }
    bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --check "$NODE_NOTARY_COPY" macos aarch64 "$VERSION" >/dev/null
    NODE_ZIP="/tmp/k2-node-macos-aarch64_${VERSION}.zip"
    rm -f "$NODE_ZIP"
    ditto -c -k "$NODE_NOTARY_COPY" "$NODE_ZIP"
    NODE_NOTARY_ID="$(k2_notary_submit_nowait "$NODE_ZIP")" || exit 1
    rm -f "$NODE_ZIP"
    echo "  k2-node submitted for notarization (${NODE_NOTARY_ID}); collected at Step 8.55."
fi
_rt_end 4:node-submit
cd target/release/bundle/macos
k2rn_check_app "$K2RN_APP" || exit 1
ditto -c -k --keepParent "$K2RN_APP" "/tmp/${K2RN_NOTARY_ZIP}"
NOTARY_AUTH=()
while IFS= read -r arg; do NOTARY_AUTH+=("$arg"); done < <(notary_auth_args)
# Rank #7: overlap Web SPA vite:build:web with Step 4/7 Apple notary waits
# (Step 2 is done; joined strictly before Step 7.2 Intel tauri build starts).
k2_web_prebuild_start
_rt_start 4:app-notarize "Apple notarization of the app (submit + wait)"
xcrun notarytool submit "/tmp/${K2RN_NOTARY_ZIP}" \
    "${NOTARY_AUTH[@]}" --wait
_rt_end 4:app-notarize
_rt_start 4:app-staple "Staple the app"
staple_with_retry "$K2RN_APP"
_rt_end 4:app-staple
echo "  App notarized and stapled."
# k2-ptyd (P2): the notarized app still ships the signed nested PTY host.
k2_daemon_helper_verify_shipped_ptyd "$K2RN_APP"
# The export worker (vs-live §3.1): signed and nested the same way.
k2_daemon_helper_verify_shipped_export "$K2RN_APP"
# The .pptx slide renderer: signed and nested the same way.
k2_daemon_helper_verify_shipped_deckrender "$K2RN_APP"
# The 3D stills renderer: signed and nested the same way.
k2_daemon_helper_verify_shipped_scenerender "$K2RN_APP"
# K2 Screen (remote desktop): signed, nested and notarized with the app.
k2_screen_helper_verify_shipped "$K2RN_APP"
# The k5 command's program: signed and notarized with the app.
k2_k5_cli_verify_shipped "$K2RN_APP" || exit 1
# The background standalone daemon build (Step 3.6): stop now if it failed.
k2_standalone_macos_daemon_poll "$STANDALONE_STAGE" || exit 1
# Record the verified notarized app manifest so K2_RELEASE_RESUME=5|6|7 can
# reuse it if a later check script fails and only scripts change.
k2_resume_write_record "$K2_BUILD_RECORD" "$PROJECT_DIR" "$VERSION" "$K2RN_BRAND_ID" \
    "target/release/bundle/macos/${K2RN_APP}" "${K2_SIGN_BASE:-$(git rev-parse HEAD)}" || exit 1
else
    cd "$PROJECT_DIR"
    if ! k2dry_on; then
        codesign --verify --deep --strict "target/release/bundle/macos/${K2RN_APP}" \
            || { echo "FATAL: K2_RELEASE_RESUME=${RESUME_STEP}: ${K2RN_APP} failed codesign --verify" >&2; exit 1; }
    fi
    k2_release_resume_bump_once || exit 1
    _rt_skip 0.5 0.6 1 1.5 2 3 3.5 3.6 3.9 4
    k2dry_step 1.6c "Linux (K2 Compute) + Windows (AX41) builds (submit, resumed)"
    _rt_step 1.6c "Linux (K2 Compute) + Windows (AX41) builds (submit)"
    k2_shadow_start
    # Reuses the first run's finished Windows build when it is this tree's
    # (.built-<v>.meta, k2_windows_bg_start); else builds it once.
    k2_windows_bg_start
    # The opted-in Intel compute leg (K2_INTEL_MAC_BUILD=compute) is sent
    # again too: Step 7.2 would otherwise build Intel here without a word.
    k2_intel_compute_start || exit 1
    # Its background collect; the gates passed in the first run, and this
    # run's approval (Step 1.55) is in force: it may sign and notarize.
    k2_intel_collect_bg_start "$SIGNING_IDENTITY" "$ENTITLEMENTS" "$DAEMON_ENTITLEMENTS" "${NOTARY_AUTH[@]}" || exit 1
    k2_intel_collect_bg_go
fi

if [ "${RESUME_STEP:-0}" -le 5 ]; then
# ── Step 5: Create update bundle (tar.gz) from notarized app ──
k2dry_step 5 "Update bundle (tar.gz)"
_rt_step 5 "Update bundle (tar.gz)"
echo ""
echo "Step 5: Creating update bundle..."
cd "$PROJECT_DIR"
# The brand mark gate (0.47.3; scripts/lib/brand-mark-gate.sh): every program
# in the app carries this release's brand mark (or none) before the tarball
# is packaged. Fails the release, never warns.
# shellcheck source=scripts/lib/brand-mark-gate.sh
source "$PROJECT_DIR/scripts/lib/brand-mark-gate.sh"
K2BM_BRAND="$(k2bm_release_brand "$VERSION")" || exit 1
if [ -n "$K2BM_BRAND" ]; then
    k2bm_check_app "$K2BM_BRAND" "${K2RN_APP}" "target/release/bundle/macos/${K2RN_APP}" \
        || { echo "FATAL: ${K2RN_APP} holds a program of another brand (above): the update bundle is NOT SIGNED" >&2; exit 1; }
fi
COPYFILE_DISABLE=1 tar -czf "target/release/bundle/macos/${K2RN_APP_TARBALL}" \
    -C "target/release/bundle/macos" "$K2RN_APP"
# k2-ptyd (P59): the desktop update installs this bundle; it must carry the
# PTY host, or agents would stop surviving after the update.
k2_daemon_helper_verify_tarball_ptyd "target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_daemon_helper_verify_tarball_export "target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_daemon_helper_verify_tarball_deckrender "target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_daemon_helper_verify_tarball_scenerender "target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_screen_helper_verify_tarball "target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_k5_cli_verify_tarball "target/release/bundle/macos/${K2RN_APP_TARBALL}" || exit 1

# S1 (sign last): U1/U2 minisign signatures are deferred to the single final
# signing stage after VM smoke, Linux Compute, and k2_brand_mark_gate so a
# failure in Steps 6-9a never burns <VERSION> in _k2sign.
echo "  Update bundle created and verified (U1 + U2 signatures deferred to final signing stage)."
k2_resume_record_artifact "$K2_BUILD_RECORD" tarball_sha256 "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP_TARBALL}"
k2_release_pin_sha256 arm_tarball "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP_TARBALL}" || exit 1
else
    _rt_skip 5
fi

if [ "${RESUME_STEP:-0}" -le 6 ]; then
# ── Step 6: Create DMG from notarized app ──
k2dry_step 6 "DMG"
_rt_step 6 "DMG"
echo ""
echo "Step 6: Creating DMG..."
rm -f "target/release/bundle/dmg/${K2RN_DMG}"
# Stage the notarized app NEXT TO an /Applications symlink so the mounted
# DMG shows the standard "drag K2 → Applications" drop target. A bare
# `-srcfolder K2.app` packs only the app, so users see no Applications
# folder to drag into (the symlink tauri's own DMG ships gets dropped when
# we recreate the DMG here from the stapled app). `ditto` preserves the
# app's signature + stapled notarization ticket.
DMG_STAGE="$(mktemp -d)"
ditto "target/release/bundle/macos/${K2RN_APP}" "$DMG_STAGE/${K2RN_APP}"
# Styled DMG (background art + icon layout from tauri.conf.json) via
# Tauri's vendored create-dmg script in scripts/lib/dmg/bundle_dmg.sh (Step 2
# builds `--bundles app` only, skipping the throwaway unsigned DMG). Plain
# hdiutil ships a bare white window — the styling lives in the volume's
# .DS_Store, which only this script writes. Values mirror tauri.conf.json
# bundle.macOS.dmg (window 660x400, app 180,170, drop-link 480,170).
# Fallback: bare hdiutil + symlink (script missing / headless session where
# the Finder AppleScript pass can't run).
BUNDLE_DMG="${K2_BUNDLE_DMG:-$PROJECT_DIR/scripts/lib/dmg/bundle_dmg.sh}"
DMG_OUT="target/release/bundle/dmg/${K2RN_DMG}"
mkdir -p "$(dirname "$DMG_OUT")"
# The brand's background (release-mac.sh k2_dmg_background): brand k2's is
# src-tauri/icons/dmg-background.png, as always; K5's carries no words.
DMG_BG="$(k2_dmg_background)" || exit 1
if [ -x "$BUNDLE_DMG" ] && bash "$BUNDLE_DMG" \
    --volname "$K2RN_PRODUCT" \
    --background "$DMG_BG" \
    --window-size 660 400 \
    --icon-size 100 \
    --icon "$K2RN_APP" 180 170 \
    --app-drop-link 480 170 \
    --hide-extension "$K2RN_APP" \
    "$DMG_OUT" "$DMG_STAGE"; then
    echo "  Styled DMG created (background + layout)."
    k2_dmg_styled "$DMG_OUT"
else
    k2_dmg_plain "$DMG_OUT"
    ln -s /Applications "$DMG_STAGE/Applications"
    hdiutil create -volname "$K2RN_PRODUCT" \
        -srcfolder "$DMG_STAGE" \
        -ov -format UDZO \
        "$DMG_OUT"
fi
rm -rf "$DMG_STAGE"
codesign --force --timestamp \
    --sign "$SIGNING_IDENTITY" \
    "target/release/bundle/dmg/${K2RN_DMG}"
k2_resume_record_artifact "$K2_BUILD_RECORD" dmg_sha256 "$PROJECT_DIR/target/release/bundle/dmg/${K2RN_DMG}"
else
    _rt_skip 6
fi
# The Apple silicon disk image is made: the Intel app's background collect
# may make its own now (both mount a volume of the product's name while
# bundle_dmg.sh styles it, so never at once).
k2_intel_collect_bg_mark arm-dmg-done

# ── Step 7: Notarize DMG ──
k2dry_step 7 "Notarize + staple the DMG"
_rt_step 7 "Notarize + staple the DMG"
echo ""
echo "Step 7: Notarizing DMG..."
DMG_ARM_NOTARY_ID=""
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    # Rank #6: submit ARM DMG no-wait so its Apple notary wait overlaps Step 7.2
    # (Intel leg); wait + staple right after Step 7.2 and before Step 7.5 VM smoke.
    _rt_start 7:dmg-submit "Submit ARM DMG for notarization (collected before VM smoke)"
    DMG_ARM_NOTARY_ID="$(k2_notary_submit_nowait "target/release/bundle/dmg/${K2RN_DMG}")" || exit 1
    _rt_end 7:dmg-submit
    echo "  ARM DMG submitted for notarization (${DMG_ARM_NOTARY_ID}); waiting + stapling before Step 7.5 VM smoke."
else
_rt_start 7:dmg-notarize "Apple notarization of the DMG (submit + wait)"
xcrun notarytool submit "target/release/bundle/dmg/${K2RN_DMG}" \
    "${NOTARY_AUTH[@]}" --wait
_rt_end 7:dmg-notarize
_rt_start 7:dmg-staple "Staple the DMG"
staple_with_retry "target/release/bundle/dmg/${K2RN_DMG}"
_rt_end 7:dmg-staple
k2_release_pin_sha256 arm_dmg "$PROJECT_DIR/target/release/bundle/dmg/${K2RN_DMG}" || exit 1
echo "  DMG notarized and stapled."
fi
k2_standalone_poll_started || exit 1
# Rank #7: join background Web SPA pre-build strictly BEFORE Step 7.2 Intel
# tauri build starts (so neither mutates brand.generated.ts concurrently).
k2_web_prebuild_wait

# ── Step 7.2: the Intel Mac's app (0.47.0) ──
# Rosson 12-03: a separate x86_64 app beside the Apple silicon one, never a
# universal app; its own DMG, update bundle, feed entries (darwin-x86_64,
# macos-x86_64), daemon and k2-node; signed and notarized here with the same
# Developer ID. Cross-built on this Mac (K2_MAC_TARGET; the default,
# K2_INTEL_MAC_BUILD=local), or with K2_INTEL_MAC_BUILD=compute built unsigned
# on the pinned node K2_INTEL_MAC_NODE (--exclusive) and checked before it is
# unpacked (scripts/lib/release-intel-compute.sh); every program in it
# checked thin x86_64; launch-checked under Rosetta when this Mac has it.
# Brand k2 has no Intel app (K2RN_MAC_X64=0): nothing here runs.
NODE_X64_NOTARY_ID=""
NODE_X64_NOTARY_COPY=""
DMG_X64_NOTARY_ID=""
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
k2dry_step 7.2 "The Intel Mac's app (x86_64): build, sign, notarize, update bundle, DMG, daemon"
_rt_step 7.2 "The Intel Mac's app (x86_64)"
echo ""
echo "Step 7.2: The Intel Mac's app (${K2RN_DMG_X64})..."
# The Apple silicon standalone daemon's background build (Step 3.6) holds
# cargo's lock on target/: let it finish first, then preserve its RC across
# Step 7.2's own Intel standalone daemon build so Step 8.5 still collects it.
if [ -n "$K2_STANDALONE_PID" ]; then
    echo "  waiting for the standalone daemon's build (Step 3.6) to free the build folder..."
    k2_standalone_macos_daemon_wait "$STANDALONE_STAGE" \
        || { echo "FATAL: the standalone daemon's background build failed (above)" >&2; exit 1; }
fi
_k2_arm_standalone_rc="$K2_STANDALONE_RC"
K2_STANDALONE_RC=""
k2_intel_app_step "$SIGNING_IDENTITY" "$ENTITLEMENTS" "$DAEMON_ENTITLEMENTS" "$PROJECT_DIR/target/release/daemon-dist" "${NOTARY_AUTH[@]}" || exit 1
K2_STANDALONE_RC="$_k2_arm_standalone_rc"
unset _k2_arm_standalone_rc
fi
if [ -n "${DMG_ARM_NOTARY_ID:-}" ]; then
    _rt_start 7:dmg-wait "Collect ARM DMG notarization + staple"
    k2_notary_wait_accepted "$DMG_ARM_NOTARY_ID" "ARM DMG" || exit 1
    _arm_dmg_path="target/release/bundle/dmg/${K2RN_DMG}"
    staple_with_retry "$_arm_dmg_path"
    _rt_end 7:dmg-wait
    k2_release_pin_sha256 arm_dmg "$PROJECT_DIR/$_arm_dmg_path" || exit 1
    echo "  ARM DMG notarized and stapled."
fi
else
    # A resumed run: the first run ran gates, bumped, built, signed and notarized.
    _rt_skip 0.5 0.6 1 1.5 1.6c 2 3 3.5 3.6 3.9 4 5 6 7 7.2
    # ...and its exit put the bump back: bring it back once, before Steps
    # 7.5-9a build, send or check anything at this version (7.9c's Linux
    # jobs, 8.5's daemon, 8.6's web client, 9a's gate, 8.9's commit).
    k2_release_resume_bump_once || exit 1
fi # SKIP_BUILD

# ── Step 7.5: Clean-VM new-user pairing smoke (0.40.33/34 regression class) ──
k2dry_step 7.5 "Clean-VM new-user pairing smoke"
_rt_step 7.5 "Clean-VM new-user pairing smoke"
# Fresh Sequoia guest, empty ~/.k2*, install this DMG, start bundled daemon,
# assert ~/.k2so → ~/.k2 symlink + /boot-status via the thin-client path.
# Hard gate before latest.json / GitHub publish. Escape: K2_SKIP_VM_PAIRING_SMOKE=1
# (loud; do not skip on the machine that cuts real releases).
if [ "$SKIP_SMOKE" = 0 ]; then
echo ""
echo "Step 7.5: Clean-VM new-user pairing smoke..."
# The VM takes up to 8 GB, and under K2_STANDALONE_EMBED_MODE=cargo the
# fallback rebuild can also take up to 8 GB on a 16 GB Mac (default macho
# mode finishes in seconds). Let any still-running background standalone
# daemon job finish first rather than compete with the VM smoke's timeouts.
# K2_STANDALONE_OVERLAP_VM=1 runs them together.
if [ "${K2_STANDALONE_OVERLAP_VM:-0}" != "1" ] && [ -n "$K2_STANDALONE_PID" ]; then
    echo "  letting the background standalone daemon build finish before the VM starts..."
    _rt_start 7.5:standalone-wait "Wait for the background standalone daemon build"
    k2_standalone_macos_daemon_wait "$STANDALONE_STAGE" || exit 1
    _rt_end 7.5:standalone-wait
fi
K2_VM_SMOKE_CMD=("$PROJECT_DIR/scripts/vm-newuser-pair-smoke.sh" \
  "$PROJECT_DIR/target/release/bundle/dmg/${K2RN_DMG}" \
  "$VERSION")
# In the background unless Step 8.5 may still build the standalone daemon
# with cargo here (a resumed run under K2_STANDALONE_EMBED_MODE=cargo): that
# build and the VM would share this Mac's memory; or Step 8.55 would submit
# a k2-node notarization of its own before the smoke is joined (a resumed
# run: Steps 4 and 7.2 didn't submit them).
if [ "${K2_RELEASE_VM_SMOKE_BG:-1}" != 0 ] \
    && { [ -n "$K2_STANDALONE_PID" ] || [ -n "$K2_STANDALONE_RC" ] || [ "${K2_STANDALONE_EMBED_MODE:-macho}" != cargo ]; } \
    && { [ "${K2_SKIP_NODE_NOTARIZE:-0}" = 1 ] || { [ -n "${NODE_NOTARY_ID:-}" ] && { [ "${K2RN_MAC_X64:-0}" != 1 ] || [ -n "${NODE_X64_NOTARY_ID:-}" ]; }; }; }; then
    k2_vm_smoke_bg_start "${K2_VM_SMOKE_CMD[@]}"
else
_rt_start 7.5:vm-smoke "VM pairing smoke"
"${K2_VM_SMOKE_CMD[@]}"
_rt_end 7.5:vm-smoke
fi
else
    _rt_mark skipped
fi # SKIP_SMOKE

# ── Step 7.9c: Collect the shadow compute builds ──
k2dry_step 7.9c "K2 Compute Linux builds: wait, fetch, verify"
_rt_step 7.9c "K2 Compute Linux builds: wait, fetch, verify"
k2_shadow_collect

# Rank #6: collect Intel DMG notarization submitted no-wait in Step 7.2
# (overlapped with Intel standalone daemon finish, Step 7.5 VM smoke, and Step 7.9c).
if [ -n "${DMG_X64_NOTARY_ID:-}" ]; then
    _rt_start 7.2:dmg-wait "Collect Intel DMG notarization + staple"
    k2_notary_wait_accepted "$DMG_X64_NOTARY_ID" "Intel DMG" || exit 1
    staple_with_retry "$(k2_intel_out)/bundle/dmg/${K2RN_DMG_X64}"
    _rt_end 7.2:dmg-wait
    k2_release_pin_sha256 x64_dmg "$PROJECT_DIR/$(k2_intel_out)/bundle/dmg/${K2RN_DMG_X64}" || exit 1
    echo "  Intel DMG notarized and stapled."
fi

# ── Step 8.5: Collect standalone macOS daemon + stage Compute Linux files (unsigned) ──
# S1 (sign last): collect every unsigned artifact and run all verification
# gates (standalone daemon, k2-node notary, source archives, release notes,
# and k2_brand_mark_gate) BEFORE a single _k2sign U1/U2 call runs.
k2dry_step 8.5 "Standalone macOS daemon (+ compute stage)"
_rt_step 8.5 "Standalone macOS daemon (+ compute stage)"
echo ""
echo "Step 8.5: Collecting standalone macOS daemon (+ compute stage)..."

DIST_DIR="$PROJECT_DIR/target/release/daemon-dist"
mkdir -p "$DIST_DIR"

# The native standalone daemon: packs the signed k2-ptyd and k2-export from
# K2.app into a copy of the app's nested k2-daemon via Mach-O __K2EMBED
# injection (k2-embed-pack, avoiding a second full compile and fat-LTO link;
# K2_STANDALONE_EMBED_MODE=cargo keeps the legacy Pass-2 cargo rebuild
# fallback). Standalone installs and daemon self-update fetch only
# `k2-daemon`; the app's own nested daemon is already signed and is NOT
# changed. Since 0.46.13 this runs in the background from Step 3.6 during
# the notarization waits; here it is collected and checked byte for byte
# against the shipped app. A resumed run (K2_RELEASE_RESUME, no Step 3.6)
# or K2_STANDALONE_DAEMON_EARLY=0 runs it here in the foreground.
MAC_ASSET="k2-daemon-macos-aarch64"
_rt_start 8.5:standalone-daemon "Standalone daemon: collect the background build (or build it here)"
if [ -n "$K2_STANDALONE_PID" ] || [ -n "$K2_STANDALONE_RC" ]; then
k2_standalone_macos_daemon_finish "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$STANDALONE_STAGE" "$DIST_DIR/$MAC_ASSET" || exit 1
MAC_SHA256=$(shasum -a 256 "$DIST_DIR/$MAC_ASSET" | awk '{print $1}')
k2_release_pin_sha256 arm_daemon "$DIST_DIR/$MAC_ASSET" "$MAC_SHA256" || exit 1
elif [ "${SKIP_BUILD:-0}" = 1 ] && [ -s "$DIST_DIR/$MAC_ASSET" ] && k2_release_pin_has arm_daemon; then
echo "  Reusing already-built $MAC_ASSET from earlier run (checked against pinned sha256 before signing)."
MAC_SHA256=$(shasum -a 256 "$DIST_DIR/$MAC_ASSET" | awk '{print $1}')
else
k2_build_standalone_macos_daemon "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$DIST_DIR/$MAC_ASSET" "$PROJECT_DIR"
MAC_SHA256=$(shasum -a 256 "$DIST_DIR/$MAC_ASSET" | awk '{print $1}')
k2_release_pin_sha256 arm_daemon "$DIST_DIR/$MAC_ASSET" "$MAC_SHA256" || exit 1
fi
_rt_end 8.5:standalone-daemon

# Compute mode: the verified x86/aarch64 files (Step 7.9c) join the release here.
k2_compute_stage

MAC_X64_ASSET="k2-daemon-macos-x86_64"
MAC_X64_SHA256=""
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    [ -s "$DIST_DIR/$MAC_X64_ASSET" ] || { echo "FATAL: $DIST_DIR/$MAC_X64_ASSET missing (Step 7.2 builds it)" >&2; exit 1; }
    MAC_X64_SHA256=$(shasum -a 256 "$DIST_DIR/$MAC_X64_ASSET" | awk '{print $1}')
fi

# ── Step 8.55: Standalone k2-node for macOS (prd-k2-node-admin-v1 §8.2) ──
k2dry_step 8.55 "Standalone macOS k2-node (notarization collected)"
_rt_step 8.55 "Standalone macOS k2-node (notarization collected)"
echo ""
echo "Step 8.55: Standalone macOS k2-node asset..."
NODE_MAC_ASSET="k2-node-macos-aarch64"
NODE_MAC_SRC="$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-node"
[ -f "$NODE_MAC_SRC" ] || { echo "  FATAL: $NODE_MAC_SRC missing (Step 2.5 bundles it)" >&2; exit 1; }
cp "$NODE_MAC_SRC" "$DIST_DIR/$NODE_MAC_ASSET"
chmod 0755 "$DIST_DIR/$NODE_MAC_ASSET"
codesign --verify --strict \
    -R '=anchor apple generic and certificate leaf[subject.OU] = "36B8R93HXV"' \
    "$DIST_DIR/$NODE_MAC_ASSET" \
    || { echo "  FATAL: $NODE_MAC_ASSET is not signed with K2's Developer ID" >&2; exit 1; }
bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --check "$DIST_DIR/$NODE_MAC_ASSET" macos aarch64 "$VERSION" >/dev/null
_rt_start 8.55:node-notarize "Apple notarization of k2-node (wait for the Step 4 submission, or submit + wait)"
if [ "${K2_SKIP_NODE_NOTARIZE:-0}" = "1" ]; then
    echo "  WARNING: K2_SKIP_NODE_NOTARIZE=1 — standalone k2-node not submitted on its own (the app's ticket covers it)." >&2
elif [ -n "${NODE_NOTARY_ID:-}" ]; then
    cmp -s "$NODE_NOTARY_COPY" "$DIST_DIR/$NODE_MAC_ASSET" \
        || { echo "  FATAL: the k2-node submitted at Step 4 is not the k2-node staged here" >&2; exit 1; }
    k2_notary_wait_accepted "$NODE_NOTARY_ID" "k2-node" || exit 1
    echo "  k2-node notarized (bare Mach-O: no staple; ticket is online)."
else
    NODE_ZIP="/tmp/k2-node-macos-aarch64_${VERSION}.zip"
    rm -f "$NODE_ZIP"
    ditto -c -k "$DIST_DIR/$NODE_MAC_ASSET" "$NODE_ZIP"
    NODE_NOTARY_AUTH=()
    while IFS= read -r arg; do NODE_NOTARY_AUTH+=("$arg"); done < <(notary_auth_args)
    xcrun notarytool submit "$NODE_ZIP" "${NODE_NOTARY_AUTH[@]}" --wait
    rm -f "$NODE_ZIP"
    echo "  k2-node notarized (bare Mach-O: no staple; ticket is online)."
fi
_rt_end 8.55:node-notarize
( cd "$DIST_DIR" && shasum -a 256 "$NODE_MAC_ASSET" > "$NODE_MAC_ASSET.sha256" )
echo "  $NODE_MAC_ASSET staged (+ .sha256); minisign .sig comes at Step 10.5."
NODE_MAC_X64_ASSET="k2-node-macos-x86_64"
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    cp "$PROJECT_DIR/$(k2_intel_app)/Contents/MacOS/k2-node" "$DIST_DIR/$NODE_MAC_X64_ASSET"
    chmod 0755 "$DIST_DIR/$NODE_MAC_X64_ASSET"
    codesign --verify --strict \
        -R '=anchor apple generic and certificate leaf[subject.OU] = "36B8R93HXV"' \
        "$DIST_DIR/$NODE_MAC_X64_ASSET" \
        || { echo "  FATAL: $NODE_MAC_X64_ASSET is not signed with K2's Developer ID" >&2; exit 1; }
    bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --check "$DIST_DIR/$NODE_MAC_X64_ASSET" macos x86_64 "$VERSION" >/dev/null
    if [ "${K2_SKIP_NODE_NOTARIZE:-0}" = "1" ]; then
        echo "  WARNING: K2_SKIP_NODE_NOTARIZE=1 — standalone $NODE_MAC_X64_ASSET not submitted on its own." >&2
    elif [ -n "${NODE_X64_NOTARY_ID:-}" ]; then
        # Submitted in Step 7.2 (R3c): verify exact bytes match before accepting the result.
        cmp -s "$NODE_X64_NOTARY_COPY" "$DIST_DIR/$NODE_MAC_X64_ASSET" \
            || { echo "  FATAL: the $NODE_MAC_X64_ASSET submitted in Step 7.2 is not the one staged here" >&2; exit 1; }
        k2_notary_wait_accepted "$NODE_X64_NOTARY_ID" "k2-node (x86_64)" || exit 1
    else
        NODE_X64_ZIP="/tmp/k2-node-macos-x86_64_${VERSION}.zip"
        rm -f "$NODE_X64_ZIP"
        ditto -c -k "$DIST_DIR/$NODE_MAC_X64_ASSET" "$NODE_X64_ZIP"
        NODE_NOTARY_AUTH=()
        while IFS= read -r arg; do NODE_NOTARY_AUTH+=("$arg"); done < <(notary_auth_args)
        xcrun notarytool submit "$NODE_X64_ZIP" "${NODE_NOTARY_AUTH[@]}" --wait
        rm -f "$NODE_X64_ZIP"
    fi
    ( cd "$DIST_DIR" && shasum -a 256 "$NODE_MAC_X64_ASSET" > "$NODE_MAC_X64_ASSET.sha256" )
    echo "  $NODE_MAC_X64_ASSET staged (+ .sha256), notarized; minisign .sig comes at Step 10.5."
fi
# Step 7.5's VM smoke (run in the background since then): before Step 8.6
# uploads anything.
k2_vm_smoke_bg_join

# ── Step 8.6: Publish hosted-web SPA to Cloudflare R2 ──
k2dry_step 8.6 "Web SPA bundle to R2 (--dry-run)"
_rt_step 8.6 "Web SPA bundle to R2"
echo ""
if k2rl_skip_web; then
    echo "Step 8.6: skipped (K2_SKIP_WEB_PUBLISH=1): R2 is left as it is."
elif k2rh_on; then
    # Held (K2_RELEASE_HOLD=1): built and kept, not uploaded; promote uploads it
    # (a maintenance release's app/<version>/ only, as below).
    k2rh_web_hold
else
WEB_PUBLISH_ARGS=("$VERSION" --skip-if-no-creds)
if k2rl_web_app_only; then
    # A maintenance release: its own immutable app/<version>/, which its
    # servers' web portals load by name; the loader and app/current.json
    # stay the newest line's (0.46.21 uploaded nothing and its portals broke).
    echo "Step 8.6: Publishing web SPA bundle to R2 (app/${VERSION}/ only: a maintenance release on line ${K2_RELEASE_LINE_OF} leaves the loader and app/current.json to line ${K2_RELEASE_MAIN_LINE})..."
    WEB_PUBLISH_ARGS+=(--app-only)
    WEB_PUBLISH_WHAT="app/${VERSION}/ only"
else
    echo "Step 8.6: Publishing web SPA bundle to R2 (app/${VERSION}/)..."
    if [ "${K2_WEB_BUNDLE_PRUNE:-0}" = "1" ]; then
        WEB_PUBLISH_ARGS+=(--prune)
    fi
    WEB_PUBLISH_WHAT="app/${VERSION}/, the loader and app/current.json"
fi
if k2dry_on; then
    k2dry_would "bash scripts/publish-web-bundles.sh ${WEB_PUBLISH_ARGS[*]} (uploads ${WEB_PUBLISH_WHAT} to R2); its --dry-run below lists them"
    WEB_PUBLISH_ARGS+=(--dry-run)
fi
set +e
"$PROJECT_DIR/scripts/publish-web-bundles.sh" "${WEB_PUBLISH_ARGS[@]}"
WEB_PUBLISH_RC=$?
set -e
if [ "$WEB_PUBLISH_RC" -eq 0 ]; then
    echo "  Web-bundle publish step finished (see messages above)."
else
    if [ "${K2_REQUIRE_WEB_PUBLISH:-0}" = "1" ]; then
        echo "  FATAL: web-bundle publish failed (rc=$WEB_PUBLISH_RC) and K2_REQUIRE_WEB_PUBLISH=1." >&2
        exit 1
    fi
    echo "  WARNING: web-bundle publish failed (rc=$WEB_PUBLISH_RC) — continuing desktop release." >&2
    echo "  WARNING: re-run: bash scripts/publish-web-bundles.sh ${VERSION}" >&2
    echo "  WARNING: set K2_REQUIRE_WEB_PUBLISH=1 to make this a hard gate." >&2
fi
fi

# ── Step 8.65: K5 web bundle (unsigned build; signed in Step 8 after brand-mark gate) ──
if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
k2dry_step 8.65 "K5 web bundle (build)"
_rt_step 8.65 "K5 web bundle (build)"
echo ""
echo "Step 8.65: Building K5 web bundle and manifest..."
# shellcheck source=scripts/lib/web-manifest.sh
source "$PROJECT_DIR/scripts/lib/web-manifest.sh"
K2WM_OUT="$PROJECT_DIR/out/web-bundles/k5"
_k2wm_reused=0
if [ -s "$K2WM_OUT/manifest.json" ] && [ -s "$K2WM_OUT/manifest.json.sig2" ]; then
    _k2wm_reused=1
fi
k2wm_build k5 "$VERSION" "$K2WM_OUT" || exit 1
if [ "$_k2wm_reused" = 0 ]; then
    k2_release_pin_sha256 web_manifest "$K2WM_OUT/manifest.json" || exit 1
fi
fi

# ── Step 9a (pre-sign): brand mark gate, source archives, release notes ──
# Every binary this release ships carries its brand's mark alone (0.47.3)
# BEFORE a single _k2sign U1/U2 signature is minted (S1: sign last).
k2dry_step 9a "Release gates (brand mark, source archives, notes)"
_rt_step 9a "Release gates (brand mark, source archives, notes)"
k2_brand_mark_gate() {
    local brand apps=() files=() f
    # shellcheck source=scripts/lib/brand-mark-gate.sh
    source "$PROJECT_DIR/scripts/lib/brand-mark-gate.sh"
    brand="$(k2bm_release_brand "$VERSION")" || return 1
    if [ -z "$brand" ]; then
        echo "  brand mark gate: $VERSION is K2 below $K2BM_FROM (marks predate it): not checked."
        return 0
    fi
    apps=("target/release/bundle/macos/${K2RN_APP}")
    files=("$DIST_DIR/${MAC_ASSET}" "$DIST_DIR/${NODE_MAC_ASSET}")
    if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
        apps+=("$(k2_intel_app)")
        files+=("$DIST_DIR/${MAC_X64_ASSET}" "$DIST_DIR/${NODE_MAC_X64_ASSET}")
    fi
    if [ "$K2_LINUX_BUILDS" = compute ] && [ -f "$DIST_DIR/.compute-staged" ]; then
        while IFS= read -r f; do
            case "$f" in
                k2-daemon-linux-x86_64|k2-daemon-linux-aarch64|k5-cli-linux-x86_64|k5-cli-linux-aarch64|\
                k2-node-linux-x86_64|k2-node-linux-aarch64|k2-root-helper-linux-x86_64|k2-root-helper-linux-aarch64|\
                k2-app-engine-linux-x86_64|k2-app-engine-linux-aarch64) files+=("$DIST_DIR/$f") ;;
            esac
        done < "$DIST_DIR/.compute-staged"
    fi
    echo "  brand mark gate: ${#apps[@]} app(s) and ${#files[@]} standalone binaries must all be $brand..."
    k2bm_release_gate "$brand" "${apps[@]}" -- "${files[@]}"
}
if ! k2_brand_mark_gate; then
    echo "FATAL: the brand mark gate refused this release (above): nothing was signed, tagged or uploaded." >&2
    exit 1
fi

# Source archives (pinned sha256) verified before any _k2sign call.
# shellcheck source=scripts/lib/release-source-archives.sh
source "$PROJECT_DIR/scripts/lib/release-source-archives.sh"
SOURCE_ARCHIVE_ASSETS=()
if k2dry_on; then
    k2dry_would "fetch $K2_LIBGIT2_TAG from $K2_LIBGIT2_REPO, check commit $K2_LIBGIT2_COMMIT, git archive it as $K2_LIBGIT2_ASSET (tar sha256 pinned) and attach it to $TAG"
    for _sa in "${K2_SOURCE_ARCHIVES[@]}"; do
        k2dry_would "download ${_sa%%|*} ($(cut -d'|' -f2 <<<"$_sa")), check its pinned sha256 and attach it to $TAG"
    done
else
    _sa_list="$(k2_fetch_source_archives "$DIST_DIR/source-archives")" \
        || { echo "ERROR: the source archives (above) did not download or did not match their pins" >&2; exit 1; }
    while IFS= read -r _sa; do
        SOURCE_ARCHIVE_ASSETS+=("$_sa")
        echo "  Asset: ${_sa%%#*} (source archive, sha256 checked)"
    done <<<"$_sa_list"
fi

if [ -n "$NOTES_FILE" ] && [ -f "$NOTES_FILE" ]; then
    NOTES_SRC="$NOTES_FILE"
else
    NOTES_SRC="$(mktemp -t k2-relnotes)"
    awk -v ver="$VERSION" '
        $0 ~ "^## " ver " " { inblock = 1; print; next }
        inblock && /^## / { exit }
        inblock { print }
    ' WHATS_NEW.md > "$NOTES_SRC"
    echo "  Using WHATS_NEW.md '## ${VERSION}' section as the release body."
fi
K2_APPLE_SILICON_LINE="This release is for Apple silicon Macs."
[ "${K2_SKIP_WINDOWS_NSIS:-0}" = 1 ] || K2_APPLE_SILICON_LINE="On Mac, this release is for Apple silicon only."
if [ "$K2RN_INTEL_DEFERRED" = 1 ] && ! grep -qxF "$K2_APPLE_SILICON_LINE" "$NOTES_SRC"; then
    _k2_notes="$(mktemp -t k2-relnotes-arm)"
    cat "$NOTES_SRC" > "$_k2_notes"
    printf '\n%s\n' "$K2_APPLE_SILICON_LINE" >> "$_k2_notes"
    NOTES_SRC="$_k2_notes"
    echo "  Release body: + \"${K2_APPLE_SILICON_LINE}\" (the Intel Mac app is deferred)."
fi
if k2dry_on; then
    cp "$NOTES_SRC" "$K2_RELEASE_DRY_RUN_DIR/release-notes.md"
    [ -s "$NOTES_SRC" ] || k2dry_fail "the release body would be empty ($NOTES_SRC): WHATS_NEW.md has no '## ${VERSION} — <title>' section"
fi

# ── Step 8: Generate latest.json (S1 final U1/U2 signing stage, right before Step 8.9) ──
# Every build, notarization, VM smoke, Linux Compute verification, standalone
# daemon, k2-node check, source archive, release note, and brand-mark gate has
# passed. Mint all pre-tag _k2sign U1/U2 signatures here in one stage so no
# earlier failure burns <VERSION> in _k2sign.
k2dry_step 8 "Final U1/U2 signing + latest.json + daemon-latest.json"
_rt_step 8 "Final U1/U2 signing + latest.json + daemon-latest.json"
echo ""
echo "Step 8: Signing verified release artifacts (U1 + U2) and generating manifests..."

# Verify EVERY checked artifact's SHA-256 on disk against its check-time pin
# right before the first k2u_sign call. Any change or missing pin stops the
# release unsigned (0 signatures created).
K2_SIGN_PIN_TARGETS=(
    arm_tarball "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP_TARBALL}"
    arm_daemon  "$DIST_DIR/${MAC_ASSET}"
    arm_dmg     "$PROJECT_DIR/target/release/bundle/dmg/${K2RN_DMG}"
)
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    if [ -n "${K2RN_APP_TARBALL_X64:-}" ]; then
        K2_SIGN_PIN_TARGETS+=(x64_tarball "$PROJECT_DIR/$(k2_intel_out)/bundle/macos/${K2RN_APP_TARBALL_X64}")
    fi
    K2_SIGN_PIN_TARGETS+=(
        x64_daemon "$DIST_DIR/${MAC_X64_ASSET}"
        x64_dmg    "$PROJECT_DIR/$(k2_intel_out)/bundle/dmg/${K2RN_DMG_X64}"
    )
fi
if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
    K2_SIGN_PIN_TARGETS+=(web_manifest "$K2WM_OUT/manifest.json")
fi
k2_release_verify_pinned_before_sign "${K2_SIGN_PIN_TARGETS[@]}" || exit 1
if [ "$K2_SIGNER" = k2sign ] && ! k2dry_on; then
    k2sa_ensure_session_ttl "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1
fi

# 1. ARM64 update bundle (U1 b64 + U2 raw).
if ! k2_release_sig_valid u1 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "target/release/bundle/macos/${K2RN_APP_TARBALL}.sig" "$K2RN_APP_TARBALL" "$VERSION"; then
k2u_sign u1 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$K2RN_APP_TARBALL" "$VERSION" \
    "target/release/bundle/macos/${K2RN_APP_TARBALL}.sig" b64
fi
if ! k2_release_sig_valid u2 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "target/release/bundle/macos/${K2RN_APP_TARBALL}.sig2" "$K2RN_APP_TARBALL" "$VERSION"; then
k2u_sign u2 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$K2RN_APP_TARBALL" "$VERSION" \
    "target/release/bundle/macos/${K2RN_APP_TARBALL}.sig2" raw
fi
if [ -f "${K2_BUILD_RECORD:-}" ]; then
    k2_resume_record_artifact "$K2_BUILD_RECORD" tarball_sig_sha256 "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP_TARBALL}.sig"
    k2_resume_record_artifact "$K2_BUILD_RECORD" tarball_sig2_sha256 "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP_TARBALL}.sig2"
fi

SIG_FILE="target/release/bundle/macos/${K2RN_APP_TARBALL}.sig"
[ -s "$SIG_FILE" ] || { echo "FATAL: $SIG_FILE missing or empty (Step 8 signs the bundle with U1)" >&2; exit 1; }
k2u_verify_u1 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$SIG_FILE" "$K2RN_APP_TARBALL" \
    || { echo "FATAL: the bundle's U1 signature does not verify; installs on 0.46.5 or older could not update" >&2; exit 1; }
SIG_CONTENT=$(cat "$SIG_FILE")

APP_SIG2_FILE="target/release/bundle/macos/${K2RN_APP_TARBALL}.sig2"
[ -f "$APP_SIG2_FILE" ] || { echo "FATAL: $APP_SIG2_FILE missing (Step 8 signs the bundle with U2)" >&2; exit 1; }
k2u_verify_u2 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$APP_SIG2_FILE" "$K2RN_APP_TARBALL" "$VERSION" \
    || { echo "FATAL: the bundle's U2 signature does not verify; no 0.46.6+ app could update" >&2; exit 1; }
U2_KEY_ID="$(k2u_slot_key_id u2)"
APP_SIG2_B64="$(k2u_b64 "$APP_SIG2_FILE")"

# 2. Intel update bundle (U1 b64 + U2 raw).
X64_PLATFORM=""
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    X64_DIR="$(k2_intel_out)/bundle/macos"
    if ! k2_release_sig_valid u1 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig" "$K2RN_APP_TARBALL_X64" "$VERSION"; then
        k2u_sign u1 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$K2RN_APP_TARBALL_X64" "$VERSION" \
            "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig" b64
    fi
    if ! k2_release_sig_valid u2 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig2" "$K2RN_APP_TARBALL_X64" "$VERSION"; then
        k2u_sign u2 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$K2RN_APP_TARBALL_X64" "$VERSION" \
            "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig2" raw
    fi
    X64_SIG_FILE="$X64_DIR/${K2RN_APP_TARBALL_X64}.sig"
    [ -s "$X64_SIG_FILE" ] || { echo "FATAL: $X64_SIG_FILE missing or empty (Step 8 signs the Intel bundle with U1)" >&2; exit 1; }
    k2u_verify_u1 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$X64_SIG_FILE" "$K2RN_APP_TARBALL_X64" \
        || { echo "FATAL: the Intel bundle's U1 signature does not verify" >&2; exit 1; }
    [ -f "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig2" ] || { echo "FATAL: $X64_DIR/${K2RN_APP_TARBALL_X64}.sig2 missing (Step 8 signs the Intel bundle with U2)" >&2; exit 1; }
    k2u_verify_u2 "$X64_DIR/${K2RN_APP_TARBALL_X64}" "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig2" "$K2RN_APP_TARBALL_X64" "$VERSION" \
        || { echo "FATAL: the Intel bundle's U2 signature does not verify; no Intel install could update" >&2; exit 1; }
    X64_PLATFORM=",
    \"darwin-x86_64\": {
      \"signature\": \"$(cat "$X64_SIG_FILE")\",
      \"url\": \"https://github.com/${RELEASE_REPO}/releases/download/${TAG}/${K2RN_APP_TARBALL_X64}\",
      \"k2_signatures\": { \"${U2_KEY_ID}\": \"$(k2u_b64 "$X64_DIR/${K2RN_APP_TARBALL_X64}.sig2")\" }
    }"
fi

PUB_DATE=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
LATEST_JSON="/tmp/${K2RN_APP_MANIFEST}"
if k2dry_on; then LATEST_JSON="$K2_RELEASE_DRY_RUN_DIR/${K2RN_APP_MANIFEST}"; fi
cat > "$LATEST_JSON" <<MANIFEST
{
  "version": "${VERSION}",
  "notes": "${K2RN_PRODUCT} ${TAG}",
  "pub_date": "${PUB_DATE}",
  "platforms": {
    "darwin-aarch64": {
      "signature": "${SIG_CONTENT}",
      "url": "https://github.com/${RELEASE_REPO}/releases/download/${TAG}/${K2RN_APP_TARBALL}",
      "k2_signatures": { "${U2_KEY_ID}": "${APP_SIG2_B64}" }
    }${X64_PLATFORM}
  }
}
MANIFEST
echo "  latest.json generated (darwin-aarch64$([ "${K2RN_MAC_X64:-0}" = 1 ] && echo ", darwin-x86_64"); windows-x86_64 added after NSIS if present)."

# 3. Standalone macOS daemons (ARM64 + Intel, U1 raw + U2 raw) + daemon-latest.json.
if ! k2_release_sig_valid u1 "$DIST_DIR/$MAC_ASSET" "$DIST_DIR/$MAC_ASSET.sig" "$MAC_ASSET" "$VERSION"; then
k2u_sign u1 "$DIST_DIR/$MAC_ASSET" "$MAC_ASSET" "$VERSION" "$DIST_DIR/$MAC_ASSET.sig" raw
fi
if ! k2_release_sig_valid u2 "$DIST_DIR/$MAC_ASSET" "$DIST_DIR/$MAC_ASSET.sig2" "$MAC_ASSET" "$VERSION"; then
k2u_sign u2 "$DIST_DIR/$MAC_ASSET" "$MAC_ASSET" "$VERSION" "$DIST_DIR/$MAC_ASSET.sig2" raw
fi
echo "  macos-aarch64 daemon signed, hashed."

DL_BASE="https://github.com/${RELEASE_REPO}/releases/download/${TAG}"
ARTIFACTS_JSON=$(cat <<JSON
    "macos-aarch64": {
      "url": "${DL_BASE}/${MAC_ASSET}",
      "sig": "${DL_BASE}/${MAC_ASSET}.sig",
      "sha256": "${MAC_SHA256}",
      "sig2": "${DL_BASE}/${MAC_ASSET}.sig2"
    }
JSON
)
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    if ! k2_release_sig_valid u1 "$DIST_DIR/$MAC_X64_ASSET" "$DIST_DIR/$MAC_X64_ASSET.sig" "$MAC_X64_ASSET" "$VERSION"; then
        k2u_sign u1 "$DIST_DIR/$MAC_X64_ASSET" "$MAC_X64_ASSET" "$VERSION" "$DIST_DIR/$MAC_X64_ASSET.sig" raw
    fi
    if ! k2_release_sig_valid u2 "$DIST_DIR/$MAC_X64_ASSET" "$DIST_DIR/$MAC_X64_ASSET.sig2" "$MAC_X64_ASSET" "$VERSION"; then
        k2u_sign u2 "$DIST_DIR/$MAC_X64_ASSET" "$MAC_X64_ASSET" "$VERSION" "$DIST_DIR/$MAC_X64_ASSET.sig2" raw
    fi
    ARTIFACTS_JSON="${ARTIFACTS_JSON},
    \"macos-x86_64\": {
      \"url\": \"${DL_BASE}/${MAC_X64_ASSET}\",
      \"sig\": \"${DL_BASE}/${MAC_X64_ASSET}.sig\",
      \"sha256\": \"${MAC_X64_SHA256}\",
      \"sig2\": \"${DL_BASE}/${MAC_X64_ASSET}.sig2\"
    }"
    echo "  macos-x86_64 daemon signed, hashed."
fi

# shellcheck source=daemon-manifest.sh
source "$PROJECT_DIR/scripts/daemon-manifest.sh"
k2_daemon_manifest "${VERSION}" "${PUB_DATE}" "${ARTIFACTS_JSON}" "$PROJECT_DIR/WHATS_NEW.md" \
    > "$DIST_DIR/daemon-latest.json"
grep -q '"notes"' "$DIST_DIR/daemon-latest.json" \
    || { echo "ERROR: daemon-latest.json has no notes (WHATS_NEW.md '## ${VERSION}' section?)" >&2; exit 1; }
echo "  daemon-latest.json generated at $DIST_DIR/daemon-latest.json (with notes)"
if k2dry_on; then cp "$DIST_DIR/daemon-latest.json" "$K2_RELEASE_DRY_RUN_DIR/daemon-latest.json"; fi

# ── Step 8.6: the successor block (only with K2_SUCCESSOR_JSON) ──
if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then
    echo ""
    echo "Step 8.6: Signing the successor block into both manifests..."
    python3 -I "$PROJECT_DIR/scripts/successor-block.py" canonical "$K2_SUCCESSOR_JSON" > "$DIST_DIR/k2-successor.json" \
        || { echo "FATAL: the successor block was refused (above)" >&2; exit 1; }
    if ! k2_release_sig_valid u2 "$DIST_DIR/k2-successor.json" "$DIST_DIR/k2-successor.json.sig2" k2-successor.json "$VERSION"; then
        k2u_sign u2 "$DIST_DIR/k2-successor.json" k2-successor.json "$VERSION" "$DIST_DIR/k2-successor.json.sig2" raw \
            || { echo "FATAL: the successor block could not be signed (above)" >&2; exit 1; }
    fi
    k2u_bridge_sig_check "$DIST_DIR/k2-successor.json.sig2" "the successor block" \
        || { echo "FATAL: the successor block's signature is not one K2 0.46.20 trusts: successor signing runs on z3mbpZ (above)" >&2; exit 1; }
    for _m in "$LATEST_JSON" "$DIST_DIR/daemon-latest.json"; do
        python3 -I "$PROJECT_DIR/scripts/successor-block.py" embed "$_m" "$K2_SUCCESSOR_JSON" "$U2_KEY_ID" \
            "$DIST_DIR/k2-successor.json.sig2" \
            || { echo "FATAL: could not add the successor block to $_m" >&2; exit 1; }
    done
    echo "  successor block signed (U2 $U2_KEY_ID) and added to latest.json and daemon-latest.json."
fi

# 4. K5 web manifest U2 signature (if K2_WEB_MANIFEST_K5=1).
if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
    if ! k2_release_sig_valid u2 "$K2WM_OUT/manifest.json" "$K2WM_OUT/manifest.json.sig2" web-bundle-manifest-k5.json "$VERSION"; then
        k2u_sign u2 "$K2WM_OUT/manifest.json" web-bundle-manifest-k5.json "$VERSION" \
            "$K2WM_OUT/manifest.json.sig2" raw || exit 1
    fi
    echo "  K5 web bundle: $K2WM_OUT/tree, manifest.json + manifest.json.sig2 (not uploaded; signed as web-bundle-manifest-k5.json, trusted comment file:manifest.json)."
fi

# 5. Assemble release ASSETS and U2-sign K5 DMGs (if K5_DMG_ASSET).
ASSETS=(
    "target/release/bundle/dmg/${K2RN_DMG}"
    "target/release/bundle/macos/${K2RN_APP_TARBALL}"
)
[ -f "$SIG_FILE" ] && ASSETS+=("$SIG_FILE")
ASSETS+=("$LATEST_JSON")
if [ -n "$K5_DMG_ASSET" ]; then
    _k5_dmgs=("target/release/bundle/dmg/$K5_DMG_ASSET")
    if [ "$K2RN_MAC_X64" = 1 ]; then _k5_dmgs+=("$(k2_intel_out)/bundle/dmg/${K2RN_DMG_X64}"); fi
    for _k5_dmg in "${_k5_dmgs[@]}"; do
        _k5_name="$(basename "$_k5_dmg")"
        if k2dry_on; then
            k2dry_would "U2-sign $_k5_dmg (k2sign mounts it and checks the app inside) and attach $_k5_name.sig2"
            k2dry_evidence_check u2 "$_k5_dmg" "$_k5_name" "$VERSION"
        else
            [ -s "$_k5_dmg" ] || { echo "FATAL: $_k5_dmg is missing (the brand's disk image)" >&2; exit 1; }
            if ! k2_release_sig_valid u2 "$_k5_dmg" "$DIST_DIR/$_k5_name.sig2" "$_k5_name" "$VERSION"; then
                k2u_sign u2 "$_k5_dmg" "$_k5_name" "$VERSION" "$DIST_DIR/$_k5_name.sig2" raw \
                    || { echo "FATAL: the disk image $_k5_name was not signed (above)" >&2; exit 1; }
            fi
            if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then
                k2u_bridge_sig_check "$DIST_DIR/$_k5_name.sig2" "the disk image $_k5_name (the successor note's download)" \
                    || { echo "FATAL: $_k5_name.sig2 is not one K2 0.46.20 trusts: successor signing runs on z3mbpZ (above)" >&2; exit 1; }
            fi
            ASSETS+=("$DIST_DIR/$_k5_name.sig2")
            echo "  Asset: $_k5_name.sig2 (U2, the successor note's macOS download)"
        fi
    done
fi
ASSETS+=(
    "$DIST_DIR/${MAC_ASSET}"
    "$DIST_DIR/${MAC_ASSET}.sig"
    "$DIST_DIR/${MAC_ASSET}.sig2"
    "$DIST_DIR/daemon-latest.json"
)
if [ "$RELEASE_BRAND_ID" = k5 ]; then
    bash "$PROJECT_DIR/scripts/brand/root-helper-copy.sh" "$DIST_DIR/install-root-helper.sh" \
        || { echo "FATAL: brand k5's install-root-helper.sh could not be made (above)" >&2; exit 1; }
    ASSETS+=("$DIST_DIR/install-root-helper.sh")
    bash "$PROJECT_DIR/scripts/brand/mail-helper-copy.sh" "$DIST_DIR/install-mail-helper.sh" \
        || { echo "FATAL: brand k5's install-mail-helper.sh could not be made (above)" >&2; exit 1; }
    ASSETS+=("$DIST_DIR/install-mail-helper.sh")
fi
if [ "$K2_LINUX_BUILDS" = "compute" ]; then
    while IFS= read -r f; do
        case "$f" in
            ""|*/*|k2-daemon-linux-x86_64|k2-daemon-linux-x86_64.sha256|k2-daemon-linux-aarch64|k2-daemon-linux-aarch64.sha256) continue ;;
            k5-cli-linux-x86_64|k5-cli-linux-x86_64.sha256|k5-cli-linux-aarch64|k5-cli-linux-aarch64.sha256) continue ;;
        esac
        [ -s "$DIST_DIR/$f" ] || { echo "ERROR: staged compute file $f is missing" >&2; exit 1; }
        ASSETS+=("$DIST_DIR/$f")
    done < "$DIST_DIR/.compute-staged"
    echo "  Assets include the K2 Compute x86 set ($(grep -c . "$DIST_DIR/.compute-staged") files; the daemon and k5-cli go up at Step 10.5)."
fi
ASSETS+=(
    "$DIST_DIR/${NODE_MAC_ASSET}"
    "$DIST_DIR/${NODE_MAC_ASSET}.sha256"
)
if [ "${K2RN_MAC_X64:-0}" = 1 ]; then
    ASSETS+=("$(k2_intel_out)/bundle/dmg/${K2RN_DMG_X64}")
    if [ -n "$K2RN_APP_TARBALL_X64" ]; then
        ASSETS+=("$(k2_intel_out)/bundle/macos/${K2RN_APP_TARBALL_X64}" "$(k2_intel_out)/bundle/macos/${K2RN_APP_TARBALL_X64}.sig")
    fi
    ASSETS+=(
        "$DIST_DIR/${MAC_X64_ASSET}"
        "$DIST_DIR/${MAC_X64_ASSET}.sig"
        "$DIST_DIR/${MAC_X64_ASSET}.sig2"
        "$DIST_DIR/${NODE_MAC_X64_ASSET}"
        "$DIST_DIR/${NODE_MAC_X64_ASSET}.sha256"
    )
fi
# shellcheck source=scripts/lib/linux-names.sh
source "$PROJECT_DIR/scripts/lib/linux-names.sh"
k2ln_load "$VERSION" || exit 1
ARCH_PKG_NAME="$K2LN_ARCH"
if [ "$K2RN_LINUX_DEFERRED" = 1 ]; then
    echo "  ⚠ No Arch package: ${VERSION}'s Linux builds are deferred (scripts/release-exceptions.tsv); arch-package.yml exits at its gate."
elif [ -s "$DIST_DIR/$ARCH_PKG_NAME" ]; then
    ASSETS+=("$DIST_DIR/$ARCH_PKG_NAME")
    echo "  Asset: ${ARCH_PKG_NAME}"
else
    echo "  WARNING: ${ARCH_PKG_NAME} not in ${DIST_DIR}." >&2
    echo "  WARNING: arch-package.yml on the k2-arch runner uploads it after the tag." >&2
fi
if [ "${#SOURCE_ARCHIVE_ASSETS[@]}" -gt 0 ]; then
    ASSETS+=("${SOURCE_ARCHIVE_ASSETS[@]}")
fi
if k2dry_on; then
    echo "  [dry] what Step 9 would upload:"
    k2dry_release_assets_check "${ASSETS[@]}" || true
fi

# ── Step 8.9: Commit + push the version bump, then create + push the tag ──
k2dry_step 8.9 "Release commit, tree check, push + tag"
_rt_step 8.9 "Release commit, tree check, push + tag"
# Historically release.sh bumped the version files only to BUILD the installers
# and never committed them, so `main` lagged at the prior version after every
# release and `gh release create` below tagged origin's stale HEAD (the tag
# pointed at the wrong commit). Commit the bump, push main, and create + push
# the annotated tag HERE — so the GitHub release attaches to the REAL release
# commit and the repo's committed version always matches the published release.
# Runs only after a fully built + notarized release, so a failed build never
# leaves a stray commit/tag. A push failure (e.g. diverged origin) aborts
# BEFORE publishing — safer than the old after-the-fact state.
echo ""
echo "Step 8.9: Committing version bump + pushing tag ${TAG}..."
# The private-names gate once more on the final tree, before the tag.
if k2dry_on; then echo "  [dry] would: K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh"
else K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh || { echo "FATAL: the private-names gate failed (above)." >&2; exit 1; }; fi
if k2dry_on; then
    # The release commit as a commit object only (HEAD's tree plus the
    # bumped files, as `git add` + `git commit` below would make it): no
    # index, no HEAD, no branch or tag moves; never pushed. Step 9.5 builds
    # Windows from it, as the real run does from the tag.
    K2_RELEASE_TREE_REF="$(k2_release_preview_commit)"
    echo "  [dry] release commit ${K2_RELEASE_TREE_REF:0:12} (tree $(git rev-parse --short "${K2_RELEASE_TREE_REF}^{tree}")): a commit object only; no branch or tag points at it"
    k2dry_would "git add + git commit -m \"chore(release): ${TAG}\" on $(git rev-parse --short HEAD) (the release commit above)"
else
# A resumed run brought the bump back before Step 7.5 (k2_release_resume_bump_once).
git add -- "${RELEASE_COMMIT_FILES[@]}"
if git diff --cached --quiet; then
    echo "  (version files already committed — nothing new to commit)"
    K2_RELEASE_COMMITTED_89=1
else
    git commit -m "chore(release): ${TAG}"
    K2_RELEASE_COMMITTED_89=1
    echo "  Committed version bump."
fi
fi
# HEAD:main, not bare HEAD — release worktrees run DETACHED (worktrees
# can't check out a branch already held by the main checkout), and a
# bare `git push origin HEAD` fails there ("not a full refname") AFTER
# the build/sign/notarize already succeeded (v0.40.39 hit this; the
# tail had to be run by hand). A maintenance release (release lines) pushes
# release/<major.minor> instead, never main (k2rl_push; main is a newer line).
k2_shadow_tree_check
_rt_start 8.9:push-tag "Push ${K2_RELEASE_PUSH_BRANCH} and the tag to GitHub"
if k2dry_on; then
    k2dry_would "git push origin HEAD:$(k2rl_push_ref) (${K2_RELEASE_PUSH_BRANCH} would get the release commit: tree $(git rev-parse --short "${K2_RELEASE_TREE_REF}^{tree}") on $(git rev-parse --short HEAD))$(k2rl_maintenance && echo "; made at the approved base first if origin has no ${K2_RELEASE_PUSH_BRANCH}")"
    k2dry_would "git tag -fa $TAG -m \"${K2RN_PRODUCT} ${TAG}\" (a tag is a shared ref: not even made locally)"
    k2dry_would "git push origin refs/tags/${TAG} --force"
else
k2rl_push
git tag -fa "$TAG" -m "${K2RN_PRODUCT} ${TAG}"
git push origin "refs/tags/${TAG}" --force
echo "  Pushed ${K2_RELEASE_PUSH_BRANCH} + tag ${TAG} at $(git rev-parse --short HEAD)."
fi
_rt_end 8.9:push-tag

# ── Step 9: Create the GitHub release (attaches to the tag pushed above) ──
k2dry_step 9 "GitHub release"
_rt_step 9 "GitHub release (gh release create)"
if k2dry_on; then
    k2dry_would "gh release create $TAG <the ${#ASSETS[@]} assets listed above> --repo $RELEASE_REPO --title $TAG --notes-file <release-notes.md in the run dir>${GH_LATEST_FLAG[*]+ ${GH_LATEST_FLAG[*]}} (a LIVE release, brand $RELEASE_BRAND_ID$(k2rh_on && echo '; HELD: never Latest, nothing points at it'))"
elif [ "${K2_RELEASE_UPLOAD_PARALLEL:-1}" != 0 ]; then
    # A draft, its files sent by a few workers (largest first, each retried
    # a bounded number of times), checked, then published with the same
    # flags (scripts/lib/release-upload.sh; 0.47.6).
    _rt_start 9:upload "Upload the release files to a draft, then publish it"
    k2_gh_release_upload "$TAG" "$RELEASE_REPO" "$NOTES_SRC" ${GH_LATEST_FLAG[@]+"${GH_LATEST_FLAG[@]}"} -- "${ASSETS[@]}" || exit 1
    _rt_end 9:upload
else
gh release create "$TAG" "${ASSETS[@]}" \
    --repo "$RELEASE_REPO" \
    --title "$TAG" \
    --notes-file "$NOTES_SRC" \
    ${GH_LATEST_FLAG[@]+"${GH_LATEST_FLAG[@]}"}
fi

# ── Step 9.5: Windows NSIS (Beta) on K2-WIN-AX41 ──
k2dry_step 9.5 "Windows NSIS (Beta) on K2-WIN-AX41"
_rt_step 9.5 "Windows NSIS (Beta)"
#
# scripts/windows-nsis-build.sh sends the tag to the box as a git bundle,
# builds there, and copies the installer back to dist-windows/. With
# the signer's policy on (ac.enabled; the build script asks it) it is signed during
# the build, and any file that isn't stops it before anything is uploaded. The update
# signatures come before the upload: if the signer refuses these bytes, nothing is on
# the release to clean up.
# It is minisigned HERE for the updater (windows-patch-latest-json.sh);
# no signing key ever goes to the box.
#
# ON by default from 0.46.15 (K2_SKIP_WINDOWS_NSIS=1 leaves it out). A failed
# build soft-fails unless K2_REQUIRE_WINDOWS_NSIS=1.
export K2_SKIP_WINDOWS_NSIS="${K2_SKIP_WINDOWS_NSIS:-0}"
echo ""
echo "Step 9.5: Windows NSIS installer, Beta (${K2_WINDOWS_SSH_HOST:-k2-win-ax41})..."
WIN_PATCH_FAILED=""
# Dry run: no tag; the box builds the release commit Step 8.9 made.
if k2dry_on; then export K2_WINDOWS_REF="$K2_RELEASE_TREE_REF"; fi
_rt_start 9.5:build "Windows build on the Windows box, copied back"
set +e
if [ "${K2_WIN_BG_STARTED:-0}" = "1" ]; then
    k2_windows_bg_wait
    WIN_NSIS_RC=$?
elif [ "${K2_SKIP_WINDOWS_NSIS}" != "1" ] && [ -n "${K2_RELEASE_RESUME:-}" ] \
    && declare -F k2_windows_reuse_check >/dev/null 2>&1 && k2_windows_reuse_check; then
    WIN_NSIS_RC=0
else
    "$PROJECT_DIR/scripts/windows-nsis-build.sh" "$VERSION"
    WIN_NSIS_RC=$?
fi
set -e
_rt_end 9.5:build "$WIN_NSIS_RC"
if [ "$WIN_NSIS_RC" -eq 0 ] && [ "${K2_SKIP_WINDOWS_NSIS}" != "1" ]; then
    WIN_SETUP="$PROJECT_DIR/dist-windows/${K2RN_SETUP_EXE}"
    WIN_SUMS="$PROJECT_DIR/dist-windows/SHA256SUMS-windows-x86_64.txt"
    if [ -f "$WIN_SETUP" ] && k2dry_on; then
        echo "  [dry] Windows installer built: $WIN_SETUP"
        k2dry_would "bash scripts/windows-patch-latest-json.sh $VERSION $WIN_SETUP --sign-only (signs the setup U1+U2 before anything is uploaded)"
        k2dry_would "gh release upload $TAG $(basename "$WIN_SETUP")#Windows installer (Beta, x64) $(basename "$WIN_SUMS") --repo $RELEASE_REPO --clobber"
        k2dry_would "gh release edit $TAG --notes-file <the notes + a Windows (Beta) paragraph>${GH_LATEST_FLAG[*]+ ${GH_LATEST_FLAG[*]}}"
        k2dry_would "bash scripts/windows-patch-latest-json.sh $VERSION $WIN_SETUP --from-signed (adds windows-x86_64 to the published latest.json, re-uploads it)"
    elif [ ! -f "$WIN_SETUP" ]; then
        echo "  WARNING: windows-nsis-build reported OK but ${WIN_SETUP} missing." >&2
        WIN_NSIS_RC=1
    elif ! bash "$PROJECT_DIR/scripts/windows-patch-latest-json.sh" "$VERSION" "$WIN_SETUP" --sign-only; then
        echo "  WARNING: the signer refused the Windows setup's update signatures (above); it was not uploaded." >&2
        WIN_NSIS_RC=1
    else
        # `file#label`: the release page shows the label, the download
        # keeps the file name.
        _rt_start 9.5:upload "Upload the Windows installer to the GitHub release"
        gh release upload "$TAG" "${WIN_SETUP}#Windows installer (Beta, x64)" \
            ${WIN_SUMS:+"$WIN_SUMS"} \
            --repo "$RELEASE_REPO" --clobber
        _rt_end 9.5:upload
        echo "  Uploaded Windows NSIS (Beta) to ${TAG}."
        # Say it in the notes too: Windows is Beta, and SmartScreen may warn
        # whether or not the installer is Authenticode-signed.
        WIN_NOTES="$(mktemp "${TMPDIR:-/tmp}/k2-relnotes-win.XXXXXX")"
        if [ "${K2_AC_ON:-0}" = 1 ]; then
            # shellcheck source=scripts/lib/windows-authenticode-gate.sh
            source "$PROJECT_DIR/scripts/lib/windows-authenticode-gate.sh"
            WIN_SIGN_NOTE="Signed by $(k2_ac_publisher). Windows SmartScreen builds its reputation for each new version over its first weeks of downloads, so it may still ask before the setup runs."
        else
            WIN_SIGN_NOTE="It is not code-signed yet, so Windows SmartScreen will ask before it runs."
        fi
        if gh release view "$TAG" --repo "$RELEASE_REPO" --json body --jq .body > "$WIN_NOTES"; then
            if ! grep -q "Windows (Beta)" "$WIN_NOTES"; then
                printf '\n\n### Windows (Beta)\n\n`%s` is a Beta build for Windows 10/11 (x64). %s\n' "$K2RN_SETUP_EXE" "$WIN_SIGN_NOTE" >> "$WIN_NOTES"
                gh release edit "$TAG" --repo "$RELEASE_REPO" --notes-file "$WIN_NOTES" ${GH_LATEST_FLAG[@]+"${GH_LATEST_FLAG[@]}"} \
                    || echo "  WARNING: could not add the Windows (Beta) note to ${TAG}'s release notes." >&2
            fi
        else
            echo "  WARNING: could not read ${TAG}'s release notes to add the Windows (Beta) note." >&2
        fi
        rm -f "$WIN_NOTES"
        # Merge windows-x86_64, with the signatures made above, into latest.json
        # (otherwise Windows Check for Updates fails: no platforms.windows-x86_64 —
        # 0.40.95).
        _rt_start 9.5:patch-latest-json "Add windows-x86_64 to latest.json"
        if bash "$PROJECT_DIR/scripts/windows-patch-latest-json.sh" "$VERSION" "$WIN_SETUP" --from-signed; then
            _rt_end 9.5:patch-latest-json
            echo "  Patched + re-uploaded latest.json with windows-x86_64."
        else
            _rt_end 9.5:patch-latest-json fail
            # Loud, and the release ends with exit 1 (Steps 10-10.5 still run:
            # the Linux daemons must still be signed). Windows installs can't
            # update until this is fixed.
            WIN_PATCH_FAILED=1
            printf '\033[1;31m  ✗ FATAL: the setup is on %s but latest.json has no signed windows-x86_64 entry: Windows installs cannot update.\033[0m\n' "$TAG" >&2
            printf '\033[1;31m  ✗ Re-run: bash scripts/windows-patch-latest-json.sh %s %s\033[0m\n' "$VERSION" "$WIN_SETUP" >&2
        fi
    fi
fi
if [ "$WIN_NSIS_RC" -ne 0 ] && [ "${K2_SKIP_WINDOWS_NSIS}" != "1" ]; then
    if k2dry_on; then k2dry_fail "the Windows NSIS build failed (rc=$WIN_NSIS_RC); a real run goes out without it unless K2_REQUIRE_WINDOWS_NSIS=1"; fi
    if [ "${K2_REQUIRE_WINDOWS_NSIS:-0}" = "1" ]; then
        echo "  FATAL: Windows NSIS failed (rc=$WIN_NSIS_RC) and K2_REQUIRE_WINDOWS_NSIS=1." >&2
        exit 1
    fi
    echo "  WARNING: Windows NSIS failed or skipped upload (rc=$WIN_NSIS_RC) — macOS/Linux release still live." >&2
    # The build asks the signer whether to sign, and the second script minisigns before
    # it uploads, checks what it published, and never replaces a published setup.
    echo "  WARNING: re-run: bash scripts/windows-nsis-build.sh ${VERSION} && bash scripts/windows-sign-after-release.sh ${VERSION}" >&2
    echo "  WARNING: set K2_REQUIRE_WINDOWS_NSIS=1 to make this a hard gate." >&2
fi

# ── Step 10: Verify the updater can actually FETCH valid JSON ──
k2dry_step 10 "Updater manifests"
_rt_step 10 "Updater manifests"
# We GENERATE latest.json + daemon-latest.json above, but a release is only
# good if the updater's real endpoints serve valid JSON. The app updater +
# the daemon self-update both fetch via GitHub's
# `/releases/latest/download/<name>` alias — which can lag for a few seconds
# after publish, and the asset CDN occasionally 504s. So retry, then FAIL
# LOUDLY (the release is already live) rather than let a broken updater pass
# silently. Validates HTTP body actually contains `"version": "<VERSION>"`
# (a 504 HTML page or a stale manifest both fail this).
echo ""
echo "Step 10: Verifying updater endpoints serve valid v${VERSION} JSON..."
VERIFY_BASE="https://github.com/${RELEASE_REPO}/releases/latest/download"
# A release that isn't Latest (another brand's, a maintenance line, a
# deferred leg, a held run) is read at its tag: releases/latest names
# another release, whose manifests can never name this version.
if [ "${#GH_LATEST_FLAG[@]}" -gt 0 ]; then
    VERIFY_BASE="https://github.com/${RELEASE_REPO}/releases/download/${TAG}"
    echo "  (${TAG} is not Latest: its manifests are read at the tag)"
fi
VERIFY_FAILED=""
verify_manifest() {
    local label="$1" url="$2" ok="" body=""
    for attempt in $(seq 1 8); do
        body="$(curl -sL --max-time 20 "$url" 2>/dev/null)"
        if printf '%s' "$body" | grep -q "\"version\"[[:space:]]*:[[:space:]]*\"${VERSION}\""; then
            ok=1; break
        fi
        k2_wait_tick "    ${label}: not ready yet, retrying every 15s (up to 8 tries)"
        sleep 15
    done
    k2_wait_done
    if [ -n "$ok" ]; then
        echo "  ✓ ${label} → valid JSON, version ${VERSION}"
    else
        echo "  ✗ ${label} did NOT serve valid v${VERSION} JSON: ${url}" >&2
        echo "     (release IS published, but the in-app/daemon updater will fail until this clears —" >&2
        echo "      usually a transient GitHub 504 / latest-alias lag; re-run the check or wait a minute)" >&2
        VERIFY_FAILED=1
    fi
}
if k2dry_on; then
    k2dry_skip "fetching the published latest.json and daemon-latest.json (no release in a rehearsal; the files as written are checked below)"
else
_rt_start 10:endpoints "Wait for the updater endpoints to serve this version"
verify_manifest "app ${K2RN_APP_MANIFEST}"    "${VERIFY_BASE}/${K2RN_APP_MANIFEST}"
verify_manifest "daemon-latest.json" "${VERIFY_BASE}/daemon-latest.json"
_rt_end 10:endpoints "${VERIFY_FAILED:+fail}"
fi

# SS4/SS5: the published manifests carry U2 signatures that verify with the
# SOURCE tree's UPDATER_KEYS, checked the way a 0.46.6+ install checks them.
# Without them no 0.46.6+ install can update, so this is fatal (the
# release is live: fix by re-uploading). Linux daemons: sign-daemon.sh
# checks its own at Step 10.5. Windows: windows-patch-latest-json.sh.
echo ""
echo "Step 10: U2 + U1 signatures in the published manifests (what 0.46.6+ and older installs read)..."
U2_VERIFY_FAILED=""
k2_verify_published_u2() {
    local tagbase="https://github.com/${RELEASE_REPO}/releases/download/${TAG}" d attempt
    d="$(mktemp -d -t k2-u2-verify)"
    for attempt in 1 2 3 4 5 6; do
        if curl -fsSL --max-time 30 "$tagbase/${K2RN_APP_MANIFEST}" -o "$d/latest.json" \
            && curl -fsSL --max-time 30 "$tagbase/daemon-latest.json" -o "$d/daemon-latest.json"; then
            break
        fi
        [ "$attempt" = 6 ] && { echo "  ✗ could not fetch the published manifests" >&2; return 1; }
        sleep 15
    done
    python3 -I - "$d/latest.json" "$tagbase/${K2RN_APP_TARBALL}" "$U2_KEY_ID" "$VERSION" > "$d/app.sig2" <<'PY' \
        || { echo "  ✗ latest.json darwin-aarch64 has no k2_signatures for U2 ($U2_KEY_ID)" >&2; return 1; }
import base64, json, sys
m = json.load(open(sys.argv[1]))
e = m["platforms"]["darwin-aarch64"]
assert m["version"] == sys.argv[4] and e["url"] == sys.argv[2]
sys.stdout.write(base64.b64decode(e["k2_signatures"][sys.argv[3]]).decode())
PY
    k2u_verify_u2 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$d/app.sig2" "$K2RN_APP_TARBALL" "$VERSION" \
        || { echo "  ✗ the published app k2_signatures does not verify" >&2; return 1; }
    python3 -I - "$d/daemon-latest.json" "$tagbase/${MAC_ASSET}.sig2" "$MAC_SHA256" <<'PY' \
        || { echo "  ✗ daemon-latest.json macos-aarch64 has no (or a wrong) sig2" >&2; return 1; }
import json, sys
e = json.load(open(sys.argv[1]))["artifacts"]["macos-aarch64"]
sys.exit(0 if e.get("sig2") == sys.argv[2] and e.get("sha256") == sys.argv[3] else 1)
PY
    curl -fsSL --max-time 30 "$tagbase/${MAC_ASSET}.sig2" -o "$d/mac.sig2" \
        || { echo "  ✗ could not fetch ${MAC_ASSET}.sig2" >&2; return 1; }
    k2u_verify_u2 "$DIST_DIR/$MAC_ASSET" "$d/mac.sig2" "$MAC_ASSET" "$VERSION" \
        || { echo "  ✗ the published ${MAC_ASSET}.sig2 does not verify" >&2; return 1; }
    # The bridge half (installs on 0.46.5 or older read only these).
    python3 -I - "$d/latest.json" > "$d/app.sig" <<'PY' \
        || { echo "  ✗ latest.json darwin-aarch64 has no U1 signature" >&2; return 1; }
import json, sys
s = json.load(open(sys.argv[1]))["platforms"]["darwin-aarch64"]["signature"]
assert s.strip()
sys.stdout.write(s)
PY
    k2u_verify_u1 "target/release/bundle/macos/${K2RN_APP_TARBALL}" "$d/app.sig" "$K2RN_APP_TARBALL" \
        || { echo "  ✗ the published app signature (U1) does not verify" >&2; return 1; }
    curl -fsSL --max-time 30 "$tagbase/${MAC_ASSET}.sig" -o "$d/mac.sig" \
        || { echo "  ✗ could not fetch ${MAC_ASSET}.sig" >&2; return 1; }
    k2u_verify_u1 "$DIST_DIR/$MAC_ASSET" "$d/mac.sig" "$MAC_ASSET" \
        || { echo "  ✗ the published ${MAC_ASSET}.sig (U1) does not verify" >&2; return 1; }
    rm -rf "$d"
    echo "  ✓ latest.json k2_signatures and ${MAC_ASSET}.sig2 verify with UPDATER_KEYS; the U1 bridge signatures verify too"
}
if k2dry_on; then
    k2dry_check_manifests "$LATEST_JSON" "$DIST_DIR/daemon-latest.json" "$DIST_DIR/$MAC_ASSET" "$VERSION" "$RELEASE_REPO" "$TAG" "$U2_KEY_ID" "$K2RN_APP_TARBALL" \
        || k2dry_fail "the updater manifests as written are wrong (above)"
    k2dry_skip "the U2 + U1 signature checks (placeholders in a rehearsal)"
else
_rt_start 10:signatures "Check the published U2 + U1 signatures"
k2_verify_published_u2 || U2_VERIFY_FAILED=1
_rt_end 10:signatures "${U2_VERIFY_FAILED:+fail}"
fi

# ── Step 10.5: Sign the Linux daemons (prd-security-sweep-0464-v1 SS1) ──
k2dry_step 10.5 "Linux signing (root helper, k2-node, engine, daemons)"
_rt_step 10.5 "Linux signing (daemons, root helper, k2-node, engine)"
# daemon-binaries.yml uploads k2-daemon-linux-<arch> + .sha256 UNSIGNED;
# this Mac checks and signs them with the update key, uploads the .sig and
# then merges them into daemon-latest.json. Until it does, Linux daemons
# see no update for their platform (harmless). Re-run by hand:
#   bash scripts/sign-daemon.sh ${VERSION}
# Compute mode: the x86 daemon comes from Step 8.5's staged copy, checked
# against the compute verdicts (--from-dir/--compute-verdict), and aarch64
# too unless it fell back to GitHub (then it waits for daemon-binaries.yml).
# Escape (Linux daemons stay on the previous version): K2_SKIP_DAEMON_SIGN=1.
DAEMON_SIGN_FAILED=""
DAEMON_SIGN_ARGS=("${VERSION}")
if [ "$K2_LINUX_BUILDS" = "compute" ]; then
    if k2_ci_client; then
        # k2-signer registers the rehearsed evidence and signs the daemons.
        DAEMON_SIGN_ARGS+=(--from-dir "$DIST_DIR" --ci-evidence "$(k2ccr_bundle)")
    else
        DAEMON_SIGN_ARGS+=(--from-dir "$DIST_DIR" --compute-verdict "$K2_SHADOW_STATE")
    fi
fi
# The client path: the root-helper key signs a compute-built file only after
# k2-signer's verdict on the same bytes (BA-11); aarch64 only when it came
# from compute. R3d: pass --from-dir "$DIST_DIR" so already-staged Linux and
# macOS assets are signed directly from disk without re-downloading from GitHub.
ROOT_KEY_SIGN_ARGS=()
if [ "$K2_LINUX_BUILDS" = compute ] && k2_ci_client; then
    if [ "$K2_COMPUTE_ARM" = compute ]; then ROOT_KEY_SIGN_ARGS=(--verdict x86_64,aarch64); else ROOT_KEY_SIGN_ARGS=(--verdict x86_64); fi
fi
if [ -d "${DIST_DIR:-}" ]; then
    ROOT_KEY_SIGN_ARGS+=(--from-dir "$DIST_DIR")
fi
ROOT_HELPER_SIGN_FAILED=""
K2_NODE_SIGN_FAILED=""
APP_ENGINE_SIGN_FAILED=""
# The by-hand re-run of a root-key signer, as this run called it: its
# arguments (--verdict on the client path, --from-dir) and, for k2-node,
# K2_NODE_MAC_X64 (without it the Intel Mac's k2-node-macos-x86_64.sig is
# never made).
k2_root_key_rerun() { # sign-root-helper.sh | sign-k2-node.sh | sign-app-engine.sh
    local pre=""
    [ "$1" != sign-k2-node.sh ] || pre="K2_NODE_MAC_X64=${K2RN_MAC_X64:-0} "
    printf '%sbash scripts/%s %s' "$pre" "$1" "${VERSION}"
    local a q="'\\''"
    for a in ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"}; do
        if [[ "$a" =~ ^[A-Za-z0-9._/,=:@+-]+$ ]]; then printf ' %s' "$a"; else printf " '%s'" "${a//\'/$q}"; fi
    done
}
if [ "$K2RN_LINUX_DEFERRED" = 1 ]; then
    # Deferred Linux (scripts/release-exceptions.tsv): nothing Linux was
    # built, so nothing is waited for or signed here: no daemons, root
    # helper or App engine. Only the Mac k2-node's .sig (sign-k2-node.sh
    # reads the same file and leaves the Linux assets out).
    echo ""
    echo "  ⚠ Step 10.5: ${VERSION}'s Linux builds are DEFERRED (exception file): LINUX DAEMONS NOT SIGNED (none built), no root helper, no App engine; no GitHub wait."
    if k2dry_on; then
        k2dry_skip "Linux signing: ${VERSION}'s Linux builds are deferred (scripts/release-exceptions.tsv)"
        k2dry_would "K2_NODE_MAC_X64=${K2RN_MAC_X64:-0} bash scripts/sign-k2-node.sh ${VERSION} (the Mac k2-node only; the Linux ones are deferred)"
    elif [ "${K2_SKIP_K2_NODE_SIGN:-0}" != "1" ]; then
        echo ""
        echo "Step 10.5: Signing the Mac k2-node with the root-helper key (Linux deferred)..."
        _rt_start 10.5:k2-node "Sign k2-node (sign-k2-node.sh, Mac only)"
        if ! K2_NODE_MAC_X64="${K2RN_MAC_X64:-0}" bash "$PROJECT_DIR/scripts/sign-k2-node.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"}; then
            K2_NODE_SIGN_FAILED=1
            echo "  ✗ k2-node NOT signed — re-run: $(k2_root_key_rerun sign-k2-node.sh)" >&2
        fi
        _rt_end 10.5:k2-node "${K2_NODE_SIGN_FAILED:+fail}"
    fi
elif k2dry_on; then
    # Every sign-* script needs the published release, and the signers
    # record each signature for the version: the checks that need neither
    # run (scripts/lib/release-dry.sh), the rest say "would".
    echo ""
    echo "Step 10.5: [dry] Linux signing: the checks before signing; nothing is signed or uploaded..."
    k2dry_linux_sign_rehearsal
else
# R3d: under K2_CI_PATH=client, k2-signer verdict refuses until evidence is
# registered for this version. Register evidence once (idempotent) before
# launching the 4 signers in parallel so root-helper/k2-node/app-engine never
# race ahead of sign-daemon.sh.
if [ "$K2_LINUX_BUILDS" = compute ] && k2_ci_client; then
    _k2_ev_bundle="$(k2ccr_bundle)"
    if [ -f "$_k2_ev_bundle" ]; then
        # shellcheck source=scripts/lib/k2-signer.sh
        source "$PROJECT_DIR/scripts/lib/k2-signer.sh"
        k2s_run evidence k2 "$VERSION" < "$_k2_ev_bundle" >/dev/null \
            || echo "  ⚠ pre-registering k2-signer evidence failed (sign-daemon.sh will retry)" >&2
    fi
    unset _k2_ev_bundle
fi
if [ "${K2_SKIP_DAEMON_SIGN:-0}" = "1" ]; then
    echo ""
    echo "  ⚠⚠ LINUX DAEMON SIGNING SKIPPED (K2_SKIP_DAEMON_SIGN=1) ⚠⚠" >&2
    echo "  Linux daemons can't update to ${VERSION} until: bash scripts/sign-daemon.sh ${DAEMON_SIGN_ARGS[*]}" >&2
fi
echo ""
echo "Step 10.5: Signing daemons, root helper, k2-node, and App engine in parallel (--from-dir ${DIST_DIR:-none})..."
_rt_start 10.5:parallel "Sign daemons, root helper, k2-node, App engine (parallel)"
_k2_s105_dir="$(mktemp -d -t k2-step105.XXXXXX)"
_k2_s105_daemon_pid="" _k2_s105_helper_pid="" _k2_s105_node_pid="" _k2_s105_engine_pid=""
K2_STEP105_PIDS=()
if [ "${K2_SKIP_DAEMON_SIGN:-0}" != "1" ]; then
    ( bash "$PROJECT_DIR/scripts/sign-daemon.sh" "${DAEMON_SIGN_ARGS[@]}" ) >"$_k2_s105_dir/daemon.log" 2>&1 &
    _k2_s105_daemon_pid=$!; K2_STEP105_PIDS+=("$_k2_s105_daemon_pid")
fi
if [ "${K2_SKIP_ROOT_HELPER_SIGN:-0}" != "1" ]; then
    ( bash "$PROJECT_DIR/scripts/sign-root-helper.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/root-helper.log" 2>&1 &
    _k2_s105_helper_pid=$!; K2_STEP105_PIDS+=("$_k2_s105_helper_pid")
fi
if [ "${K2_SKIP_K2_NODE_SIGN:-0}" != "1" ]; then
    ( K2_NODE_MAC_X64="${K2RN_MAC_X64:-0}" bash "$PROJECT_DIR/scripts/sign-k2-node.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/k2-node.log" 2>&1 &
    _k2_s105_node_pid=$!; K2_STEP105_PIDS+=("$_k2_s105_node_pid")
fi
if [ "${K2_SKIP_APP_ENGINE_SIGN:-0}" != "1" ]; then
    ( bash "$PROJECT_DIR/scripts/sign-app-engine.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/app-engine.log" 2>&1 &
    _k2_s105_engine_pid=$!; K2_STEP105_PIDS+=("$_k2_s105_engine_pid")
fi
if [ -n "$_k2_s105_daemon_pid" ]; then
    if ! wait "$_k2_s105_daemon_pid"; then
        DAEMON_SIGN_FAILED=1
        echo "  ✗ Linux daemons NOT signed — re-run: bash scripts/sign-daemon.sh ${DAEMON_SIGN_ARGS[*]}" >&2
    fi
    cat "$_k2_s105_dir/daemon.log"
fi
if [ -n "$_k2_s105_helper_pid" ]; then
    if ! wait "$_k2_s105_helper_pid"; then
        ROOT_HELPER_SIGN_FAILED=1
        echo "  ✗ root helper NOT signed — re-run: $(k2_root_key_rerun sign-root-helper.sh)" >&2
    fi
    cat "$_k2_s105_dir/root-helper.log"
fi
if [ -n "$_k2_s105_node_pid" ]; then
    if ! wait "$_k2_s105_node_pid"; then
        K2_NODE_SIGN_FAILED=1
        echo "  ✗ k2-node NOT signed — re-run: $(k2_root_key_rerun sign-k2-node.sh)" >&2
    fi
    cat "$_k2_s105_dir/k2-node.log"
fi
if [ -n "$_k2_s105_engine_pid" ]; then
    if ! wait "$_k2_s105_engine_pid"; then
        APP_ENGINE_SIGN_FAILED=1
        echo "  ✗ k2-app-engine NOT signed — re-run: $(k2_root_key_rerun sign-app-engine.sh)" >&2
    fi
    cat "$_k2_s105_dir/app-engine.log"
fi
K2_STEP105_PIDS=()
rm -rf "$_k2_s105_dir"
_k2_s105_fail="${DAEMON_SIGN_FAILED}${ROOT_HELPER_SIGN_FAILED}${K2_NODE_SIGN_FAILED}${APP_ENGINE_SIGN_FAILED}"
_rt_end 10.5:parallel "${_k2_s105_fail:+fail}"
unset _k2_s105_dir _k2_s105_daemon_pid _k2_s105_helper_pid _k2_s105_node_pid _k2_s105_engine_pid _k2_s105_fail
fi # dry run (Step 10.5)

# ── Step 10.6: Every Linux package has a SHA256SUMS line ──
k2dry_step 10.6 "Linux packages vs SHA256SUMS"
_rt_step 10.6 "Linux packages vs SHA256SUMS"
# app-linux.yml (deb/rpm/AppImage) and arch-package.yml (pkg.tar.zst) each
# merge their lines into SHA256SUMS-linux-x86_64.txt after the tag. The
# desktop updater refuses a Linux package with no line (v0.46.0 shipped
# without the Arch line). Waits for both workflows, then checks each line
# against GitHub's own asset digest. The release is already live here. If
# arch-package.yml fails, this says so at once and stops waiting for that
# package; deb, rpm and AppImage are still checked. Re-run by hand:
#   bash scripts/linux-sums.sh check ${VERSION} --wait-min 60
LINUX_SUMS_FAILED=""
ARCH_PKG_FAILED=""
ARCH_PKG_RUN_URL=""
if [ "$K2RN_LINUX_DEFERRED" = 1 ]; then
    echo ""
    echo "  ⚠ Step 10.6: no Linux packages to check: ${VERSION}'s Linux builds are DEFERRED (exception file)."
elif [ "${K2_SKIP_LINUX_SUMS_CHECK:-0}" = "1" ]; then
    echo ""
    echo "  ⚠⚠ LINUX SHA256SUMS CHECK SKIPPED (K2_SKIP_LINUX_SUMS_CHECK=1) ⚠⚠"
elif k2dry_on; then
    echo ""
    echo "Step 10.6: [dry] the staged Linux packages vs their SHA256SUMS lines..."
    k2dry_linux_sums_local
else
    echo ""
    if [ "$K2_LINUX_BUILDS" = compute ]; then
        # deb/rpm/AppImage and their lines went up at Step 9: one check,
        # no wait. The Arch package follows on k2-arch on its own.
        echo "Step 10.6: Linux packages vs SHA256SUMS-linux-x86_64.txt (compute: checked once; the Arch package is not waited for)..."
        k2_linux_sums_step "${VERSION}" 0 arch-later
    else
        echo "Step 10.6: Linux packages vs SHA256SUMS-linux-x86_64.txt (waits for app-linux + arch-package; a failed Arch build is reported, not waited for)..."
        k2_linux_sums_step "${VERSION}" "${K2_LINUX_SUMS_WAIT_MIN:-120}"
    fi
    if [ -n "$LINUX_SUMS_FAILED" ]; then
        echo "  ✗ Linux SHA256SUMS incomplete or wrong — re-run: bash scripts/linux-sums.sh check ${VERSION} --wait-min 60" >&2
    fi
fi

# ── Step 10.65: K2's fixed update feed, and releases/latest (0.46.20) ──
k2dry_step 10.65 "K2 update feed (k2-feed) and releases/latest"
_rt_step 10.65 "K2 update feed (k2-feed) and releases/latest"
# K2's updaters read the k2-feed tag, never releases/latest (brand/k2's
# feeds): K5 (0.47.0) is released from the same repo. A K2 release copies
# its manifests as they are now (after 9.5's Windows entry and 10.5's Linux
# daemons), the SHA256SUMS and the scripts people run (install-daemon.sh
# and provision-k2-server.sh of this tree) onto k2-feed; scripts/k2-feed.sh refuses a version of
# another product, never moves the feed backwards, and leaves it alone in
# another brand's build. Then, for every brand: releases/latest, which
# installs before 0.46.20 read, must still be a K2 release (below 0.47.0)
# and the version the K2 feed names. Re-run by hand (also after a later
# sign-daemon.sh or windows-patch-latest-json.sh):
#   bash scripts/k2-feed.sh publish ${VERSION} --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh
#   bash scripts/k2-feed.sh latest
K2_FEED_FAILED=""
K2_LATEST_FAILED=""
# What Step 10.5 failed to sign (space-separated; empty when it all signed).
# No feed moves to a release with an unsigned Linux file: k2-feed (here) and
# dl.k5.dev (Step 10.8, write-once) would point installs at it for good.
# A held run holds both anyway, and records the same names as not green.
k2_step105_unsigned() {
    printf '%s' "${DAEMON_SIGN_FAILED:+linux-daemons }${ROOT_HELPER_SIGN_FAILED:+root-helper }${K2_NODE_SIGN_FAILED:+k2-node }${APP_ENGINE_SIGN_FAILED:+app-engine }"
}
if k2dry_on; then
    echo ""
    echo "Step 10.65: [dry] K2's update feed: the manifests as written and the installer; nothing is uploaded..."
    _feed_dry="$(mktemp -d)"
    cp "$LATEST_JSON" "$_feed_dry/latest.json" && cp "$DIST_DIR/daemon-latest.json" "$_feed_dry/daemon-latest.json" \
        && cp "$PROJECT_DIR/scripts/install-daemon.sh" "$_feed_dry/install-daemon.sh" \
        && cp "$PROJECT_DIR/scripts/provision-k2-server.sh" "$_feed_dry/provision-k2-server.sh"
    if bash "$PROJECT_DIR/scripts/k2-feed.sh" local "$_feed_dry" "$VERSION"; then
        if k2rh_on; then
            [ "$RELEASE_BRAND_ID" != k2 ] || k2rh_held "the K2 update feed: k2-feed is not moved to ${VERSION}"
        elif [ "$RELEASE_BRAND_ID" = k2 ]; then
            k2dry_would "bash scripts/k2-feed.sh publish ${VERSION} --repo ${RELEASE_REPO} --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh (latest.json, daemon-latest.json, SHA256SUMS, install-daemon.sh and provision-k2-server.sh onto k2-feed)"
        fi
    else
        k2dry_fail "the manifests can't go onto K2's update feed (above)"
    fi
    rm -rf "$_feed_dry"
    if k2rl_maintenance && [ "${K2_RELEASE_MAKE_LATEST:-}" != 1 ]; then
        k2dry_would "check releases/latest is still ${K2_RELEASE_LATEST_BEFORE:-none} (a maintenance release is not Latest)"
    else
        k2dry_would "bash scripts/k2-feed.sh latest --repo ${RELEASE_REPO} (releases/latest must still name the last K2 release, the K2 feed's version)"
    fi
else
    echo ""
    echo "Step 10.65: K2's update feed (k2-feed), then releases/latest..."
    _rt_start 10.65:feed "Copy the feed files, the installer and the provisioning script onto k2-feed"
    if [ -n "$K2RX_DEFERRED" ]; then
        # A feed never moves to a version with a deferred leg: its manifests
        # lack those platforms' entries (Kessel Steward 12-09).
        echo "  ⚠ k2-feed NOT moved: ${VERSION} has deferred legs (${K2RX_DEFERRED}); it moves once every leg is done."
    elif k2rh_on; then
        # Held: no k2-feed call at all (another brand's would change nothing).
        if [ "$RELEASE_BRAND_ID" = k2 ]; then
            k2rh_held "the K2 update feed: k2-feed is not moved to ${VERSION}"
        else
            echo "  (k2-feed is K2's feed, not brand ${RELEASE_BRAND_ID}'s: nothing to hold)"
        fi
    elif [ "$RELEASE_BRAND_ID" = k2 ] && [ -n "$(k2_step105_unsigned)" ]; then
        K2_FEED_FAILED=1
        echo "  ✗ k2-feed NOT moved: Step 10.5 did not sign $(k2_step105_unsigned)(above). Sign them (the commands in the summary), then: bash scripts/k2-feed.sh publish ${VERSION} --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh" >&2
    elif ! bash "$PROJECT_DIR/scripts/k2-feed.sh" publish "${VERSION}" --repo "$RELEASE_REPO" --installer "$PROJECT_DIR/scripts/install-daemon.sh" --provision "$PROJECT_DIR/scripts/provision-k2-server.sh"; then
        K2_FEED_FAILED=1
        echo "  ✗ K2's feed NOT updated: 0.46.20 and later K2 installs don't see ${VERSION} — re-run: bash scripts/k2-feed.sh publish ${VERSION} --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh" >&2
    fi
    _rt_end 10.65:feed "${K2_FEED_FAILED:+fail}"
    _rt_start 10.65:latest "releases/latest still names the last K2 release"
    if k2rl_maintenance && [ "${K2_RELEASE_MAKE_LATEST:-}" != 1 ]; then
        # A maintenance release that isn't Latest: releases/latest must not
        # have moved (k2-feed.sh latest would want it to name the feed's
        # version, which a brand-k2 maintenance release deliberately isn't).
        k2rl_latest_unchanged "$RELEASE_REPO" || K2_LATEST_FAILED=1
        if [ "$RELEASE_BRAND_ID" != k2 ] && ! bash "$PROJECT_DIR/scripts/k2-feed.sh" latest --repo "$RELEASE_REPO"; then
            K2_LATEST_FAILED=1
        fi
    elif ! bash "$PROJECT_DIR/scripts/k2-feed.sh" latest --repo "$RELEASE_REPO"; then
        K2_LATEST_FAILED=1
        echo "  ✗ releases/latest is not the K2 feed's K2 release (above): installs before 0.46.20 read it — fix it, then: bash scripts/k2-feed.sh latest" >&2
    fi
    _rt_end 10.65:latest "${K2_LATEST_FAILED:+fail}"
fi

# What isn't green after Steps 10–10.65 (space-separated): Step 10.8 holds
# release-complete.json on any of it, and a held run records it (promote
# writes release-complete.json only when it is empty).
k2_release_not_green() {
    printf '%s ' ${VERIFY_FAILED:+manifests} ${WIN_PATCH_FAILED:+windows} ${U2_VERIFY_FAILED:+signatures} \
        ${DAEMON_SIGN_FAILED:+linux-daemons} ${ROOT_HELPER_SIGN_FAILED:+root-helper} ${K2_NODE_SIGN_FAILED:+k2-node} \
        ${APP_ENGINE_SIGN_FAILED:+app-engine} ${LINUX_SUMS_FAILED:+linux-sums} ${ARCH_PKG_FAILED:+arch} ${ARCH_PKG_PENDING:+arch-pending} \
        ${K2_LATEST_FAILED:+releases-latest}
}

# k5_beta_feed_rc: Step 10.8 for a release candidate (always held): the
# beta feed (k5-beta-feed) is the one feed it moves, and only from a run that
# is green with every Linux file signed (a dry run says what it would do).
k5_beta_feed_rc() {
    local not_green unsigned
    if [ "${K2_BETA_FEED:-1}" = 0 ]; then
        k2rh_held "the beta feed: k5-beta-feed is not moved to ${VERSION} (K2_BETA_FEED=0; by hand: bash scripts/k5-feed.sh beta ${VERSION})"
        return 0
    fi
    if k2dry_on; then
        k2dry_would "bash scripts/k5-feed.sh beta ${VERSION} --repo ${RELEASE_REPO} (the k5-beta-feed tag: the rc's own manifests, for installs with Get beta updates on; nothing else moves)"
        return 0
    fi
    unsigned="$(k2_step105_unsigned)"
    not_green="$(k2_release_not_green)"
    if [ -n "$unsigned" ]; then
        K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }k5-beta-feed not moved (Step 10.5 did not sign ${unsigned% })"
        echo "  ✗ the beta feed (k5-beta-feed) NOT moved: Step 10.5 did not sign ${unsigned}(above). Sign them, then: bash scripts/k5-feed.sh beta ${VERSION}" >&2
    elif [ -n "${not_green// /}" ]; then
        K5_BETA_NOT_MOVED="not green: ${not_green% }"
        echo "  the beta feed (k5-beta-feed) NOT moved: the run is not green (${not_green% }); when fixed: bash scripts/k5-feed.sh beta ${VERSION}"
    else
        echo "Step 10.8: the beta feed: ${VERSION} onto k5-beta-feed (nothing else moves for a release candidate)..."
        bash "$PROJECT_DIR/scripts/k5-feed.sh" beta "${VERSION}" --repo "$RELEASE_REPO" \
            || K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }k5-beta-feed"
    fi
}

# ── Step 10.8: K5's own feeds (brand k5 only) ──
# dl.k5.dev (every file write-once, then the pointers, every file read back
# over its public URL), the GitHub fallback tag k5-feed (never Latest), and
# last release-complete.json, the partner train's trigger, only when every
# step before it is green. The pointers wait for K2's successor note (live
# and shown, k2-successor.sh live): until then k5-feed.sh exits 4 and the
# pointers and the fallback are held, not failed (release-complete.json is
# still written when all else is green). K5_DL_TOKEN_FILE: the k5 feed's upload token
# (vault). After k5-feed moves, the beta feed (k5-beta-feed: the release's own
# manifests, for installs with "Get beta updates" on) moves too, so beta
# users move onto the release. A release candidate (always held) moves the
# beta feed ONLY, when the run is green and Step 10.5 signed every file;
# a held release moves nothing here (promote does it). K2_BETA_FEED=0 skips
# the beta feed. Re-run by hand:
#   bash scripts/k5-feed.sh dl ${VERSION}; bash scripts/k5-feed.sh github ${VERSION}
#   bash scripts/k5-feed.sh beta ${VERSION}
#   bash scripts/k5-feed.sh complete ${VERSION} --commit <the ${TAG} commit>
if [ "$RELEASE_BRAND_ID" = k5 ]; then
    k2dry_step 10.8 "K5 feeds: dl.k5.dev, the GitHub fallback, release-complete.json"
    _rt_step 10.8 "K5 feeds: dl.k5.dev, the GitHub fallback, release-complete.json"
    echo ""
    if k2rh_on; then
        echo "Step 10.8: K5's feeds HELD (K2_RELEASE_HOLD=1)..."
        if k2rc_is_rc "$VERSION"; then
            k2rh_held "K5's feeds: no file or pointer on dl.k5.dev, the k5-feed tag and release-complete.json are not touched (a release candidate moves only the beta feed)"
            k5_beta_feed_rc
        else
            k2rh_held "K5's feeds: no file or pointer on dl.k5.dev, the k5-feed tag, the beta feed (k5-beta-feed) and release-complete.json are not touched"
        fi
    elif k2dry_on; then
        echo "Step 10.8: [dry] K5's feeds; nothing is uploaded..."
        [ -z "$K2RX_DEFERRED" ] || echo "  ⚠ [dry] ${VERSION} has deferred legs (${K2RX_DEFERRED}): dl uploads the versioned files only and exits 5 (no pointer moves); github and release-complete.json are skipped."
        k2dry_would "bash scripts/k5-feed.sh dl ${VERSION} --repo ${RELEASE_REPO} (every file write-once on dl.k5.dev, then the pointers only once K2's successor note is live and shown, else held; every file read back over its public URL)"
        k2dry_would "bash scripts/k5-feed.sh github ${VERSION} --repo ${RELEASE_REPO} (the k5-feed fallback tag: a prerelease, never Latest)"
        if [ "${K2_BETA_FEED:-1}" = 0 ]; then
            echo "  [dry] the beta feed (k5-beta-feed) is skipped: K2_BETA_FEED=0"
        else
            k2dry_would "bash scripts/k5-feed.sh beta ${VERSION} --repo ${RELEASE_REPO} (the k5-beta-feed tag, after k5-feed: beta users move onto ${VERSION})"
        fi
        k2dry_would "bash scripts/k5-feed.sh complete ${VERSION} --commit <the ${TAG} commit> --repo ${RELEASE_REPO} (release-complete.json, last, when all is green)"
    else
        echo "Step 10.8: K5's feeds: dl.k5.dev, the GitHub fallback, release-complete.json..."
        # Release order: k5-feed.sh moves no pointer before K2's successor
        # note is live and shown (exit 4: the files are up, nothing
        # discoverable moved). Held: the GitHub fallback (a copy of the
        # pointers) waits too; after the note, re-run both by hand. Held is
        # not a failure: release-complete.json (the partner train's trigger,
        # not a K5 download) is still written when all else is green.
        _k5_rc=0
        if [ -n "$(k2_step105_unsigned)" ]; then
            # Nothing goes to dl.k5.dev (write-once) or k5-feed with an
            # unsigned Linux file: fail closed; the feeds move by hand once
            # every file is signed.
            _k5_rc=-1
            K5_FEEDS_FAILED="dl.k5.dev + k5-feed not moved (Step 10.5 did not sign $(k2_step105_unsigned | sed 's/ $//'))"
            echo "  ✗ dl.k5.dev and k5-feed NOT moved: Step 10.5 did not sign $(k2_step105_unsigned)(above). Sign them, then: bash scripts/k5-feed.sh dl ${VERSION} && bash scripts/k5-feed.sh github ${VERSION}" >&2
        else
            bash "$PROJECT_DIR/scripts/k5-feed.sh" dl "${VERSION}" --repo "$RELEASE_REPO" || _k5_rc=$?
        fi
        if [ "$_k5_rc" -eq -1 ]; then
            :
        elif [ "$_k5_rc" -eq 5 ]; then
            # Deferred legs (scripts/release-exceptions.tsv): the versioned
            # files are up, no pointer moved, so every K5 install keeps
            # reading the previous manifests (an Intel K5 would show an
            # error on a latest.json without darwin-x86_64; a Linux daemon
            # would be told of a version with no build for it).
            K5_FEEDS_DEFERRED=1
        elif [ "$_k5_rc" -eq 4 ]; then
            K5_FEEDS_HELD=1
        else
            [ "$_k5_rc" -eq 0 ] || K5_FEEDS_FAILED="dl.k5.dev"
            if bash "$PROJECT_DIR/scripts/k5-feed.sh" github "${VERSION}" --repo "$RELEASE_REPO"; then
                # Beta users move onto the release with everyone else.
                if [ "${K2_BETA_FEED:-1}" = 0 ]; then
                    K5_BETA_NOT_MOVED="K2_BETA_FEED=0"
                    echo "  the beta feed (k5-beta-feed) NOT moved: K2_BETA_FEED=0"
                else
                    bash "$PROJECT_DIR/scripts/k5-feed.sh" beta "${VERSION}" --repo "$RELEASE_REPO" || K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }k5-beta-feed"
                fi
            else
                K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }k5-feed"
            fi
        fi
    fi
    if ! k2dry_on && ! k2rh_on; then
        _k5_hold="$(k2_release_not_green)${K5_FEEDS_FAILED:+feeds }"
        if [ -n "$K2RX_DEFERRED" ]; then
            # The partner train starts only on a release with every leg.
            echo "  release-complete.json NOT written: ${VERSION} has deferred legs (${K2RX_DEFERRED}); it is written when the last leg is added."
        elif [ -z "${_k5_hold// /}" ]; then
            bash "$PROJECT_DIR/scripts/k5-feed.sh" complete "${VERSION}" --commit "$(git rev-parse "${TAG}^{commit}")" --repo "$RELEASE_REPO" \
                || K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }release-complete.json"
        else
            echo "  release-complete.json NOT written (not green: ${_k5_hold% }); the partner train waits. When fixed: bash scripts/k5-feed.sh complete ${VERSION} --commit \$(git rev-parse ${TAG}^{commit})"
            K5_FEEDS_FAILED="${K5_FEEDS_FAILED:+$K5_FEEDS_FAILED, }release-complete.json held"
        fi
    fi
fi

k2dry_step 10.7 "Shadow report / compute audit"
_rt_step 10.7 "Shadow report / compute audit"
k2_shadow_report

# ── Step 10.9: the hold record (K2_RELEASE_HOLD=1 only) ──
# What promote checks the release against, and what it publishes from:
# scripts/lib/release-hold.sh (k2rh_record).
if k2rh_on; then
    k2dry_step 10.9 "Hold record"
    _rt_step 10.9 "Hold record"
    if ! k2rh_record "$(k2_release_not_green)"; then
        K2RH_RECORD_FAILED=1
        echo "  ✗ the hold record was not written (above)." >&2
        if k2dry_on; then k2dry_fail "the hold record was not written"; fi
    fi
fi

echo ""
echo "═══════════════════════════════════════════════════"
if k2dry_on; then
echo "  Dry release ${TAG} (rehearsal) finished: nothing was published. The summary follows."
elif k2rh_on; then
echo "  Release ${TAG} built, signed, notarized and uploaded: HELD, not live (summary below)."
else
echo "  Release ${TAG} complete!"
echo "  https://github.com/${RELEASE_REPO}/releases/tag/${TAG}"
fi
[ -n "$VERIFY_FAILED" ] && echo "  ⚠  UPDATER MANIFEST CHECK FAILED — see Step 10 above (updater may 'Could not fetch a valid release JSON' until it clears)"
[ -n "$WIN_PATCH_FAILED" ] && echo "  ⚠  WINDOWS latest.json NOT PATCHED — bash scripts/windows-patch-latest-json.sh ${VERSION} dist-windows/${K2RN_SETUP_EXE}"
[ -n "$U2_VERIFY_FAILED" ] && echo "  ⚠  U2 OR U1 SIGNATURES MISSING OR BAD IN THE PUBLISHED MANIFESTS — some installs can't update (Step 10)"
[ -n "$DAEMON_SIGN_FAILED" ] && echo "  ⚠  LINUX DAEMONS NOT SIGNED — bash scripts/sign-daemon.sh ${DAEMON_SIGN_ARGS[*]}"
[ -n "$ROOT_HELPER_SIGN_FAILED" ] && echo "  ⚠  ROOT HELPER NOT SIGNED — $(k2_root_key_rerun sign-root-helper.sh)"
[ -n "$K2_NODE_SIGN_FAILED" ] && echo "  ⚠  K2-NODE NOT SIGNED — $(k2_root_key_rerun sign-k2-node.sh)"
[ -n "$APP_ENGINE_SIGN_FAILED" ] && echo "  ⚠  K2-APP-ENGINE NOT SIGNED — $(k2_root_key_rerun sign-app-engine.sh)"
[ -n "$K2_FEED_FAILED" ] && echo "  ⚠  K2 UPDATE FEED NOT UPDATED (k2-feed): 0.46.20+ installs don't see ${VERSION} — bash scripts/k2-feed.sh publish ${VERSION} --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh"
[ -n "$K5_FEEDS_FAILED" ] && echo "  ⚠  K5 FEEDS NOT COMPLETE ($K5_FEEDS_FAILED) — see Step 10.8; bash scripts/k5-feed.sh dl|github|beta|complete ${VERSION}"
[ -n "$K5_BETA_NOT_MOVED" ] && echo "  ⏸  THE BETA FEED (k5-beta-feed) DID NOT MOVE TO ${VERSION} ($K5_BETA_NOT_MOVED) — when ready: bash scripts/k5-feed.sh beta ${VERSION}"
[ -n "$K5_FEEDS_HELD" ] && echo "  ⏸  K5 FEEDS HELD FOR K2'S SUCCESSOR NOTE: ${VERSION}'s files are on dl.k5.dev, its pointers and k5-feed did not move (K5's download never goes live before the note). Publish the note (runbook 4.1/4.2), let its notBefore pass, then: bash scripts/k5-feed.sh dl ${VERSION} && bash scripts/k5-feed.sh github ${VERSION}"
[ -n "$K2_LATEST_FAILED" ] && echo "  ⚠  RELEASES/LATEST IS NOT THE LAST K2 RELEASE — installs before 0.46.20 read it; see Step 10.65, then: bash scripts/k2-feed.sh latest"
[ -n "$LINUX_SUMS_FAILED" ] && echo "  ⚠  LINUX SHA256SUMS INCOMPLETE — bash scripts/linux-sums.sh check ${VERSION} --wait-min 60"
[ -n "$ARCH_PKG_FAILED" ] && echo "  ⚠  ARCH PACKAGE NOT PUBLISHED, THE ARCH BUILD FAILED (the release itself is live; Step 10.6 above has the re-run) — ${ARCH_PKG_RUN_URL}"
[ -n "${ARCH_PKG_PENDING:-}" ] && echo "  …  Arch package still building on k2-arch (not waited for): bash scripts/linux-sums.sh check ${VERSION} --wait-min 60"
[ -n "$K2_COMPUTE_FELL_BACK" ] && echo "  ⚠  K2 COMPUTE FELL BACK TO GITHUB — ${K2_COMPUTE_FELL_BACK}"
[ -n "${K2_INTEL_COMPUTE_FELL_BACK:-}" ] && echo "  ⚠  THE INTEL MAC APP WAS BUILT ON THIS MAC, NOT ON COMPUTE — ${K2_INTEL_COMPUTE_FELL_BACK}"
[ -n "$K5_FEEDS_DEFERRED" ] && echo "  ⏸  K5 FEEDS HELD FOR THE DEFERRED LEGS: ${VERSION}'s files are on dl.k5.dev; latest.json, daemon-latest.json, k5-feed and release-complete.json did not move."
k2_dmg_plain_summary "${K2RN_DMG}" "${K2RN_DMG_X64:-}"
# Deferred legs (scripts/release-exceptions.tsv): said again, last.
if [ "$K2RN_INTEL_DEFERRED" = 1 ]; then echo "  ⚠ NO INTEL MAC APP for ${VERSION} (exception file)"; fi
if [ "$K2RN_LINUX_DEFERRED" = 1 ]; then echo "  ⚠ NO LINUX BUILDS for ${VERSION} (exception file): LINUX DAEMONS NOT SIGNED (none built)"; fi
if [ -n "$K2RX_DEFERRED" ]; then echo "  ⚠ DEFERRED: ${K2RX_DEFERRED} — run ${K2_DEFERRED_ADD_CMD} to add them"; fi
# Held (K2_RELEASE_HOLD=1): what is published, what is held, the promote command.
if k2rh_on; then k2rh_summary; fi
echo "═══════════════════════════════════════════════════"
# Dry run: a failed check ends it DRY_EXIT=1 (the EXIT trap prints the summary).
if k2dry_on && k2dry_failed; then exit 1; fi
[ -z "$K2RH_RECORD_FAILED" ] && [ -z "$VERIFY_FAILED" ] && [ -z "$WIN_PATCH_FAILED" ] && [ -z "$U2_VERIFY_FAILED" ] && [ -z "$DAEMON_SIGN_FAILED" ] && [ -z "$ROOT_HELPER_SIGN_FAILED" ] && [ -z "$K2_NODE_SIGN_FAILED" ] && [ -z "$APP_ENGINE_SIGN_FAILED" ] && [ -z "$LINUX_SUMS_FAILED" ] && [ -z "$ARCH_PKG_FAILED" ] && [ -z "$K2_FEED_FAILED" ] && [ -z "$K2_LATEST_FAILED" ] && [ -z "$K5_FEEDS_FAILED" ] || exit 1
