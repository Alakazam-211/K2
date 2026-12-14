#!/bin/bash
# Dry test for release.sh's k2-ptyd checks (prd-k2-ptyd-v1 P2/P59):
# k2_daemon_helper_verify_tarball_ptyd passes on an update bundle that
# carries an executable nested k2-ptyd and fails loudly on one without it
# (or with it not executable), and release.sh calls both checks. Runs
# anywhere (codesign and spctl are stubs; no notarytool needed).
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
# shellcheck source=../../scripts/macos-daemon-helper-app.sh
. "$here/scripts/macos-daemon-helper-app.sh"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
. "$here/tests/packaging/_shasum.sh"; need_shasum "$work"
mac="$work/ok/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$mac"
printf 'x' > "$mac/k2-daemon"; printf 'x' > "$mac/$K2_DAEMON_HELPER_PTYD"
chmod 0755 "$mac/k2-daemon" "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/ok.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_ptyd "$work/ok.tar.gz" >/dev/null || { echo "FAIL: a good bundle was refused"; exit 1; }

chmod 0644 "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_ptyd "$work/noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-ptyd passed"; exit 1; fi

rm "$mac/$K2_DAEMON_HELPER_PTYD"
tar -czf "$work/missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_ptyd "$work/missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-ptyd passed"; exit 1; fi

# The export worker (vs-live §3.1): the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_EXPORT"; chmod 0755 "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_export "$work/export.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-export was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_export "$work/export-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-export passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_EXPORT"
tar -czf "$work/export-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_export "$work/export-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-export passed"; exit 1; fi

# The .pptx slide renderer: the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_DECKRENDER"; chmod 0755 "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_deckrender "$work/deckrender.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-deckrender was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_deckrender "$work/deckrender-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-deckrender passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_DECKRENDER"
tar -czf "$work/deckrender-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_deckrender "$work/deckrender-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-deckrender passed"; exit 1; fi

# The 3D stills renderer: the same check on the update bundle.
printf 'x' > "$mac/$K2_DAEMON_HELPER_SCENERENDER"; chmod 0755 "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender.tar.gz" -C "$work/ok" K2.app
k2_daemon_helper_verify_tarball_scenerender "$work/scenerender.tar.gz" >/dev/null || { echo "FAIL: a bundle with k2-scenerender was refused"; exit 1; }
chmod 0644 "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender-noexec.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_scenerender "$work/scenerender-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k2-scenerender passed"; exit 1; fi
rm "$mac/$K2_DAEMON_HELPER_SCENERENDER"
tar -czf "$work/scenerender-missing.tar.gz" -C "$work/ok" K2.app
if k2_daemon_helper_verify_tarball_scenerender "$work/scenerender-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k2-scenerender passed"; exit 1; fi

# The k5 command's program, with a stub codesign: the same signature
# check (k2_k5_cli_check_signature) after Step 3 (k2_k5_cli_verify_signed),
# after notarization (k2_k5_cli_verify_shipped) and in the update bundle
# (k2_k5_cli_verify_tarball): its own identifier, never the daemon's, a
# strict verify, the hardened runtime, the daemon's Team ID and no
# entitlements. verify_signed also runs its --version (cli/k2's), and the
# bundle must carry it at Contents/MacOS/k5-cli, executable.
(
    k5w="$work/k5sig"; mkdir -p "$k5w/stub" "$k5w/cli" "$k5w/K2.app/Contents/MacOS" "$k5w/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
    printf '#!/bin/bash\nK2_CLI_VERSION="9.8.7"\n' > "$k5w/cli/k2"
    printf '#!/bin/sh\necho "k2 ${STUB_K5_SAYS:-9.8.7}"\n' > "$k5w/K2.app/Contents/MacOS/k5-cli"
    printf 'x' > "$k5w/K2.app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS/k2-daemon"
    chmod 0755 "$k5w/K2.app/Contents/MacOS/k5-cli"
    # It logs each k5-cli path it is asked about, so a test can see where
    # the tarball check looked.
    cat > "$k5w/stub/codesign" <<'EOF'
#!/bin/bash
for a in "$@"; do last="$a"; done
case "$last" in *k5-cli) [ -z "${STUB_K5_LOG:-}" ] || printf '%s %s\n' "$1" "$last" >>"$STUB_K5_LOG" ;; esac
case "$1" in
    --verify) case "$last" in
                  *k5-cli) [ -z "${STUB_K5_UNSIGNED:-}" ] || { echo "$last: code object is not signed at all" >&2; exit 1; } ;;
              esac; exit 0 ;;
    -dv) case "$2" in
             *k5-cli) [ -z "${STUB_K5_UNSIGNED:-}" ] || { echo "$2: code object is not signed at all" >&2; exit 1; }
                      echo "Identifier=${STUB_K5_ID:-dev.k2.app.k5-cli}" >&2
                      echo "CodeDirectory v=20500 size=1 flags=${STUB_K5_FLAGS:-0x10000(runtime)} hashes=1" >&2
                      echo "TeamIdentifier=${STUB_K5_TEAM:-TEAM}" >&2 ;;
             *) echo "Identifier=dev.k2.app.daemon" >&2; echo "TeamIdentifier=TEAM" >&2 ;;
         esac; exit 0 ;;
    -d) [ -z "${STUB_K5_ENTS:-}" ] || printf '%s\n' "$STUB_K5_ENTS"; exit 0 ;;
