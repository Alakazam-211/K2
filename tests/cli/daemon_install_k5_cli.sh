#!/usr/bin/env bash
# `k2 daemon install` carries the k5 command's program on Linux, as
# scripts/install-daemon.sh does (k5 debut readiness A2: the two installers
# had drifted). From the first release that signs it (both installers name
# the same version; checked here), the release's k5-cli-linux-<arch> and
# its .sig2 are fetched from the manifest's release folder and verified
# with the K2 update keys for exactly that asset and version BEFORE
# anything is installed; a missing, unsigned or wrongly signed one stops
# the install with nothing changed. It goes in beside the daemon (the
# installed unit's folder when there is one), off until the owner's switch.
# An older release installs no k5 program and says so.
#
# Hermetic: temp HOME, every K2_*/K2SO_* var unset, stubs on PATH for
# uname (Linux x86_64), systemctl and minisign. The minisign stub "verifies"
# a signature file whose second line starts RUQ and whose third line says
# GOOD SHA:<hex of the file>, and prints its trusted comment like
# `minisign -V -Q`. No network: the release is a file:// folder.
# Run with: bash tests/cli/daemon_install_k5_cli.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
[ -f "$K2" ] || { echo "FAIL: $K2 not found" >&2; exit 1; }
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1  [$2]"; fi; }
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi; }

WORK="$(mktemp -d -t k2-daemon-install-k5-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

# The two installers name one first version.
FIRST_BASH="$(sed -n 's/^_DAEMON_FIRST_K5_VERSION="\([0-9.]*\)"$/\1/p' "$ROOT/cli/src/daemon-install.sh")"
FIRST_SH="$(sed -n 's/^K2_FIRST_K5_VERSION="\([0-9.]*\)"$/\1/p' "$ROOT/scripts/install-daemon.sh")"
check "both installers name one first k5 version ($FIRST_BASH)" '[ -n "$FIRST_BASH" ] && [ "$FIRST_BASH" = "$FIRST_SH" ]'

STUBS="$WORK/stubs"
mkdir -p "$STUBS"
REAL_UNAME="$(command -v uname)"
cat > "$STUBS/uname" <<EOF
#!/usr/bin/env bash
case "\${1:-}" in
    -s) echo Linux ;;
    -m) echo x86_64 ;;
    *) exec "$REAL_UNAME" "\$@" ;;
esac
EOF
cat > "$STUBS/systemctl" <<'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >> "$STUB_LOG"
[ "${1:-}" = "--user" ] && shift
[ "${1:-}" = "cat" ] && exit 1
exit 0
EOF
# minisign -V -P <key> -m <file> -x <sig> -Q
cat > "$STUBS/minisign" <<'EOF'
#!/usr/bin/env bash
m="" x=""
while [ $# -gt 0 ]; do
    case "$1" in -m) m="$2"; shift 2 ;; -x) x="$2"; shift 2 ;; *) shift ;; esac
