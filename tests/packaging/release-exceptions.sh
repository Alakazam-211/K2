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
printf '0.47.3\tlinux\tadding\t%s\n' "$R" > "$work/adding.tsv"
[ "$(rx leg 0.47.3 linux --file "$work/adding.tsv")" = adding ] && grep -qx "K2RX_DEFERRED='Linux builds'" <<<"$(rx shell 0.47.3 --file "$work/adding.tsv")" \
    && pass "adding (release-add-deferred.sh at work): still not shipped (in the deferred list)" || fail "adding"
if rx leg $'0.47.3\n' linux >/dev/null 2>&1; then fail "a version with a trailing newline is accepted"; else pass "a version with a trailing newline is refused (exact match)"; fi
printf '0.47.3\n\tlinux\tdeferred\t%s\n' "$R" > "$work/nl.tsv"
if rx check --file "$work/nl.tsv" >/dev/null 2>&1; then fail "a row split by a newline is accepted"; else pass "a row split by a newline is refused"; fi

echo "The committed check (release-exceptions.py committed; release.sh, k5-feed.sh, sign-k2-node.sh):"
g="$work/repo"
mkdir -p "$g/scripts"
cp "$RX" "$ROOT/scripts/release-exceptions.tsv" "$g/scripts/"
git -C "$g" init -q && git -C "$g" add -A && git -C "$g" -c user.name=t -c user.email=t@example.invalid commit -qm t
cm() { python3 -I "$g/scripts/release-exceptions.py" committed 2>&1; }
if cm >/dev/null; then pass "committed, unchanged: passes"; else fail "committed" "$(cm)"; fi
printf '0.47.4\tlinux\tdeferred\t%s\n' "$R" >> "$g/scripts/release-exceptions.tsv"
if ! cm >/dev/null && grep -q "differs from HEAD" <<<"$(cm)"; then pass "an edit in the working tree: refused"; else fail "working-tree edit" "$(cm)"; fi
git -C "$g" add scripts/release-exceptions.tsv
if ! cm >/dev/null && grep -q "differs from HEAD" <<<"$(cm)"; then pass "a staged, uncommitted edit: refused"; else fail "staged edit" "$(cm)"; fi
git -C "$g" show HEAD:scripts/release-exceptions.tsv > "$g/scripts/release-exceptions.tsv"
if ! cm >/dev/null && grep -q "staged, uncommitted" <<<"$(cm)"; then pass "staged, with the working tree put back to HEAD: still refused"; else fail "staged only" "$(cm)"; fi
git -C "$g" reset -q --hard
git -C "$g" update-index --assume-unchanged scripts/release-exceptions.tsv
printf '0.47.4\tlinux\tdeferred\t%s\n' "$R" >> "$g/scripts/release-exceptions.tsv"
if ! cm >/dev/null && grep -q "marked assume-unchanged" <<<"$(cm)"; then pass "assume-unchanged (git ls-files -v: h), with a hidden edit: refused"; else fail "assume-unchanged" "$(cm)"; fi
git -C "$g" update-index --no-assume-unchanged scripts/release-exceptions.tsv
git -C "$g" checkout -q -- scripts/release-exceptions.tsv
git -C "$g" update-index --skip-worktree scripts/release-exceptions.tsv
if ! cm >/dev/null && grep -q "marked skip-worktree" <<<"$(cm)"; then pass "skip-worktree (git ls-files -v: S): refused, even unedited"; else fail "skip-worktree" "$(cm)"; fi
git -C "$g" update-index --no-skip-worktree scripts/release-exceptions.tsv
cp "$RX" "$work/loose.py"; cp "$ROOT/scripts/release-exceptions.tsv" "$work/loose.tsv"
if python3 -I "$RX" committed --file "$work/loose.tsv" >/dev/null 2>&1; then fail "a file outside git passes"; else pass "a file outside any git checkout: refused"; fi
git -C "$g" rm -q --cached scripts/release-exceptions.tsv
if ! cm >/dev/null && grep -q "not committed (untracked)" <<<"$(cm)"; then pass "an untracked file: refused"; else fail "untracked" "$(cm)"; fi
git -C "$g" reset -q --hard
# The readers stop on it (sign-k2-node.sh here; k5-feed.sh in k5-feed.sh).
mkdir -p "$g/scripts/lib" "$g/crates/k2-root-proto/src"
cp "$ROOT/scripts/sign-k2-node.sh" "$g/scripts/"; cp "$ROOT/scripts/lib/release-repo.sh" "$ROOT/scripts/lib/wait-progress.sh" "$ROOT/scripts/lib/k2-signer.sh" "$ROOT/scripts/lib/brand-mark-gate.sh" "$g/scripts/lib/"
git -C "$g" add -A && git -C "$g" -c user.name=t -c user.email=t@example.invalid commit -qm t2
[ "$(K2_K2NODE_ASSETS_ONLY=1 bash "$g/scripts/sign-k2-node.sh" 0.47.3 2>/dev/null)" = k2-node-macos-aarch64 ] \
    && pass "sign-k2-node.sh, committed file: runs" || fail "sign-k2-node committed"