esac
exit 1
EOF
    printf '#!/bin/sh\nexit 0\n' > "$k5w/stub/spctl"
    chmod +x "$k5w/stub/codesign" "$k5w/stub/spctl"
    cd "$k5w"
    export PATH="$k5w/stub:$PATH"
    tar -czf "$work/k5.tar.gz" -C "$k5w" K2.app
    k2_k5_cli_verify_signed "$k5w/K2.app" >/dev/null || { echo "FAIL: a well-signed k5-cli was refused"; exit 1; }
    k2_k5_cli_verify_shipped "$k5w/K2.app" >/dev/null || { echo "FAIL: a well-signed notarized k5-cli was refused"; exit 1; }
    export STUB_K5_LOG="$work/k5-codesign.log"
    tmp_before="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    k2_k5_cli_verify_tarball "$work/k5.tar.gz" >/dev/null || { echo "FAIL: a bundle with a well-signed k5-cli was refused"; exit 1; }
    # It checked the k5-cli it unpacked, not the one in the tree it was
    # packed from, and left no folder behind.
    grep -q -- "^--verify .*/k2-k5-tarball\.[^/]*/K2\.app/Contents/MacOS/k5-cli\$" "$STUB_K5_LOG" \
        || { echo "FAIL: the tarball check did not verify the unpacked k5-cli: $(cat "$STUB_K5_LOG")"; exit 1; }
    if grep -qF -- "$k5w/K2.app" "$STUB_K5_LOG"; then echo "FAIL: the tarball check looked at the packed tree, not the bundle"; exit 1; fi
    tmp_after="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    [ "$tmp_after" = "$tmp_before" ] || { echo "FAIL: the tarball check left its unpack folder behind"; exit 1; }
    unset STUB_K5_LOG
    for bad in "STUB_K5_ID=dev.k2.app.daemon" "STUB_K5_ID=k5-cli" "STUB_K5_UNSIGNED=1" "STUB_K5_FLAGS=0x0(none)" "STUB_K5_TEAM=OTHER" \
               "STUB_K5_ENTS=<dict><key>keychain-access-groups</key></dict>"; do
        for step in k2_k5_cli_verify_signed k2_k5_cli_verify_shipped; do
            if env "$bad" bash -c '. "$1/scripts/macos-daemon-helper-app.sh"; '"$step"' "$2"' _ "$here" "$k5w/K2.app" >/dev/null 2>&1; then
                echo "FAIL: $step passed with $bad"; exit 1
            fi
        done
        if env "$bad" bash -c '. "$1/scripts/macos-daemon-helper-app.sh"; k2_k5_cli_verify_tarball "$2"' _ "$here" "$work/k5.tar.gz" >/dev/null 2>&1; then
            echo "FAIL: k2_k5_cli_verify_tarball passed with $bad"; exit 1
        fi
    done
    tmp_after="$(ls -A "${TMPDIR:-/tmp}" | grep -c '^k2-k5-tarball\.' || true)"
    [ "$tmp_after" = "$tmp_before" ] || { echo "FAIL: a refused tarball check left its unpack folder behind"; exit 1; }
    if STUB_K5_SAYS=1.2.3 k2_k5_cli_verify_signed "$k5w/K2.app" >/dev/null 2>&1; then
        echo "FAIL: k2_k5_cli_verify_signed passed with STUB_K5_SAYS=1.2.3"; exit 1
    fi
    k5="$k5w/K2.app/Contents/MacOS/$K2_K5_CLI_EXE"
    chmod 0644 "$k5"
    tar -czf "$work/k5-noexec.tar.gz" -C "$k5w" K2.app
    if k2_k5_cli_verify_tarball "$work/k5-noexec.tar.gz" 2>/dev/null; then echo "FAIL: a non-executable k5-cli passed"; exit 1; fi
    rm "$k5"
    tar -czf "$work/k5-missing.tar.gz" -C "$k5w" K2.app
    if k2_k5_cli_verify_tarball "$work/k5-missing.tar.gz" 2>/dev/null; then echo "FAIL: a bundle without k5-cli passed"; exit 1; fi
)
grep -q '^k2_k5_cli_verify_shipped "$K2RN_APP" || exit 1$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k5-cli"; exit 1; }
grep -q '^k2_k5_cli_verify_tarball "target/release/bundle/macos/${K2RN_APP_TARBALL}" || exit 1$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k5-cli"; exit 1; }