done
if command -v sha256sum >/dev/null 2>&1; then s="$(sha256sum "$m" | awk '{print $1}')"; else s="$(shasum -a 256 "$m" | awk '{print $1}')"; fi
sed -n 3p "$x" | grep -qx "GOOD SHA:$s" || exit 1
sed -n 's/^trusted comment: //p' "$x"
EOF
chmod +x "$STUBS"/*

DA="k2-daemon-linux-x86_64"
KA="k5-cli-linux-x86_64"

# release <version>: a release folder with the daemon, its .sig2 and the
# manifest; sets REL.
release() {
    REL="$WORK/rel/v$1"
    mkdir -p "$REL"
    printf 'daemon %s\n' "$1" > "$REL/$DA"
    sig "$REL/$DA" "$DA" "$1" good
    cat > "$REL/daemon-latest.json" <<EOF
{
  "version": "$1",
  "artifacts": {
    "linux-x86_64": {
      "url": "file://$REL/$DA",
      "sig": "file://$REL/$DA.sig",
      "sha256": "$(sha "$REL/$DA")",
      "sig2": "file://$REL/$DA.sig2"
    }
  }
}
EOF
}

# sig <file> <asset> <version> <good|bad|legacy>: write <file>.sig2.
sig() {
    local mark="GOOD SHA:$(sha "$1")" alg=RUQ
    case "$4" in
        bad) mark="BAD" ;;
        legacy) alg=RWQ ;;
    esac
    printf 'untrusted comment: test\n%stest\n%s\ntrusted comment: timestamp:1\tfile:%s\tversion:%s\nGLOBAL\n' \
        "$alg" "$mark" "$2" "$3" > "$1.sig2"
}

# k5 <version> [form]: the release's k5 program and its .sig2.
k5() {
    { printf '\177ELF'; printf 'K5_CLI_VERSION=%s\0' "$1"; } > "$REL/$KA"
    case "${2:-good}" in
        good) sig "$REL/$KA" "$KA" "$1" good ;;
        bad) sig "$REL/$KA" "$KA" "$1" bad ;;
        other-file) sig "$REL/$KA" "$DA" "$1" good ;;
        other-version) sig "$REL/$KA" "$KA" "0.46.99" good ;;
        legacy) sig "$REL/$KA" "$KA" "$1" legacy ;;
        unsigned) rm -f "$REL/$KA.sig2" ;;
        missing) rm -f "$REL/$KA" "$REL/$KA.sig2" ;;
    esac
}

new_home() {
    H="$WORK/$1"
    LOG="$WORK/$1.log"
    mkdir -p "$H/.k2"
    : > "$LOG"
}

run_install() {
    set +e
    OUT="$(env -i PATH="$STUBS:/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin" HOME="$H" STUB_LOG="$LOG" \
        "$K2" daemon install --manifest-url "file://$REL/daemon-latest.json" "$@" 2>&1)"
    RC=$?
    set -e
}

V="$FIRST_BASH"

echo "== v$V: the daemon and the k5 program, verified, beside each other =="
release "$V"; k5 "$V"
new_home fresh
run_install
check "exit 0" '[ "$RC" -eq 0 ] || { printf "%s\n" "$OUT" >&2; false; }'
check "the daemon is installed" '[ "$(cat "$H/.local/bin/k2-daemon")" = "daemon $V" ]'
check "the k5 program is beside it, the release's bytes" 'cmp -s "$H/.local/bin/k5-cli" "$REL/$KA"'
check "the k5 program is executable" '[ -x "$H/.local/bin/k5-cli" ]'
check "no temp file left" '[ ! -e "$H/.local/bin/k5-cli.new" ]'
check "it says the k5 program is off until the owner turns it on" 'printf "%s" "$OUT" | grep -q "runs it only when the owner turns on the new k5 command"'
check "no link was made to it" '[ -z "$(find "$H" -type l 2>/dev/null)" ]'

echo "== an installed unit: the k5 program goes in that unit's folder =="
new_home unit
mkdir -p "$H/opt/bin" "$WORK/unit-units"
printf 'old\n' > "$H/opt/bin/k2-daemon"
cat > "$STUBS/systemctl" <<EOF
#!/usr/bin/env bash
echo "systemctl \$*" >> "\$STUB_LOG"
[ "\${1:-}" = "--user" ] && shift
if [ "\${1:-}" = "cat" ] && [ "\${2:-}" = "k2-daemon.service" ]; then printf '[Service]\nExecStart=$H/opt/bin/k2-daemon\n'; exit 0; fi
[ "\${1:-}" = "cat" ] && exit 1
exit 0
EOF
run_install
check "exit 0" '[ "$RC" -eq 0 ] || { printf "%s\n" "$OUT" >&2; false; }'
check "the unit's daemon is updated" '[ "$(cat "$H/opt/bin/k2-daemon")" = "daemon $V" ]'
check "the k5 program is in the unit's folder" 'cmp -s "$H/opt/bin/k5-cli" "$REL/$KA"'
check "nothing in ~/.local/bin" '[ ! -e "$H/.local/bin" ]'
check "the k5 program went in before the restart" 'printf "%s\n" "$OUT" | awk "/Installed .*k5-cli/{k=NR} /Restarted/{r=NR} END{exit !(k && r && k < r)}"'
cat > "$STUBS/systemctl" <<'EOF'
#!/usr/bin/env bash
echo "systemctl $*" >> "$STUB_LOG"
[ "${1:-}" = "--user" ] && shift
[ "${1:-}" = "cat" ] && exit 1
exit 0
EOF

echo "== dry run: names the k5 program and where it goes; writes nothing =="
new_home dry
run_install --dry-run
check "exit 0" '[ "$RC" -eq 0 ] || { printf "%s\n" "$OUT" >&2; false; }'
check "names the k5 program, its signature check and its path" 'printf "%s" "$OUT" | grep -qF "  k5 program:     file://$REL/$KA (+ .sig2: K2 update key, file:$KA version:$V) -> $H/.local/bin/k5-cli (off until the owner turns it on)"'
check "nothing written" '[ ! -e "$H/.local/bin" ]'

# refused <label> <reason> <form>: non-zero, the reason, nothing installed.
refused() {
    WHY="$2"; release "$V"; k5 "$V" "$3"
    new_home "refused-$3"
    run_install
    check "$1: exit non-zero (got $RC)" '[ "$RC" -ne 0 ]'
    check "$1: K5 PROGRAM NOT VERIFIED and the reason" 'printf "%s" "$OUT" | grep -qF "K5 PROGRAM NOT VERIFIED: " && printf "%s" "$OUT" | grep -qF "$WHY"'
    check "$1: nothing installed (no daemon, no k5 program, no unit)" '[ ! -e "$H/.local/bin" ] && [ ! -e "$H/.config/systemd" ]'
}
refused "no k5 program in the release" "$KA could not be fetched" missing
refused "an unsigned k5 program" "$KA.sig2 could not be fetched" unsigned
refused "a bad signature" "MINISIGN VERIFICATION FAILED for $KA" bad
refused "a signature for another file" "The signature is for '$DA', not $KA" other-file
refused "a signature for another version" "The signature is for version '0.46.99', not $V" other-version
refused "a legacy (not prehashed) signature" "not a prehashed minisign signature" legacy

echo "== a release older than v$V: no k5 program fetched or installed, and it says so =="
OLD="0.46.16"
release "$OLD"
new_home old
run_install
check "exit 0" '[ "$RC" -eq 0 ] || { printf "%s\n" "$OUT" >&2; false; }'
check "the daemon is installed" '[ "$(cat "$H/.local/bin/k2-daemon")" = "daemon $OLD" ]'
check "no k5 program" '[ ! -e "$H/.local/bin/k5-cli" ]'
check "it says why" 'printf "%s" "$OUT" | grep -qF "The k5 program: v$OLD is older than $V, the first release that signs it; not installed"'

echo ""
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
