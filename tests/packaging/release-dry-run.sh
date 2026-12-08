#!/usr/bin/env bash
# release.sh --dry-run (scripts/lib/release-dry.sh), run end to end on a
# fixture repo with every external command stubbed: git push / tag, gh,
# curl, aws, ssh, scp, sudo, osascript, minisign, k2, cargo, bun, codesign,
# xcrun (notarytool, stapler), hdiutil; and release.sh's helper scripts and
# libraries (signers, gates, compute, Windows, R2) as stand-ins that log.
#
# Asserts:
#  - a full rehearsal runs every non-publishing step (gates, bump, build,
#    Developer ID signing, notarization, VM smoke, compute stage, Windows,
#    manifests) and ends DRY_EXIT=0 with a per-step summary;
#  - no publishing stand-in is ever called (git push/tag, gh release/
#    variable set, curl, the sign-* scripts' signing modes, k2sign sign /
#    compute-evidence / approval, windows-patch-latest-json, the R2 upload
#    without --dry-run, the Step 10.6 GitHub check), and each publishing
#    step prints its "[dry] would: ..." line instead;
#  - the source checkout is untouched (HEAD, refs, status, version files),
#    no tag is made, and its uncommitted + untracked files are rehearsed in
#    the scratch worktree, where the version is bumped;
#  - the release lock is held during the run and released after, also when
#    a step fails (the summary then names the step FAIL, DRY_EXIT != 0);
#  - the names come from the brand (scripts/lib/release-names.sh): under
#    brand k2 the assets, the signing approval's list, the notarizations,
#    staples, codesigns and the DMG are exactly the old release.sh's
#    (fixtures/release-names-k2, taken from it); a K5 brand with its own id
#    gets K5's (fixtures/release-names-k5) and is refused while it carries
#    dev.k2.app, for a real run without K2_RELEASE_ALLOW_BRAND, or when
#    the built app has another bundle id (the Windows build names the
#    brand's setup since the Windows lane's E1, so that is not refused);
#  - the guard catches a publishing git/gh/curl call that has no dry branch;
#  - outside a dry run the guard functions don't exist; a dry run refuses
#    to run anywhere but its scratch tree.
#
# release.sh is macOS-only (BSD sed -i '', ditto), so this test is too.
# Run with: bash tests/packaging/release-dry-run.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

if [ "$(uname -s)" != Darwin ]; then
    echo "FAIL: release.sh (and so this test) runs on macOS only (BSD sed -i '', ditto)." >&2
    exit 1
fi

# The test process only: no K2_* from the calling shell reaches release.sh.
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
REAL_GIT="$(command -v git)"
work="$(mktemp -d -t k2-release-dry-test)"
work="$(cd "$work" && pwd -P)"
V=0.46.98
trap 'rm -rf "$work" "/tmp/K2_${V}.zip" "/tmp/k2-node-macos-aarch64_${V}.zip"' EXIT
src="$work/src"
stub="$work/stub"
T_LOG="$work/log"
mkdir -p "$src" "$stub" "$T_LOG" "$work/home"
: > "$T_LOG/forbidden.log"
: > "$T_LOG/check.log"
export T_LOG REAL_GIT
export HOME="$work/home"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_NOSYSTEM=1

# ── Stubs on PATH and the fixture repository ──
# shellcheck source=tests/packaging/fixtures/release-dry-fixture.sh
source "$ROOT/tests/packaging/fixtures/release-dry-fixture.sh"
k2_release_dry_fixture