# ── The standalone macOS daemon embeds the signed k2-ptyd and k2-export (P84 / R4) ──
# Stubs on PATH: `codesign` accepts the nested k2-ptyd as dev.k2.app.ptyd
# and k2-export as dev.k2.app.export (or refuses with STUB_BAD_SIG=1) and
# accepts ad-hoc re-signing (`codesign -s - --force`); `cargo` builds a stub
# host `k2-embed-pack` (default macho mode, never recompiling k2-daemon) or
# plays build.rs under K2_STANDALONE_EMBED_MODE=cargo.
stub="$work/stub"; mkdir -p "$stub" "$work/proj/scripts" "$work/proj/target/release"
cp "$here/scripts/linux-ptyd-embed.sh" "$work/proj/scripts/"
cat > "$work/proj/target/release/k2-daemon" <<'EOF'
#!/bin/sh
# stale-target-daemon-bytes
[ -n "${STUB_EXEC_LOG:-}" ] && printf '%s\n' "$*" >> "$STUB_EXEC_LOG"
if [ "${STUB_DAEMON_RC:-0}" -eq 77 ]; then
    echo "[k5-switch] this computer runs K5 now"
    exit 77
fi
exit "${STUB_DAEMON_RC:-0}"
EOF
chmod 0755 "$work/proj/target/release/k2-daemon"
cat > "$stub/codesign" <<'EOF'
#!/bin/bash
[ "${STUB_BAD_SIG:-0}" = 1 ] && { echo "invalid signature" >&2; exit 1; }
case "$1" in
    --verify) exit 0 ;;
    -s) [ -n "${STUB_RESIGN_LOG:-}" ] && echo "$*" >> "$STUB_RESIGN_LOG"; exit 0 ;;
    -dv) case "$2" in *k2-export) echo "Identifier=dev.k2.app.export" >&2 ;; *) echo "Identifier=dev.k2.app.ptyd" >&2 ;; esac; echo "TeamIdentifier=TEAM" >&2; exit 0 ;;
esac
exit 1
EOF
cat > "$stub/cargo" <<'EOF'
#!/bin/bash
set -euo pipefail
[ -n "${STUB_CARGO_LOG:-}" ] && echo "$*" >> "$STUB_CARGO_LOG"
case " $* " in
    *" -p k2-embed --bin k2-embed-pack "*)
        pdir="${CARGO_TARGET_DIR:-target}/release"
        mkdir -p "$pdir"
        cat > "$pdir/k2-embed-pack" <<'PACK'
#!/bin/bash
set -euo pipefail
sub="$1"; shift
daemon="" ptyd="" exp="" out="" req_cs=0
while [ $# -gt 0 ]; do
    case "$1" in
        --daemon) daemon="$2"; shift 2 ;;
        --ptyd) ptyd="$2"; shift 2 ;;
        --export) exp="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --require-codesign) req_cs=1; shift ;;
        *) exit 2 ;;
    esac