git -C "$g" update-index --skip-worktree scripts/release-exceptions.tsv
if out="$(K2_K2NODE_ASSETS_ONLY=1 bash "$g/scripts/sign-k2-node.sh" 0.47.3 2>&1)"; then fail "sign-k2-node.sh ran on a skip-worktree file" "$out"
else printf '%s' "$out" | grep -q "is not as committed (above): nothing signed" && pass "sign-k2-node.sh, skip-worktree file: stops before signing" || fail "sign-k2-node skip-worktree" "$out"; fi
git -C "$g" update-index --no-skip-worktree scripts/release-exceptions.tsv

echo "The workflows' gate (release-legs.yml's own scripts, run as GitHub runs them):"
python3 -I - "$ROOT/.github/workflows/release-legs.yml" "$work" <<'PY'
import re, sys
s, out = open(sys.argv[1]).read(), sys.argv[2]
for name, f in (("Which tag", "tag.sh"), ("Read it", "gate.sh")):
    m = re.search(r"      - name: " + name + r"\n        id: [a-z]+\n        env:\n(?:          .*\n)+        run: \|\n((?:          .*\n|\n)+?)(?=\n      - |\Z)", s)
    assert m, name
    open(out + "/" + f, "w").write("\n".join(l[10:] for l in m.group(1).split("\n")) + "\n")
PY
whichtag() { # <event> <ref name> <input tag>
    : > "$work/gh-out"; EVENT="$1" REF_NAME="$2" IN_TAG="$3" GITHUB_OUTPUT="$work/gh-out" bash "$work/tag.sh" >/dev/null 2>&1; cat "$work/gh-out"
}
[ "$(whichtag push v0.47.3 '')" = tag=v0.47.3 ] && [ "$(whichtag workflow_dispatch main v0.47.3)" = tag=v0.47.3 ] \
    && [ "$(whichtag workflow_dispatch main 'v0.47.3; rm -rf /')" = tag= ] && [ "$(whichtag push v0.40.150a '')" = tag= ] \
    && pass "which tag: the pushed tag, or the dispatch input; only vX.Y.Z is read" || fail "which tag"