snapshot() { # what must not change in the source checkout
    {
        "$REAL_GIT" -C "$src" rev-parse HEAD
        "$REAL_GIT" -C "$src" for-each-ref
        "$REAL_GIT" -C "$src" status --porcelain --untracked-files=all
        "$REAL_GIT" -C "$src" stash list
        shasum package.json src-tauri/tauri.conf.json cli/k2 cli/src/prelude.sh Cargo.lock WHATS_NEW.md \
            src-tauri/Cargo.toml crates/*/Cargo.toml NOTICE.md resources/THIRD-PARTY-NOTICES.md
    } 2>&1
}
before="$(cd "$src" && snapshot)"

export PATH="$stub:$PATH"
export K2_RELEASE_LOCK="$work/k2-release.lock"
export K2_RELEASE_NODE_BIN="$work/no-k2-node"
export K2_RELEASE_DRY_ROOT="$work/dry"
tree="$work/dry/tree"

echo "A full rehearsal (compute mode, k2sign, Windows):"
set +e
(cd "$src" && bash scripts/release.sh --dry-run "$V") > "$work/run1.out" 2>&1
rc=$?
set -e
out="$(cat "$work/run1.out")"
has() { grep -qF -- "$1" "$work/run1.out"; }
check '[ "$rc" = 0 ]' "the rehearsal exits 0" "rc=$rc; tail: $(tail -30 "$work/run1.out")"
check 'has "DRY_EXIT=0"' "it ends with DRY_EXIT=0"
check '[ ! -s "$T_LOG/forbidden.log" ]' "no publishing stand-in was called" "$(cat "$T_LOG/forbidden.log")"
check '! has "GUARD"' "every publishing line has its own dry branch (the guard never fired)" "$(grep GUARD "$work/run1.out")"
for w in \
    "[dry] would: git push origin HEAD:main" \
    "[dry] would: git tag -fa v$V" \
    "[dry] would: git push origin refs/tags/v$V --force" \
    "[dry] would: gh release create v$V" \
    "[dry] would: gh variable set LINUX_BUILDS -b compute" \
    "[dry] would: gh release upload v$V" \
    "[dry] would: bash scripts/windows-patch-latest-json.sh $V" \
    "[dry] would: bash scripts/publish-web-bundles.sh $V" \
    "[dry] would: bash scripts/sign-daemon.sh $V --from-dir" \
    "[dry] would: bash scripts/sign-root-helper.sh $V" \
    "[dry] would: bash scripts/k2-feed.sh publish $V --repo Alakazam-211/K2 --installer scripts/install-daemon.sh --provision scripts/provision-k2-server.sh" \
    "[dry] would: bash scripts/k2-feed.sh latest --repo Alakazam-211/K2" \
    "[dry] would: register the evidence with the signing user" \
    "[dry] would: fetch v1.8.1 from https://github.com/libgit2/libgit2.git, check commit 36f7e21ad757a3dacc58cf7944329da6bc1d6e96, git archive it as libgit2-1.8.1-source.tar.gz (tar sha256 pinned) and attach it to v$V" \
    "[dry] would: download libgit2-sys-0.17.0-1.8.1.crate" \
    "[dry] skipped: the signing approval" \
    "[dry] skipped: update-key signature u1 of K2.app.tar.gz"; do
    check 'has "$w"' "prints: $w"
done
ran="$(cat "$T_LOG/ran.log")"
for r in rust-pin "sign-daemon --preflight" gates "sign-root-helper --preflight" "sign-k2-node --preflight" \
    "sign-app-engine --preflight" linux-gate compute-init compute-submit build standalone-start "vm-smoke $V" \
    "publish-web $V --skip-if-no-creds --dry-run" "windows " "check-daemon-asset" "oauth-check" "sign-k2-node --check" \
    "sign-app-engine --check" "evidence-bundle" "served-zones-check"; do
    check 'printf "%s\n" "$ran" | grep -qF -- "$r"' "ran for real: $r"
done
check 'grep -q "cargo test -p k2-release-keys" "$T_LOG/cargo.log"' "ran for real: the key copies test (Step 0.45)"
check 'grep -q "codesign --force --options runtime --timestamp" "$T_LOG/codesign.log"' "ran for real: Developer ID signing (Step 3)"
check '[ "$(grep -c "notarytool submit" "$T_LOG/xcrun.log")" = 3 ] && grep -q "stapler staple" "$T_LOG/xcrun.log"' \
    "ran for real: three notarizations and the staples" "$(cat "$T_LOG/xcrun.log")"
check 'grep -q "bun install --frozen-lockfile (in $tree)" "$T_LOG/bun.log"' "bun install --frozen-lockfile ran in the scratch tree" "$(cat "$T_LOG/bun.log")"
check 'grep -qx "k2sign compute-rehearse" "$T_LOG/k2sign.log" && grep -qx "k2sign status" "$T_LOG/k2sign.log"' \
    "the signer was asked only read-only things (status, compute-pins, compute-rehearse, check)" "$(cat "$T_LOG/k2sign.log")"
check '! grep -qvE "^k2sign (status|compute-pins|compute-rehearse|check)$" "$T_LOG/k2sign.log"' "and nothing else" "$(cat "$T_LOG/k2sign.log")"
# Steward ask 12-07: every file the real run would update-sign goes through
# the signer's evidence check (k2sign check), unsigned, with the asset list
# the approval would carry, and the bytes the real run would sign.
SIGNLIST="$(tr '\n' ' ' < "$(ls -d "$work/dry/runs/$V-"* | head -1)/sign-assets.txt" | sed 's/ $//')"
for sa in "u1 K2.app.tar.gz" "u2 K2.app.tar.gz" "u1 k2-daemon-macos-aarch64" "u2 k2-daemon-macos-aarch64"; do
    check 'grep -qF "${sa% *} ${sa#* } $V $SIGNLIST sha=" "$T_LOG/check.log"' "the signer's evidence check ran on $sa, with the approval's asset list" "$(cat "$T_LOG/check.log")"
    check 'has "✓ ${sa#* } (${sa% *}): the signer'"'"'s evidence check passed"' "…and the rehearsal says it passed ($sa)"
done
mdsha="$(shasum -a 256 "$tree/target/release/daemon-dist/k2-daemon-macos-aarch64" | cut -d' ' -f1)"
check 'grep -qF "u2 k2-daemon-macos-aarch64 $V $SIGNLIST sha=$mdsha" "$T_LOG/check.log"' "…on the very bytes Step 8.5 would sign"
check '[ "$(grep -c . "$T_LOG/check.log")" = 4 ]' "and only those four (no Linux file: compute-rehearse covers them)" "$(cat "$T_LOG/check.log")"
check '! grep -qE "^gh (release|variable set|workflow|secret)" "$T_LOG/gh.log"' "gh: reads only" "$(cat "$T_LOG/gh.log")"

after="$(cd "$src" && snapshot)"
check '[ "$before" = "$after" ]' "the source checkout is untouched (HEAD, refs, status, version files)" "$(diff <(echo "$before") <(echo "$after"))"
check '[ -z "$("$REAL_GIT" -C "$src" tag -l)" ]' "no tag was made"
check '[ ! -e "$K2_RELEASE_LOCK" ] && grep -q "^pid=" "$T_LOG/lock-during-run"' "the release lock was held during the run and released after"
check '[ "$("$REAL_GIT" -C "$tree" rev-parse HEAD)" = "$("$REAL_GIT" -C "$src" rev-parse HEAD)" ]' "the scratch tree's HEAD stays at the base (no commit on it)"
check 'grep -q "\"version\": \"$V\"" "$tree/package.json" && grep -qx "K2_CLI_VERSION=\"$V\"" "$tree/cli/k2" && grep -qx "version = \"$V\"" "$tree/crates/k2-daemon/Cargo.toml"' \
    "the version is bumped in the scratch tree"
# Every crate in the lockstep list (Step 1), k2-client too (it sat at 0.46.2
# while the others moved).
for c in src-tauri crates/k2-core crates/k2-daemon crates/k2-menubar crates/k2-client; do
    check 'grep -qx "version = \"$V\"" "$tree/$c/Cargo.toml"' "Step 1 bumps $c/Cargo.toml"
done
check 'grep -qF "/K2/blob/v$V/crates/k2-vault/data/public_suffix_list.dat" "$tree/resources/THIRD-PARTY-NOTICES.md" && grep -qF "/K2/tree/v$V/resources/notices/x.json" "$tree/NOTICE.md" && grep -qF "/K2/tree/v$V/resources/notices/x.json" "$tree/resources/THIRD-PARTY-NOTICES.md" && ! grep -qF /v0.0.1/ "$tree/NOTICE.md" "$tree/resources/THIRD-PARTY-NOTICES.md"' \
    "Step 1 moves the notices' links to K2's source to v$V (NOTICE.md and its copy)"
check '[ -f "$tree/notes/untracked.txt" ] && grep -q "A line still being written." "$tree/WHATS_NEW.md"' \
    "the source's untracked and uncommitted files are rehearsed"
check '[ -L "$tree/.env" ] && [ -f "$tree/src-tauri/binaries/frpc-aarch64-apple-darwin" ]' ".env is linked and src-tauri/binaries copied into the scratch tree"
wc="$(grep "^windows " "$T_LOG/ran.log" | awk '{print $2}' || true)"
check '[ -n "$wc" ] && [ "$("$REAL_GIT" -C "$src" show "$wc:package.json" | grep -c "\"version\": \"$V\"")" = 1 ] && [ -z "$("$REAL_GIT" -C "$src" for-each-ref --points-at "$wc")" ]' \
    "Windows built the dry release commit (bumped; no ref points at it)"
run="$(ls -d "$work/dry/runs/$V-"* | head -1)"
check '[ -f "$run/summary.txt" ] && grep -q "^DRY_EXIT=0$" "$run/summary.txt"' "the summary is saved in the run dir"
check 'grep -qE "^  8\.9 +pass .*would: 5" "$run/summary.txt" && grep -qE "^  1\.55 +skipped" "$run/summary.txt" && grep -qE "^  4 +pass" "$run/summary.txt"' \
    "the summary has each step's status, time and would count" "$(cat "$run/summary.txt")"
check 'python3 -c "import json,sys; m=json.load(open(sys.argv[1])); e=m[\"platforms\"][\"darwin-aarch64\"]; sys.exit(0 if m[\"version\"]==sys.argv[2] and e[\"signature\"].startswith(\"K2-DRY-RUN-NOT-SIGNED\") else 1)" "$run/latest.json" "$V"' \
    "latest.json is in the run dir, with a placeholder where the signature goes"
check 'grep -q "\"notes\"" "$run/daemon-latest.json"' "daemon-latest.json is in the run dir"
check 'has "✓ latest.json and daemon-latest.json"' "the manifests as written are checked (Step 10)"
check 'has "✓ the signing user'"'"'s compute-rehearse passed"' "the signer's compute rehearsal ran (Step 10.5)"
check 'has "✓ the staged deb/rpm/AppImage match SHA256SUMS-linux-x86_64.txt"' "the staged Linux packages are checked against their sums (Step 10.6)"
check 'has "Release lock kept"' "the scratch run keeps the lock the source run took (same pid)"
# 0.46.20: K2's own release may be Latest; the feed step checked this tree's
# manifests and installer for real (scripts/k2-feed.sh local).
check '! grep -F "[dry] would: gh release" "$work/run1.out" | grep -q -- "--latest=false"' "brand k2: no --latest=false on its release" "$(grep -F "[dry] would: gh release" "$work/run1.out")"
check 'has "k2-feed: the files in "' "Step 10.65 checked the manifests, the installer and the provisioning script (k2-feed.sh local)" "$(grep -n "10.65" "$work/run1.out")"

# The brand-k2 run's signings, notarizations and DMG, kept before the other
# runs below add theirs (the goldens further down compare these).
for l in xcrun codesign hdiutil; do cp "$T_LOG/$l.log" "$work/$l.k2run.log"; done
echo "0.46.20: release.sh's own GitHub release commands (not run in a rehearsal):"
# Every gh release create/edit release.sh runs carries GH_LATEST_FLAG
# (continuation lines joined), and the live Step 10.65 runs publish (with
# the installer) and latest.
unflagged() {
    awk '/^[[:space:]]*gh release (create|edit) /{ l = $0; while (l ~ /\\$/) { getline n; l = l n }; if (l !~ /GH_LATEST_FLAG\[@\]/) print l }' "$ROOT/scripts/release.sh"
}
check '[ "$(grep -cE "^[[:space:]]*gh release (create|edit) " "$ROOT/scripts/release.sh")" -ge 2 ] && [ -z "$(unflagged)" ]' \
    "every gh release create and edit carries GH_LATEST_FLAG" "$(unflagged)"
check 'grep -qF "GH_LATEST_FLAG=(--latest=false)" "$ROOT/scripts/release.sh" && grep -qF "[ \"\$RELEASE_BRAND_ID\" = k2 ] || GH_LATEST_FLAG=(--latest=false)" "$ROOT/scripts/release.sh"' \
    "GH_LATEST_FLAG is --latest=false for every brand but k2"
check 'grep -qF "scripts/k2-feed.sh\" publish \"\${VERSION}\" --repo \"\$RELEASE_REPO\" --installer \"\$PROJECT_DIR/scripts/install-daemon.sh\" --provision \"\$PROJECT_DIR/scripts/provision-k2-server.sh\"" "$ROOT/scripts/release.sh" && grep -qF "scripts/k2-feed.sh\" latest --repo \"\$RELEASE_REPO\"" "$ROOT/scripts/release.sh"' \
    "the live Step 10.65 publishes with the installer and the provisioning script, then checks releases/latest"

echo "0.46.20: another brand's release (brand k5) is never the repo's Latest:"
: > "$T_LOG/forbidden.log"; : > "$T_LOG/check.log"
set +e
# Windows left out: brand k5's Windows setup is still K2-named until E1
# lands, and release-names refuses it (the Windows notes edit's
# --latest=false is checked in the source above: every gh release edit
# carries GH_LATEST_FLAG).
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 bash scripts/release.sh --dry-run "$V") > "$work/run5.out" 2>&1
set -e
check 'grep -qF -- "[dry] would: gh release create v$V" "$work/run5.out" && grep -F -- "[dry] would: gh release create v$V" "$work/run5.out" | grep -q -- "--latest=false (a LIVE release, brand k5)"' \
    "brand k5: gh release create carries --latest=false" "$(grep -F "[dry] would: gh release" "$work/run5.out")"
check '! grep -qF "k2-feed.sh publish" "$work/run5.out" && grep -qF "[dry] would: bash scripts/k2-feed.sh latest" "$work/run5.out"' \
    "brand k5: never writes the K2 feed, still checks releases/latest" "$(grep -n "k2-feed" "$work/run5.out")"
check '[ ! -s "$T_LOG/forbidden.log" ]' "brand k5: nothing publishing was called" "$(cat "$T_LOG/forbidden.log")"
for sa in "u2 K5.app.tar.gz" "u2 k2-daemon-macos-aarch64" "u2 k2-daemon-macos-x86_64" "u2 K5_${V}_aarch64.dmg" "u2 K5_${V}_x64.dmg"; do
    check 'grep -qF "$sa $V " "$T_LOG/check.log"' "brand k5: the signer's evidence check ran on $sa (the disk images too: Step 9 signs them)" "$(cat "$T_LOG/check.log")"
done

echo "0.46.20: a brand-k2 release of 0.47.0 or above is refused at the start:"
set +e
(cd "$src" && bash scripts/release.sh --dry-run 0.47.0) > "$work/run6.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ] && grep -qF "refusing a K2 release of 0.47.0" "$work/run6.out"' "brand k2, 0.47.0: refused" "rc=$rc; $(tail -8 "$work/run6.out")"
check '! grep -qF "Step 1:" "$work/run6.out"' "refused before Step 1 (no bump, no build)" "$(grep -n "Step 1" "$work/run6.out" | head -3)"
check '[ ! -e "$K2_RELEASE_LOCK" ]' "the lock is released after the refusal"

# The names a release gives its files come from the brand (scripts/lib/
# release-names.sh). Under brand k2 they are exactly the ones release.sh
# spelled out before (the goldens were taken from that release.sh): the
# assets Step 9 uploads, what Step 1.55 asks to sign, what goes to Apple's
# notary and is stapled, what Developer ID signs, and the DMG.
GOLD="$ROOT/tests/packaging/fixtures/release-names-k2"
# norm <log>: the log with this run's folders as <tree>, <work>, <stage>.
norm() { sed -e "s|$tree|<tree>|g" -e "s|$work|<work>|g" -E -e 's/-srcfolder [^ ]+/-srcfolder <stage>/' "$1"; }
same_as() { # <golden> <actual> <what>
    if diff "$1" "$2" > "$work/diff.out"; then pass "$3"; else fail "$3" "$(cat "$work/diff.out")"; fi
}
same_as "$GOLD/release-assets.txt" "$run/release-assets.txt" "brand k2: the release assets (Step 9): exactly today's"
same_as "$GOLD/sign-assets.txt" "$run/sign-assets.txt" "brand k2: the assets the signing approval lists (Step 1.55): exactly today's"
norm "$work/xcrun.k2run.log" > "$work/xcrun.k2"; same_as "$GOLD/xcrun.txt" "$work/xcrun.k2" "brand k2: the notarizations and staples: exactly today's"
norm "$work/codesign.k2run.log" > "$work/codesign.k2"; same_as "$GOLD/codesign.txt" "$work/codesign.k2" "brand k2: the Developer ID signings: exactly today's"
norm "$work/hdiutil.k2run.log" > "$work/hdiutil.k2"; same_as "$GOLD/hdiutil.txt" "$work/hdiutil.k2" "brand k2: the DMG build: exactly today's"
check '! has "Brand k2"' "brand k2 prints no brand line (its output is today's)"

echo "A failing step (notarization refused):"
: > "$T_LOG/forbidden.log"
set +e
(cd "$src" && T_NOTARY_FAIL=1 bash scripts/release.sh --dry-run "$V") > "$work/run2.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ]' "the rehearsal fails" "rc=$rc"
check 'grep -qE "^  4 +FAIL" "$work/run2.out" && grep -qE "^DRY_EXIT=[1-9]" "$work/run2.out"' "the summary names Step 4 FAIL and DRY_EXIT != 0" "$(tail -30 "$work/run2.out")"
check '[ ! -e "$K2_RELEASE_LOCK" ]' "the lock is released after a failure"
check '[ ! -s "$T_LOG/forbidden.log" ]' "nothing publishing was called" "$(cat "$T_LOG/forbidden.log")"
check '[ "$before" = "$(cd "$src" && snapshot)" ]' "the source checkout is still untouched"
check 'grep -q "reset to" "$work/run2.out"' "a second rehearsal reuses (and resets) the scratch tree"

echo "The signer would refuse a file (Steward ask 12-07: caught in the rehearsal, not the real run):"
: > "$T_LOG/forbidden.log"; : > "$T_LOG/check.log"
set +e
(cd "$src" && T_CHECK_REFUSE=k2-daemon-macos-aarch64 bash scripts/release.sh --dry-run "$V") > "$work/run2c.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ] && grep -qE "^  8\.5 +FAIL" "$work/run2c.out" && grep -qE "^DRY_EXIT=[1-9]" "$work/run2c.out"' \
    "the rehearsal fails at Step 8.5 with DRY_EXIT != 0" "rc=$rc; $(tail -30 "$work/run2c.out")"
check 'grep -qF "8.5: the signer would refuse k2-daemon-macos-aarch64 (u2) in the real run: k2sign: refused: the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team TESTTEAM" "$work/run2c.out"' \
    "the summary names the file, the slot and the signer's own reason" "$(grep -n "would refuse" "$work/run2c.out")"
check 'grep -qE "^  (9a|10) +pass" "$work/run2c.out"' "the rehearsal still runs the steps after it" "$(tail -30 "$work/run2c.out")"
check '[ ! -s "$T_LOG/forbidden.log" ]' "nothing publishing was called" "$(cat "$T_LOG/forbidden.log")"

echo "Where the scratch tree goes by default:"
# Under the main checkout's .claude/worktrees/ (ignored there), beside the
# builders' worktrees: inside the workspace K2 Compute ships code from.
set +e
(cd "$src" && unset K2_RELEASE_DRY_ROOT && T_NOTARY_FAIL=1 bash scripts/release.sh --dry-run "$V") > "$work/run3.out" 2>&1
set -e
check '[ -f "$src/.claude/worktrees/release-dry/tree/scripts/release.sh" ] && grep -qF "scratch: $src/.claude/worktrees/release-dry/tree" "$work/run3.out"' \
    "default: <main checkout>/.claude/worktrees/release-dry/tree" "$(head -12 "$work/run3.out")"
check '[ "$before" = "$(cd "$src" && snapshot)" ]' "the source checkout's status is unchanged (the folder is gitignored)"
set +e
(cd "$src" && K2_RELEASE_DRY_ROOT="$src/not-ignored" bash scripts/release.sh --dry-run "$V") > "$work/run4.out" 2>&1
rc=$?
set -e
check '[ "$rc" = 1 ] && grep -q "where git doesn.t ignore it" "$work/run4.out" && [ ! -e "$src/not-ignored" ] && [ ! -e "$K2_RELEASE_LOCK" ]' \
    "a scratch root inside the checkout that git doesn't ignore is refused" "$(cat "$work/run4.out")"

echo "The guard (a publishing command without a dry branch):"
: > "$T_LOG/forbidden.log"
gout="$(cd "$tree" && K2_RELEASE_DRY=1 K2_RELEASE_DRY_RUN_DIR="$work/guard" bash -c '
    set -euo pipefail
    mkdir -p "$K2_RELEASE_DRY_RUN_DIR"; : > "$K2_RELEASE_DRY_RUN_DIR/notes.tsv"
    source scripts/lib/release-dry.sh
    git push origin HEAD:main
    git -C . tag -fa v1 -m x
    git tag -l > /dev/null
    git rev-parse HEAD > /dev/null
    gh release create v1 a.dmg
    gh api -X POST repos/x/y/releases
    gh api repos/x/y -f name=z
    gh variable get LINUX_BUILDS > /dev/null
    curl -T file https://uploads.example.invalid/x
    curl -X PUT https://example.invalid/x
    k2dry_failed && echo FAILED-NOTED' 2>&1)"
check '[ ! -s "$T_LOG/forbidden.log" ]' "the guard caught git push/tag, gh release/api writes and curl uploads before the stand-ins" "$(cat "$T_LOG/forbidden.log")"
check '[ "$(grep -c "GUARD" <<<"$gout")" = 7 ] && grep -q FAILED-NOTED <<<"$gout"' "each is reported and fails the rehearsal" "$gout"
check '[ "$(grep -c "^gh variable get" "$T_LOG/gh.log")" -ge 1 ]' "reads pass through"

echo "Outside a dry run:"
check '[ "$(K2_RELEASE_DRY=0 bash -c "source \"$ROOT/scripts/lib/release-dry.sh\"; type -t git; type -t gh; type -t curl")" = "$(printf "file\nfile\nfile")" ]' \
    "no guard functions: git, gh and curl are the commands themselves"
check '! (cd "$src" && K2_RELEASE_DRY=2 bash scripts/release.sh "$V") > "$work/bad.out" 2>&1 && grep -q "K2_RELEASE_DRY must be 0 or 1" "$work/bad.out"' \
    "K2_RELEASE_DRY other than 0/1 is refused"
: > "$T_LOG/forbidden.log"
set +e
(cd "$src" && K2_RELEASE_DRY=1 K2_RELEASE_DRY_INNER=1 K2_RELEASE_DRY_TREE="$src" K2_RELEASE_DRY_SRC="$src" \
    K2_RELEASE_DRY_RUN_DIR="$work/inner" bash scripts/release.sh "$V") > "$work/inner.out" 2>&1
rc=$?
set -e
check '[ "$rc" = 1 ] && grep -q "runs only in its scratch tree" "$work/inner.out" && [ ! -s "$T_LOG/forbidden.log" ] && [ "$before" = "$(cd "$src" && snapshot)" ]' \
    "a hand-set K2_RELEASE_DRY_INNER can't make the rehearsal run in the real checkout" "$(cat "$work/inner.out")"
check '[ ! -e "$K2_RELEASE_LOCK" ]' "and the lock is released"

echo "Another brand (K5 as a new app: brand/k5 as committed, with its own id dev.k5.app):"
# The fixture's copy of brand/k5 (its own brand folder, so it is ours: a
# copy anywhere else is a partner's and is held to a partner's rules).
check 'grep -qx "bundle_id = \"dev.k5.app\"" "$src/brand/k5/brand.toml" && grep -qx "product = \"K5\"" "$src/brand/k5/brand.toml"' \
    "the test brand is K5 with bundle id dev.k5.app"
for l in xcrun codesign hdiutil; do : > "$T_LOG/$l.log"; done
: > "$T_LOG/forbidden.log"
set +e
# K2_ROSETTA_PROBE=false: this rehearsal is the same on a Mac with or without
# Rosetta (the Intel app's launch check is skipped, loudly).
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_ROSETTA_PROBE=false bash scripts/release.sh --dry-run "$V") > "$work/k5.out" 2>&1
rc=$?
set -e
k5has() { grep -qF -- "$1" "$work/k5.out"; }
check '[ "$rc" = 0 ] && k5has "DRY_EXIT=0"' "a K5 rehearsal runs through (Windows left out)" "rc=$rc; tail: $(tail -30 "$work/k5.out")"
check '[ ! -s "$T_LOG/forbidden.log" ]' "nothing publishing was called" "$(cat "$T_LOG/forbidden.log")"
check 'k5has "Brand k5 (brand/k5): K5.app (dev.k5.app), K5.app.tar.gz, K5_${V}_aarch64.dmg, latest.json"' "it says which brand and names it releases"
krun="$(ls -td "$work/dry/runs/$V-"* | head -1)"
K5GOLD="$ROOT/tests/packaging/fixtures/release-names-k5"
same_as "$K5GOLD/release-assets.txt" "$krun/release-assets.txt" "brand k5: the release assets (K5's app files; the K2 machine names): as in fixtures/release-names-k5"
same_as "$K5GOLD/sign-assets.txt" "$krun/sign-assets.txt" "brand k5: the assets the signing approval lists: as in fixtures/release-names-k5"
check 'k5has "root-helper-copy: wrote brand k5'"'"'s copy (https://dl.k5.dev/k5/releases/download first, the GitHub release Alakazam-211/K2 as the fallback)"' \
    "brand k5: Step 9 attaches its own install-root-helper.sh (dl.k5.dev first, GitHub as the fallback)" "$(grep -n "root-helper-copy" "$work/k5.out")"
check 'k5has "mail-helper-copy: wrote brand k5'"'"'s copy (https://dl.k5.dev/k5/releases/download first, the GitHub release Alakazam-211/K2 as the fallback)"' \
    "brand k5: …and its own install-mail-helper.sh (the same rule)" "$(grep -n "mail-helper-copy" "$work/k5.out")"
norm "$T_LOG/xcrun.log" > "$work/xcrun.k5"; same_as "$K5GOLD/xcrun.txt" "$work/xcrun.k5" "brand k5: the notarizations and staples (K5_<v>.zip, K5.app, the K5 DMG): as in fixtures/release-names-k5"
norm "$T_LOG/codesign.log" > "$work/codesign.k5"; same_as "$K5GOLD/codesign.txt" "$work/codesign.k5" "brand k5: the Developer ID signings (inside K5.app): as in fixtures/release-names-k5"
norm "$T_LOG/hdiutil.log" > "$work/hdiutil.k5"; same_as "$K5GOLD/hdiutil.txt" "$work/hdiutil.k5" "brand k5: the DMG (volume K5): as in fixtures/release-names-k5"
check 'python3 -I -c "import json,sys; m=json.load(open(sys.argv[1])); e=m[\"platforms\"][\"darwin-aarch64\"]; sys.exit(0 if e[\"url\"].endswith(\"/v\"+sys.argv[2]+\"/K5.app.tar.gz\") and m[\"notes\"]==\"K5 v\"+sys.argv[2] else 1)" "$krun/latest.json" "$V"' \
    "latest.json points at K5.app.tar.gz, notes K5 v$V" "$(cat "$krun/latest.json")"
check 'k5has "[dry] would: git tag -fa v$V -m \"K5 v$V\""' "the tag message names K5"
# The Intel Mac's app (0.47.0): its own feed entries beside Apple silicon's.
check 'python3 -I -c "import json,sys; p=json.load(open(sys.argv[1]))[\"platforms\"]; a,x=p[\"darwin-aarch64\"],p[\"darwin-x86_64\"]; sys.exit(0 if x[\"url\"].endswith(\"/v\"+sys.argv[2]+\"/K5_x64.app.tar.gz\") and a[\"url\"].endswith(\"/K5.app.tar.gz\") and x[\"k2_signatures\"] and x[\"signature\"] else 1)" "$krun/latest.json" "$V"' \
    "latest.json: darwin-x86_64 is K5_x64.app.tar.gz (signed), darwin-aarch64 still K5.app.tar.gz" "$(cat "$krun/latest.json")"
check 'python3 -I -c "import json,sys; a=json.load(open(sys.argv[1]))[\"artifacts\"]; x=a[\"macos-x86_64\"]; sys.exit(0 if x[\"url\"].endswith(\"/k2-daemon-macos-x86_64\") and x[\"sig2\"].endswith(\".sig2\") and len(x[\"sha256\"])==64 and \"macos-aarch64\" in a else 1)" "$krun/daemon-latest.json"' \
    "daemon-latest.json: macos-x86_64 beside macos-aarch64" "$(cat "$krun/daemon-latest.json")"
check 'k5has "Step 7.2: The Intel Mac" && grep -qx "build target/x86_64-apple-darwin/release/bundle/macos/K5.app" "$T_LOG/ran.log"' \
    "Step 7.2 builds the Intel app in its own folder (target/x86_64-apple-darwin)" "$(grep build "$T_LOG/ran.log")"
# The Intel app's steps (scripts/lib/release-mac.sh) are release.sh's own
# Steps 3–7 for the Apple silicon app, path swapped: the same codesign
# commands in the same order, the same notary and disk image commands.
intel_same() { # <log>: the Apple silicon app's lines, path swapped, == the Intel app's
    local x=target/x86_64-apple-darwin/release/bundle
    diff <(grep -F "target/release/bundle/" "$work/$1.k5" | grep -vF "daemon-dist" | sed -e "s|target/release/bundle/|$x/|" -e "s|_aarch64\.dmg|_x64.dmg|") \
         <(grep -F "$x/" "$work/$1.k5")
}
check 'intel_same codesign' "the Intel app's signings are the Apple silicon app's, path swapped (same order)" "$(intel_same codesign)"
check 'intel_same hdiutil' "the Intel disk image is made the same way" "$(intel_same hdiutil)"
check 'diff <(grep -F target/release/bundle/dmg "$work/xcrun.k5" | sed -e "s|target/release/bundle/|target/x86_64-apple-darwin/release/bundle/|" -e "s|_aarch64\.dmg|_x64.dmg|") <(grep -F target/x86_64-apple-darwin/release/bundle/dmg "$work/xcrun.k5")' \
    "the Intel disk image is notarized and stapled the same way" "$(grep dmg "$work/xcrun.k5")"
check 'k5has "NOT launch-checked: this Mac has no Rosetta 2"' "no Rosetta: the Intel app's launch check is skipped, loudly" "$(grep -n -i rosetta "$work/k5.out")"
check '! grep -qE "Step 7\.2|_x64\.|x86_64-apple-darwin|darwin-x86_64|macos-x86_64" "$work/run1.out" && ! grep -q darwin-x86_64 "$run/latest.json"' \
    "brand k2: nothing of the Intel app (Apple silicon only, as before)" "$(grep -nE "Step 7\.2|_x64\.|x86_64-apple-darwin|darwin-x86_64|macos-x86_64" "$work/run1.out" | head -5)"
check 'k5has "K5.app is dev.k5.app (brand k5); notarizing it as K5_${V}.zip."' "Step 4 checks the app's bundle id before it goes to the notary"

echo "The Intel app's switches:"
for l in xcrun codesign hdiutil; do : > "$T_LOG/$l.log"; done
: > "$T_LOG/forbidden.log"
set +e
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_RELEASE_MAC_X64=0 bash scripts/release.sh --dry-run "$V") > "$work/k5-env0.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ] && grep -qF "an environment variable can'"'"'t leave out the Intel Mac app" "$work/k5-env0.out" && ! grep -q "Step 2:" "$work/k5-env0.out"' \
    "K2_RELEASE_MAC_X64=0 at an unlisted version: refused before any step (an env var alone can't drop Intel)" "rc=$rc; $(tail -5 "$work/k5-env0.out")"
# Deferred legs: a row for this version in scripts/release-exceptions.tsv
# (left uncommitted here: a dry run warns, a real run stops on it; restored
# below). Intel Mac app AND Linux deferred, as for 0.47.3.
cp "$src/scripts/release-exceptions.tsv" "$work/rx.orig"
printf '%s\tintel-mac\tdeferred\tthe dry-run test defers the Intel app\n%s\tlinux\tdeferred\tthe dry-run test defers the Linux builds\n' "$V" "$V" >> "$src/scripts/release-exceptions.tsv"
: > "$T_LOG/forbidden.log"
set +e
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 bash scripts/release.sh --dry-run "$V") > "$work/k5-nox64.out" 2>&1
rc=$?
nrun="$(ls -td "$work/dry/runs/$V-"* | head -1)"
# The same with Windows on: the sentence names the Mac only.
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=0 bash scripts/release.sh --dry-run "$V") > "$work/k5-nox64-win.out" 2>&1
wrc=$?
wrun="$(ls -td "$work/dry/runs/$V-"* | head -1)"
set -e
cp "$work/rx.orig" "$src/scripts/release-exceptions.tsv"
# The fixture's Windows stand-in fails a brand-k5 build at Step 9.5 (it did
# before this test too; wrc is that), after Step 9a wrote the body.
check 'grep -qE "^  9\.5 +FAIL" "$work/k5-nox64-win.out" && ! grep -E "^  [0-9.a-z]+ +FAIL" "$work/k5-nox64-win.out" | grep -vqE "^  (9\.5|10\.7) " && [ "$wrun" != "$nrun" ] && [ "$(tail -n 1 "$wrun/release-notes.md")" = "On Mac, this release is for Apple silicon only." ] && [ "$(grep -ci "apple silicon\|intel\|linux\|server\|windows" "$wrun/release-notes.md")" = 1 ] && grep -q "Step 9.5" "$work/k5-nox64-win.out"' \
    "deferred Intel with Windows on: the body says exactly \"On Mac, this release is for Apple silicon only.\"" "rc=$wrc; $(grep -nE "FAIL|ERROR|FATAL|✗" "$work/k5-nox64-win.out" | head -8)"
check '[ "$rc" = 0 ] && ! grep -q "_x64\|x86_64-apple-darwin" "$nrun/release-assets.txt" && ! grep -q "Step 7.2" "$work/k5-nox64.out" && ! grep -q darwin-x86_64 "$nrun/latest.json"' \
    "deferred (exception file): a K5 release without the Intel app (no Step 7.2, no x64 files, no darwin-x86_64)" "rc=$rc; $(tail -30 "$work/k5-nox64.out")"
check '[ "$(grep -c "⚠ NO INTEL MAC APP for $V (exception file)" "$work/k5-nox64.out")" -ge 2 ] && grep -qF "⚠ DEFERRED: Intel Mac app, Linux builds — run bash scripts/release-add-deferred.sh $V <intel-mac|linux> to add them" "$work/k5-nox64.out"' \
    "deferred: said loudly at the start and again in the final summary" "$(grep -n "DEFERRED\|NO INTEL\|NO LINUX" "$work/k5-nox64.out")"
check 'grep -qF "scripts/release-exceptions.tsv is not as committed: a real run stops here" "$work/k5-nox64.out"' \
    "deferred: an uncommitted exception file is flagged (a real run stops)" "$(grep -n "committed" "$work/k5-nox64.out")"
check '! grep -q "linux" "$nrun/release-assets.txt" && ! grep -q "linux" "$nrun/sign-assets.txt" && ! grep -q "k2-node-macos-x86_64\|k2-daemon-macos-x86_64" "$nrun/release-assets.txt"' \
    "deferred: no Linux or Intel file in the release assets or the signing approval" "$(cat "$nrun/release-assets.txt" "$nrun/sign-assets.txt")"
check '! grep -q "linux-\|macos-x86_64" "$nrun/daemon-latest.json" && grep -q "macos-aarch64" "$nrun/daemon-latest.json"' \
    "deferred: the release's daemon-latest.json names macos-aarch64 only" "$(cat "$nrun/daemon-latest.json")"
check 'grep -qF "Linux: DEFERRED for $V" "$work/k5-nox64.out" && ! grep -q "Step 1.6c: Linux builds on K2 Compute" "$work/k5-nox64.out" && ! grep -q "Step 7.9c: K2 Compute Linux builds: wait" "$work/k5-nox64.out"' \
    "deferred Linux: nothing submitted to or collected from K2 Compute (1.6c/7.9c skip)" "$(grep -n "1.6c\|7.9c\|Linux:" "$work/k5-nox64.out")"
check 'grep -qF "Step 0.6: Linux build gate" "$work/k5-nox64.out"' "deferred Linux: Step 0.6 (the Linux build gate, nothing shipped) still runs"
check 'grep -qF "LINUX DAEMONS NOT SIGNED (none built)" "$work/k5-nox64.out" && grep -qF "sign-k2-node.sh $V (the Mac k2-node only" "$work/k5-nox64.out" && grep -qF "no Linux packages to check" "$work/k5-nox64.out"' \
    "deferred Linux: Step 10.5 waits for nothing (Mac k2-node only, the warning kept), Step 10.6 checks nothing" "$(grep -n "10.5\|10.6" "$work/k5-nox64.out")"
check 'grep -F -- "[dry] would: gh release create v$V" "$work/k5-nox64.out" | grep -q -- "--latest=false"' \
    "deferred: never GitHub's Latest" "$(grep -F "[dry] would: gh release" "$work/k5-nox64.out")"
check '[ "$(tail -n 1 "$nrun/release-notes.md")" = "This release is for Apple silicon Macs." ] && [ "$(grep -ci "apple silicon\|intel\|linux\|server" "$nrun/release-notes.md")" = 1 ]' \
    "deferred: the release body gains exactly \"This release is for Apple silicon Macs.\" and nothing else about platforms" "$(cat "$nrun/release-notes.md")"
check 'grep -qF "dl uploads the versioned files only and exits 5" "$work/k5-nox64.out" && grep -qF "release-complete.json are skipped" "$work/k5-nox64.out"' \
    "deferred: K5's feed pointers, k5-feed and release-complete.json are held" "$(grep -n "10.8\|k5-feed" "$work/k5-nox64.out")"
check '[ ! -s "$T_LOG/forbidden.log" ]' "deferred: nothing publishing was called" "$(cat "$T_LOG/forbidden.log")"
set +e
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 bash scripts/release.sh --dry-run "$V") > "$work/k5-after.out" 2>&1
rc=$?
set -e
check '[ "$rc" = 0 ] && grep -q "Step 7.2" "$work/k5-after.out" && ! grep -q "DEFERRED" "$work/k5-after.out"' \
    "the row gone (an unlisted version): every leg builds again" "rc=$rc; $(grep -n "DEFERRED\|7.2" "$work/k5-after.out" | head -5)"
for l in xcrun codesign hdiutil; do : > "$T_LOG/$l.log"; done
set +e
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_ROSETTA_PROBE=false K2_REQUIRE_INTEL_LAUNCH=1 bash scripts/release.sh --dry-run "$V") > "$work/k5-req.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ] && grep -qF "no Rosetta 2) and K2_REQUIRE_INTEL_LAUNCH=1" "$work/k5-req.out" && grep -qE "^  7\.2 +FAIL" "$work/k5-req.out"' \
    "K2_REQUIRE_INTEL_LAUNCH=1 without Rosetta: Step 7.2 fails" "rc=$rc; $(tail -12 "$work/k5-req.out")"
check '! grep -q "K5_${V}_x64.zip" "$T_LOG/xcrun.log"' "and the Intel app never reaches Apple's notary" "$(cat "$T_LOG/xcrun.log")"

echo "Another brand: what is refused:"
for l in xcrun codesign hdiutil; do : > "$T_LOG/$l.log"; done
set +e
(cd "$src" && K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 T_APP_ID=dev.k2.app bash scripts/release.sh --dry-run "$V") > "$work/k5-id.out" 2>&1
rc=$?
set -e
check '[ "$rc" != 0 ] && grep -qF "K5.app is dev.k2.app, but brand k5 (brand/k5) is dev.k5.app: refusing to notarize it" "$work/k5-id.out" && grep -qE "^  4 +FAIL" "$work/k5-id.out"' \
    "a K5 build that came out as dev.k2.app stops at Step 4" "$(tail -20 "$work/k5-id.out")"
check '! grep -q "K5_${V}.zip" "$T_LOG/xcrun.log"' "and never reaches Apple's notary" "$(cat "$T_LOG/xcrun.log")"
k5refused() { # <name> <text> <env...>: refused before anything is built or locked for long
    local name="$1" text="$2" rc
    shift 2
    : > "$T_LOG/ran.log"
    set +e
    (cd "$src" && env "$@" bash scripts/release.sh "$V") > "$work/k5-refused.out" 2>&1
    rc=$?
    set -e
    if [ "$rc" != 0 ] && grep -qF -- "$text" "$work/k5-refused.out" && [ ! -s "$T_LOG/ran.log" ] && [ ! -e "$K2_RELEASE_LOCK" ] \
        && [ ! -s "$T_LOG/forbidden.log" ] && [ "$before" = "$(cd "$src" && snapshot)" ]; then
        pass "$name"
    else
        fail "$name" "rc=$rc; $(tail -5 "$work/k5-refused.out"); ran: $(cat "$T_LOG/ran.log")"
    fi
}
# A brand other than k2 carrying K2's bundle id (a partner's copy of
# brand/xy: brand/k5 now has its own id, dev.k5.app).
mkdir -p "$work/k2id"
sed 's/^bundle_id = "example.globex.desk"$/bundle_id = "dev.k2.app"/' "$ROOT/brand/xy/brand.toml" > "$work/k2id/brand.toml"
check 'grep -qx "bundle_id = \"dev.k2.app\"" "$work/k2id/brand.toml"' "the test brand carries dev.k2.app"
k5refused "a brand other than k2 with K2's bundle id can't release: K5 is a new app" \
    "has K2's bundle id dev.k2.app: K5 ships as a new app" K2_BRAND_DIR="$work/k2id" K2_SKIP_WINDOWS_NSIS=1 K2_RELEASE_ALLOW_BRAND=xy
k5refused "a real K5 release is refused while K5 is dark" \
    "is dark until the K5 debut lanes land" K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1
k5refused "K2_RELEASE_ALLOW_BRAND must name this brand" \
    "is dark until the K5 debut lanes land" K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_RELEASE_ALLOW_BRAND=k2
# K5 with the Windows build on is no longer refused: the Windows build names
# the brand's setup (-Brand, -SetupExe; the Windows lane's E1).
# tests/packaging/release-names.sh checks k2rn_release_check allows it.
k5refused "a brand folder that isn't there is refused" \
    "can't read it (ENOENT)" K2_BRAND_DIR="$work/no-such-brand"

echo ""
echo "release-dry-run: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