done
if [ "$sub" = pack ]; then
    [ -f "$daemon" ] && [ -f "$ptyd" ] && [ -f "$exp" ] || exit 1
    cat "$daemon" > "$out"
    printf '\n# __K2EMBED ' >> "$out"
    [ "${STUB_NO_EMBED:-0}" = 1 ] || shasum -a 256 "$ptyd" | cut -d' ' -f1 >> "$out"
    [ "${STUB_NO_EXPORT_EMBED:-0}" = 1 ] || shasum -a 256 "$exp" | cut -d' ' -f1 >> "$out"
    chmod +x "$out"
    echo "k2-embed-pack: packed $daemon -> $out"
elif [ "$sub" = verify ]; then
    [ -f "$daemon" ] && [ "$req_cs" = 1 ] || exit 1
    [ "${STUB_NO_EMBED:-0}" = 1 ] || grep -q "$(shasum -a 256 "$ptyd" | cut -d' ' -f1)" "$daemon"
    [ "${STUB_NO_EXPORT_EMBED:-0}" = 1 ] || grep -q "$(shasum -a 256 "$exp" | cut -d' ' -f1)" "$daemon"
    echo "k2-embed-pack: verified $daemon"
else
    exit 2
fi
PACK
        chmod +x "$pdir/k2-embed-pack"
        exit 0
        ;;
esac
out="${CARGO_TARGET_DIR:-target}/release/k2-daemon"
[ "${K2_REQUIRE_PTYD_EMBED:-}" = 1 ] && [ -f "${K2_PTYD_EMBED:-/nonexistent}" ] || { echo "stub cargo: no embed requested" >&2; exit 1; }
[ "${K2_REQUIRE_EXPORT_EMBED:-}" = 1 ] && [ -f "${K2_EXPORT_EMBED:-/nonexistent}" ] || { echo "stub cargo: no export embed requested" >&2; exit 1; }
printf 'daemon-bytes ' > "$out"
[ "${STUB_NO_EMBED:-0}" = 1 ] || shasum -a 256 "$K2_PTYD_EMBED" | cut -d' ' -f1 >> "$out"
[ "${STUB_NO_EXPORT_EMBED:-0}" = 1 ] || shasum -a 256 "$K2_EXPORT_EMBED" | cut -d' ' -f1 >> "$out"
chmod +x "$out"
EOF
chmod +x "$stub/codesign" "$stub/cargo"
app="$work/app/K2.app"
pdir="$app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$pdir"
cat > "$pdir/k2-daemon" <<'EOF'
#!/bin/sh
# nested-daemon-bytes
[ -n "${STUB_EXEC_LOG:-}" ] && printf '%s\n' "$*" >> "$STUB_EXEC_LOG"
if [ "${STUB_DAEMON_RC:-0}" -eq 77 ]; then
    echo "[k5-switch] this computer runs K5 now"
    exit 77
fi
exit "${STUB_DAEMON_RC:-0}"
EOF
chmod 0755 "$pdir/k2-daemon"
head -c 8192 /dev/urandom > "$pdir/$K2_DAEMON_HELPER_PTYD"; chmod 0755 "$pdir/$K2_DAEMON_HELPER_PTYD"
sha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_PTYD" | cut -d' ' -f1)"
head -c 8192 /dev/urandom > "$pdir/$K2_DAEMON_HELPER_EXPORT"; chmod 0755 "$pdir/$K2_DAEMON_HELPER_EXPORT"
esha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_EXPORT" | cut -d' ' -f1)"
# When BOTH a stale target/release/k2-daemon and a fresh APP helper exe exist,
# _k2_standalone_base_daemon MUST pick APP's nested k2-daemon first.
picked_base="$(CARGO_TARGET_DIR="$work/proj/target" _k2_standalone_base_daemon "$app" "$work/proj")"
[ "$picked_base" = "$pdir/k2-daemon" ] \
    || { echo "FAIL: _k2_standalone_base_daemon picked '$picked_base', expected APP helper '$pdir/k2-daemon'"; exit 1; }
: > "$work/cargo.log"
: > "$work/resign.log"
: > "$work/exec.log"
STUB_CARGO_LOG="$work/cargo.log" STUB_RESIGN_LOG="$work/resign.log" STUB_EXEC_LOG="$work/exec.log" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null \
    || { echo "FAIL: the standalone pack with a signed k2-ptyd and k2-export was refused"; exit 1; }
