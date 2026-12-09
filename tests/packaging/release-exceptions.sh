#!/usr/bin/env bash
# scripts/release-exceptions.tsv + scripts/release-exceptions.py: the
# committed per-version deferred legs (Kessel Steward 2026-12-09), and the
# readers that act on them outside release.sh (release-names.sh is in
# tests/packaging/release-names.sh, release.sh in release-dry-run.sh,
# k5-feed.sh in k5-feed.sh, the workflows' job wiring in
# release-compute-mode.sh).
#
# Asserts:
#  - the committed file is well formed and lists 0.47.3's Intel Mac app and
#    Linux builds as deferred; 0.47.4 / 0.47.2 have no row (build);
#  - every malformed line is refused, naming the line, for every reader and
#    every version (fail closed): wrong field count, a version that isn't
#    x.y.z, an unknown item or state, a short reason, a duplicate row, CRLF;
#  - deferred vs done: a done row reads done (its files are required again);
#  - the workflows' gate (release-legs.yml's own script, run here as GitHub
#    runs it): a tag push of a deferred version gives linux=deferred, an
#    unlisted or done one build, a manual dispatch build, a tag before the
#    file existed build, a non-vX.Y.Z tag build, a malformed file a failure;
#  - sign-k2-node.sh signs only the Mac k2-node for a deferred version and
#    every asset for any other (it reads the file, no environment variable).
# Run with: bash tests/packaging/release-exceptions.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
work="$(mktemp -d -t k2-release-exceptions)"
trap 'rm -rf "$work"' EXIT
RX="$ROOT/scripts/release-exceptions.py"
rx() { python3 -I "$RX" "$@"; }

echo "The committed file:"
if out="$(rx check 2>&1)"; then pass "check: $out"; else fail "check" "$out"; fi
[ "$(rx leg 0.47.3 intel-mac)" = deferred ] && pass "0.47.3 intel-mac: deferred" || fail "0.47.3 intel-mac"
[ "$(rx leg 0.47.3 linux)" = deferred ] && pass "0.47.3 linux: deferred" || fail "0.47.3 linux"
for v in 0.47.2 0.47.4 0.46.20 1.0.0; do
    if [ "$(rx leg "$v" intel-mac)" = build ] && [ "$(rx leg "$v" linux)" = build ]; then pass "$v (not listed): build, both legs"; else fail "$v not listed"; fi
done
sh="$(rx shell 0.47.3)"
grep -qx "K2RX_INTEL_MAC=deferred" <<<"$sh" && grep -qx "K2RX_LINUX=deferred" <<<"$sh" \
    && grep -qx "K2RX_DEFERRED='Intel Mac app, Linux builds'" <<<"$sh" && grep -q "^K2RX_INTEL_MAC_REASON='0.47.3 is a fix-only rehearsal" <<<"$sh" \
    && pass "shell 0.47.3: both deferred, the human list, the reasons" || fail "shell 0.47.3" "$sh"
grep -qx "K2RX_DEFERRED=''" <<<"$(rx shell 0.47.4)" && pass "shell 0.47.4: nothing deferred" || fail "shell 0.47.4"
[ "$(rx gha 0.47.3)" = linux=deferred ] && [ "$(rx gha 0.47.4)" = linux=build ] && pass "gha: linux=deferred for 0.47.3, linux=build for 0.47.4" || fail "gha"
if rx leg 0.47 linux >/dev/null 2>"$work/e" || ! grep -q "is not x.y.z" "$work/e"; then fail "a non-x.y.z version query" "$(cat "$work/e")"; else pass "a query for a non-x.y.z version is refused"; fi
if rx leg 0.47.3 windows >/dev/null 2>&1; then fail "an unknown leg query"; else pass "a query for an unknown leg is refused (usage)"; fi

echo "Malformed files are refused, for every version (fail closed):"
T=$'\t'
bad_file() { # <label> <expected text> <content>
    printf '%s' "$3" > "$work/bad.tsv"
    if rx leg 0.47.4 linux --file "$work/bad.tsv" >/dev/null 2>"$work/e"; then fail "$1: accepted"; return; fi
    if grep -qF -- "$2" "$work/e"; then pass "$1"; else fail "$1" "$(cat "$work/e")"; fi
}
R="a reason in words here"
bad_file "3 fields" "want version, item, state, reason" "0.47.3${T}linux${T}deferred"$'\n'
bad_file "5 fields" "got 5" "0.47.3${T}linux${T}deferred${T}$R${T}x"$'\n'
bad_file "version v0.47.3" "is not x.y.z" "v0.47.3${T}linux${T}deferred${T}$R"$'\n'
bad_file "version 0.47" "is not x.y.z" "0.47${T}linux${T}deferred${T}$R"$'\n'
bad_file "version 0.047.3" "is not x.y.z" "0.047.3${T}linux${T}deferred${T}$R"$'\n'
bad_file "item windows" "item 'windows' is not one of" "0.47.3${T}windows${T}deferred${T}$R"$'\n'
bad_file "state skip" "state 'skip' is not one of" "0.47.3${T}linux${T}skip${T}$R"$'\n'
bad_file "a short reason" "the reason must be words" "0.47.3${T}linux${T}deferred${T}because"$'\n'
bad_file "a reason with a trailing space" "the reason must be words" "0.47.3${T}linux${T}deferred${T}$R "$'\n'
bad_file "a duplicate row" "0.47.3 linux is listed twice" "0.47.3${T}linux${T}deferred${T}$R"$'\n'"0.47.3${T}linux${T}done${T}$R"$'\n'
bad_file "CRLF" "carriage return" "0.47.3${T}linux${T}deferred${T}$R"$'\r\n'
bad_file "spaces, not tabs" "want version, item, state, reason" "0.47.3 linux deferred $R"$'\n'
rm -f "$work/bad.tsv"
if rx check --file "$work/bad.tsv" >/dev/null 2>&1; then fail "a missing file passes check"; else pass "check: a missing file fails"; fi