# gate <at-tag file|-> <on-main file|-> <event> <tag> [ref input]: the output line, or FAILED: <message>
gate() {
    local d="$work/gate-$RANDOM" out="$work/gh-out"
    mkdir -p "$d/at-tag/scripts" "$d/on-main/scripts"
    [ "$1" = - ] || { cp "$RX" "$d/at-tag/scripts/"; cp "$1" "$d/at-tag/scripts/release-exceptions.tsv"; }
    [ "$2" = - ] || { cp "$RX" "$d/on-main/scripts/"; cp "$2" "$d/on-main/scripts/release-exceptions.tsv"; }
    : > "$out"
    if msg="$(cd "$d" && EVENT="$3" TAG="$4" IN_REF="${5:-}" GITHUB_OUTPUT="$out" bash "$work/gate.sh" 2>&1)"; then cat "$out"; else echo "FAILED: $msg"; fi
}
C="$ROOT/scripts/release-exceptions.tsv"
sed 's/^0\.47\.3\tlinux\tdeferred\t/0.47.3\tlinux\tadding\t/' "$C" > "$work/main-adding.tsv"
sed 's/^0\.47\.3\tlinux\tdeferred\t/0.47.3\tlinux\tdone\t/' "$C" > "$work/main-done.tsv"
[ "$(gate "$C" - push v0.47.3)" = linux=deferred ] && pass "tag push v0.47.3 (deferred at the tag): linux=deferred (the build jobs skip; the run is green)" || fail "push v0.47.3" "$(gate "$C" - push v0.47.3)"
[ "$(gate "$C" - push v0.47.4)" = linux=build ] && pass "tag push v0.47.4 (not listed): linux=build" || fail "push v0.47.4"
[ "$(gate - - push v0.46.20)" = linux=build ] && pass "a tag with no exception file: linux=build" || fail "old tag"
[ "$(gate "$C" - push '')" = linux=build ] && pass "no vX.Y.Z tag: linux=build" || fail "no tag"
r="$(gate "$C" "$C" workflow_dispatch v0.47.3)"
case "$r" in "FAILED: "*"Refused: v0.47.3's Linux builds are deferred"*"release-add-deferred.sh 0.47.3 linux"*) pass "manual run for v0.47.3, the default branch still deferred: REFUSED (red, says why)" ;; *) fail "dispatch, deferred" "$r" ;; esac
r="$(gate "$C" "$work/main-done.tsv" workflow_dispatch v0.47.3)"
case "$r" in "FAILED: "*"'done' on the default branch"*) pass "manual run for v0.47.3, the default branch says done: refused (nothing rebuilt over a shipped leg)" ;; *) fail "dispatch, done" "$r" ;; esac
r="$(gate "$C" - workflow_dispatch v0.47.3)"
case "$r" in "FAILED: "*"'missing' on the default branch"*) pass "manual run for v0.47.3, no file on the default branch: refused" ;; *) fail "dispatch, missing" "$r" ;; esac
[ "$(gate "$C" "$work/main-adding.tsv" workflow_dispatch v0.47.3)" = linux=build ] \
    && pass "manual run for v0.47.3, the default branch says adding (release-add-deferred.sh's commit): builds" || fail "dispatch, adding"
[ "$(gate "$C" "$work/main-adding.tsv" workflow_dispatch v0.47.3 v0.47.3)" = linux=build ] && [ "$(gate "$C" "$work/main-adding.tsv" workflow_dispatch v0.47.3 refs/tags/v0.47.3)" = linux=build ] \
    && pass "  ...with ref = the tag: builds" || fail "dispatch, ref = tag"
r="$(gate "$C" "$work/main-adding.tsv" workflow_dispatch v0.47.3 main)"
case "$r" in "FAILED: "*"not from ref 'main'"*) pass "  ...with ref main (arch-package's ref input): refused" ;; *) fail "dispatch, ref main" "$r" ;; esac
[ "$(gate "$C" "$C" workflow_dispatch v0.47.4)" = linux=build ] && pass "manual run for v0.47.4 (not listed): builds" || fail "dispatch 0.47.4"
[ "$(gate - - workflow_dispatch '')" = linux=build ] && pass "manual run with no tag (build only, nothing uploaded): builds" || fail "dispatch no tag"
[ "$(gate "$work/main-done.tsv" - push v0.47.3)" = linux=build ] && pass "tag push of a version whose Linux row is done at the tag: builds" || fail "done at tag"
printf '0.47.3\tlinux\tlater\t%s\n' "$R" > "$work/bad-at-tag.tsv"
case "$(gate "$work/bad-at-tag.tsv" - push v0.47.4)" in "FAILED: "*) pass "a malformed file at the tag: the gate fails (nothing builds, the run says why)" ;; *) fail "malformed at tag" ;; esac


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