grep -q "nested-daemon-bytes" "$work/standalone" \
    || { echo "FAIL: standalone daemon did not pack APP's nested k2-daemon"; exit 1; }
if grep -q "stale-target-daemon-bytes" "$work/standalone"; then
    echo "FAIL: standalone daemon packed stale target/release/k2-daemon instead of APP's nested k2-daemon"; exit 1
fi
grep -q "$sha" "$work/standalone" || { echo "FAIL: the standalone daemon does not carry the signed k2-ptyd's sha256"; exit 1; }
grep -q "$esha" "$work/standalone" || { echo "FAIL: the standalone daemon does not carry the signed k2-export's sha256"; exit 1; }
if grep -q -- "-p k2-daemon" "$work/cargo.log"; then
    echo "FAIL: default macho mode unexpectedly recompiled k2-daemon: $(cat "$work/cargo.log")"; exit 1
fi
grep -q -- "^-s - --force --identifier ${K2_DAEMON_HELPER_EXE} " "$work/resign.log" \
    || { echo "FAIL: default macho mode did not pass --identifier ${K2_DAEMON_HELPER_EXE} to ad-hoc codesign: $(cat "$work/resign.log")"; exit 1; }
if grep -q -- "--identifier [^ ]*\.pack\.[^ ]*\.tmp" "$work/resign.log"; then
    echo "FAIL: ad-hoc codesign used a .pack.<PID>.tmp identifier: $(cat "$work/resign.log")"; exit 1
fi
grep -qx -- "--version" "$work/exec.log" \
    || { echo "FAIL: native-arch standalone pack did not smoke-exec --version: $(cat "$work/exec.log")"; exit 1; }
rm -f "$work/standalone"
# Native-arch exec smoke: exit 77 with [k5-switch] passes; exit 137 (AMFI) and exit 1 fail loudly without publishing.
STUB_DAEMON_RC=77 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-k5sw" "$work/proj" >/dev/null \
    || { echo "FAIL: native-arch smoke-exec refused valid exit 77 [k5-switch] daemon"; exit 1; }
rm -f "$work/standalone-k5sw"
for bad_rc in 137 1; do
    if STUB_DAEMON_RC="$bad_rc" CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
        k2_build_standalone_macos_daemon "$app" "$work/standalone-bad-exec" "$work/proj" >/dev/null 2>&1; then
        echo "FAIL: native-arch smoke-exec passed with daemon rc=$bad_rc"; exit 1
    fi
    [ ! -e "$work/standalone-bad-exec" ] || { echo "FAIL: daemon with rc=$bad_rc was published"; exit 1; }
done
# Cross-arch pack skips native --version smoke-exec cleanly (even if stub daemon would return 137).
cross_target="x86_64-apple-darwin"
[ "$(uname -m)" = x86_64 ] && cross_target="aarch64-apple-darwin"
: > "$work/exec.log"
STUB_DAEMON_RC=137 STUB_EXEC_LOG="$work/exec.log" K2_MAC_TARGET="$cross_target" \
    CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-cross" "$work/proj" >/dev/null \
    || { echo "FAIL: cross-arch standalone pack failed"; exit 1; }
[ ! -s "$work/exec.log" ] \
    || { echo "FAIL: cross-arch standalone pack unexpectedly executed target binary: $(cat "$work/exec.log")"; exit 1; }
rm -f "$work/standalone-cross"
# Fallback when APP's nested k2-daemon is absent: falls back to target/release/k2-daemon.
mv "$pdir/k2-daemon" "$work/nested-daemon.keep"
fallback_base="$(CARGO_TARGET_DIR="$work/proj/target" _k2_standalone_base_daemon "$app" "$work/proj")"
[ "$fallback_base" = "$work/proj/target/release/k2-daemon" ] \
    || { echo "FAIL: fallback base daemon picked '$fallback_base', expected '$work/proj/target/release/k2-daemon'"; exit 1; }