echo "Deferred vs done:"
printf '# c\n\n0.47.3\tintel-mac\tdone\t%s\n0.47.3\tlinux\tdeferred\t%s\n' "$R" "$R" > "$work/half.tsv"
[ "$(rx leg 0.47.3 intel-mac --file "$work/half.tsv")" = done ] && [ "$(rx leg 0.47.3 linux --file "$work/half.tsv")" = deferred ] \
    && grep -qx "K2RX_DEFERRED='Linux builds'" <<<"$(rx shell 0.47.3 --file "$work/half.tsv")" \
    && pass "Intel done, Linux deferred: only Linux is deferred" || fail "half done"

echo "The workflows' gate (release-legs.yml's script, run as GitHub runs it):"
python3 -I - "$ROOT/.github/workflows/release-legs.yml" > "$work/gate.sh" <<'PY'
import re, sys
s = open(sys.argv[1]).read()
m = re.search(r"      - name: Read it\n        id: read\n        env:\n(?:          .*\n)+        run: \|\n((?:          .*\n|\n)+)", s)
assert m, "no Read it step"
print("\n".join(l[10:] for l in m.group(1).split("\n")))
PY
gate() { # <dir> <event> <ref name> → prints the output line, or FAILED
    local dir="$1" out="$work/gh-out"
    : > "$out"
    if (cd "$dir" && EVENT="$2" REF_NAME="$3" GITHUB_OUTPUT="$out" bash "$work/gate.sh" >/dev/null 2>&1); then cat "$out"; else echo FAILED; fi
}
mkdir -p "$work/tag/scripts" "$work/old" "$work/badtag/scripts"
cp "$RX" "$ROOT/scripts/release-exceptions.tsv" "$work/tag/scripts/"
[ "$(gate "$work/tag" push v0.47.3)" = linux=deferred ] && pass "tag push v0.47.3 (deferred): linux=deferred (the build jobs skip; the run is green)" || fail "push v0.47.3" "$(gate "$work/tag" push v0.47.3)"
[ "$(gate "$work/tag" push v0.47.4)" = linux=build ] && pass "tag push v0.47.4 (not listed): linux=build" || fail "push v0.47.4"
[ "$(gate "$work/tag" workflow_dispatch v0.47.3)" = linux=build ] && pass "manual dispatch for v0.47.3: linux=build (how the leg is added later)" || fail "dispatch"
[ "$(gate "$work/old" push v0.46.20)" = linux=build ] && pass "a tag with no exception file: linux=build" || fail "old tag"
[ "$(gate "$work/tag" push v0.40.150a)" = linux=build ] && pass "a tag that isn't vX.Y.Z: linux=build" || fail "odd tag"
sed 's/^0\.47\.3\tlinux\tdeferred\t/0.47.3\tlinux\tdone\t/' "$ROOT/scripts/release-exceptions.tsv" > "$work/badtag/scripts/release-exceptions.tsv"
cp "$RX" "$work/badtag/scripts/"
[ "$(gate "$work/badtag" push v0.47.3)" = linux=done ] && pass "tag push of a version whose Linux leg is done: linux=done (builds)" || fail "done"
printf '0.47.3\tlinux\tlater\t%s\n' "$R" > "$work/badtag/scripts/release-exceptions.tsv"
[ "$(gate "$work/badtag" push v0.47.4)" = FAILED ] && pass "a malformed file at the tag: the gate fails (nothing builds, the run says why)" || fail "malformed at tag"

echo "sign-k2-node.sh's asset list (it reads the file):"
k2node() { K2_K2NODE_ASSETS_ONLY=1 K2_NODE_MAC_X64="$2" bash "$ROOT/scripts/sign-k2-node.sh" "$1" 2>/dev/null | tr '\n' ' '; }
[ "$(k2node 0.47.3 0)" = "k2-node-macos-aarch64 " ] && pass "0.47.3 (Linux deferred): the Mac k2-node only" || fail "0.47.3" "$(k2node 0.47.3 0)"
[ "$(k2node 0.47.4 1)" = "k2-node-linux-x86_64 k2-node-linux-aarch64 k2-node-macos-aarch64 k2-node-macos-x86_64 " ] \
    && pass "0.47.4 (not listed): both Linux k2-nodes and both Mac ones" || fail "0.47.4" "$(k2node 0.47.4 1)"
[ "$(k2node 0.46.20 0)" = "k2-node-linux-x86_64 k2-node-linux-aarch64 k2-node-macos-aarch64 " ] \
    && pass "0.46.20 (not listed): both Linux k2-nodes" || fail "0.46.20" "$(k2node 0.46.20 0)"

echo ""
echo "release-exceptions: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