mv "$work/nested-daemon.keep" "$pdir/k2-daemon"
# Compute-Intel path: target/x86_64-apple-darwin/release/k2-daemon absent;
# packs directly from APP's nested k2-daemon with zero Intel cargo compile.
: > "$work/cargo.log"
STUB_CARGO_LOG="$work/cargo.log" K2_MAC_TARGET="x86_64-apple-darwin" CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-x64" "$work/proj" >/dev/null \
    || { echo "FAIL: compute-Intel fallback from APP nested k2-daemon failed"; exit 1; }
grep -q "nested-daemon-bytes" "$work/standalone-x64" && grep -q "$sha" "$work/standalone-x64" && grep -q "$esha" "$work/standalone-x64" \
    || { echo "FAIL: compute-Intel standalone daemon did not pack APP's nested k2-daemon"; exit 1; }
if grep -q -- "x86_64-apple-darwin" "$work/cargo.log"; then
    echo "FAIL: compute-Intel standalone pack cross-compiled for x86_64: $(cat "$work/cargo.log")"; exit 1
fi
rm -f "$work/standalone-x64"
if STUB_NO_EMBED=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: a standalone daemon without the embed passed"; exit 1
fi
[ ! -e "$work/standalone" ] || { echo "FAIL: a daemon without the embed was published"; exit 1; }
if STUB_NO_EXPORT_EMBED=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: a standalone daemon without the k2-export embed passed"; exit 1
fi
[ ! -e "$work/standalone" ] || { echo "FAIL: a daemon without the k2-export embed was published"; exit 1; }
if STUB_BAD_SIG=1 CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" k2_build_standalone_macos_daemon "$app" "$work/standalone" "$work/proj" >/dev/null 2>&1; then
    echo "FAIL: an unsigned k2-ptyd was embedded"; exit 1
fi
# Legacy cargo fallback mode stays functional behind K2_STANDALONE_EMBED_MODE=cargo.
K2_STANDALONE_EMBED_MODE=cargo CARGO_TARGET_DIR="$work/proj/target" PATH="$stub:$PATH" \
    k2_build_standalone_macos_daemon "$app" "$work/standalone-cargo" "$work/proj" >/dev/null \
    || { echo "FAIL: K2_STANDALONE_EMBED_MODE=cargo fallback failed"; exit 1; }
grep -q "$sha" "$work/standalone-cargo" && grep -q "$esha" "$work/standalone-cargo" \
    || { echo "FAIL: cargo fallback daemon missing embeds"; exit 1; }
rm -f "$work/standalone-cargo"
grep -q '^k2_build_standalone_macos_daemon "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$DIST_DIR/$MAC_ASSET" "$PROJECT_DIR"$' "$here/scripts/release.sh" \
    || { echo "FAIL: release.sh doesn't build the standalone daemon with the embedded k2-ptyd"; exit 1; }
if grep -q 'cp "$PROJECT_DIR/target/release/k2-daemon" "$DIST_DIR/$MAC_ASSET"' "$here/scripts/release.sh"; then
    echo "FAIL: release.sh still publishes the plain daemon as the standalone asset"; exit 1
fi
# Order: the embed uses the k2-ptyd Step 3 signed, so it comes after it.
sign_line=$(grep -n '^k2_daemon_helper_sign ' "$here/scripts/release.sh" | head -1 | cut -d: -f1)
embed_line=$(grep -n '^k2_build_standalone_macos_daemon ' "$here/scripts/release.sh" | head -1 | cut -d: -f1)
[ -n "$sign_line" ] && [ -n "$embed_line" ] && [ "$embed_line" -gt "$sign_line" ] \
    || { echo "FAIL: release.sh embeds k2-ptyd before Step 3 signs it"; exit 1; }

grep -q '^k2_daemon_helper_verify_shipped_ptyd "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-ptyd"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_ptyd "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-ptyd"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_export "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-export"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_export "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-export"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_deckrender "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-deckrender"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_deckrender "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-deckrender"; exit 1; }
grep -q '^k2_daemon_helper_verify_shipped_scenerender "$K2RN_APP"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the notarized app's k2-scenerender"; exit 1; }
grep -q '^k2_daemon_helper_verify_tarball_scenerender "target/release/bundle/macos/${K2RN_APP_TARBALL}"$' "$here/scripts/release.sh" || { echo "FAIL: release.sh doesn't check the update bundle's k2-scenerender"; exit 1; }
echo "ok: release k2-ptyd, k2-export, k2-deckrender, k2-scenerender and k5-cli checks"
