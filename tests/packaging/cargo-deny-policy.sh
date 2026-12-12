#!/usr/bin/env bash
# cargo-deny-policy.sh — the app-wide cargo-deny gate without cargo: the
# root deny.toml holds the Kessel Steward's policy, and
# `scripts/ci/cargo-deny.sh offline` refuses an unpinned git dependency, a
# shipped crate missing from its list, a Cargo.lock no check covers and a
# SIDE tree whose lock is gone. The real cargo-deny run is
# `scripts/ci/checks.sh audit` (it needs the RustSec database). No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="$ROOT/scripts/ci/cargo-deny.sh"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "deny.toml holds the policy:"
rc=0; out="$(python3 - "$ROOT/deny.toml" <<'PY' 2>&1
import sys, tomllib
d = tomllib.load(open(sys.argv[1], "rb"))
errs = []
def want(cond, what):
    if not cond:
        errs.append(what)
g = d.get("graph", {})
want(g.get("exclude-dev") is True, "graph.exclude-dev = true")
want("all-features" not in g, "no graph.all-features")
want(set(g.get("targets", [])) == {"x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-pc-windows-msvc"},
     f"graph.targets = the shipped targets, got {g.get('targets')}")
l = d.get("licenses", {})
want(sorted(l.get("allow", [])) == sorted([
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause",
    "ISC", "Zlib", "Unicode-3.0", "BSL-1.0", "0BSD", "CDLA-Permissive-2.0"]),
     f"licenses.allow = the Kessel allowlist, got {l.get('allow')}")
want(l.get("confidence-threshold") == 0.93, f"licenses.confidence-threshold = 0.93, got {l.get('confidence-threshold')}")
# The crate-scoped exceptions the Steward ruled, exactly: no version pins, no others.
ruled = {
    "notify": ["CC0-1.0"], "tiny-keccak": ["CC0-1.0"],
    "cssparser": ["MPL-2.0"], "cssparser-macros": ["MPL-2.0"], "selectors": ["MPL-2.0"],
    "dtoa-short": ["MPL-2.0"], "option-ext": ["MPL-2.0"],
}
ex = l.get("exceptions", [])
got = {e.get("crate"): e.get("allow") for e in ex}
want(len(ex) == len(ruled) and got == ruled and all(set(e) == {"crate", "allow"} for e in ex),
     f"licenses.exceptions = the ruled crate-scoped list, got {ex}")
want(not {"MPL-2.0", "CC0-1.0"} & set(l.get("allow", [])), "MPL-2.0 and CC0-1.0 never in licenses.allow")
want("private" not in l, "no licenses.private (our own crates are checked too)")
b = d.get("bans", {})
want({"crate": "epaint_default_fonts"} in b.get("deny", []), "bans.deny has epaint_default_fonts")
s = d.get("sources", {})
want(s.get("unknown-registry") == "deny", "sources.unknown-registry = deny")
want(s.get("unknown-git") == "deny", "sources.unknown-git = deny")
want(s.get("allow-registry") == ["https://github.com/rust-lang/crates.io-index"], "sources.allow-registry = crates.io only")
want(s.get("allow-git") == ["https://github.com/Alakazam-211/postal-bot"],
     f"sources.allow-git = postal-bot only (postal-sdk's S1 git pin, Kessel Steward 2026-11-17; every Sew crate is on crates.io since Sew 0.10.4), got {s.get('allow-git')}")
want(s.get("required-git-spec") == "rev", "sources.required-git-spec = rev")
want(d.get("advisories", {}).get("unused-ignored-advisory") == "warn", "advisories.unused-ignored-advisory = warn (the per-tree note stays on)")
want(l.get("unused-license-exception", "warn") == "warn", "the per-tree unused-exception note stays on")
for e in d.get("advisories", {}).get("ignore", []):
    want(isinstance(e, dict) and len(str(e.get("reason", "")).strip()) >= 20, f"advisory ignore {e!r} has a written reason")
for e in errs:
    print(e)
sys.exit(1 if errs else 0)
PY
)" || rc=$?
[ "$rc" = 0 ] && pass "licences, sources, graph and bans as ruled" || fail "deny.toml policy" "$out"

text="$(grep -v '^ *#' "$SCRIPT")"
[[ "$text" != *"--all-features"* ]] && pass "the gate never passes --all-features" || fail "--all-features" "scripts/ci/cargo-deny.sh passes it"
[[ "$text" == *'--config "$ROOT/deny.toml"'* ]] && pass "every run reads the root deny.toml" || fail "--config" "scripts/ci/cargo-deny.sh doesn't pass --config \$ROOT/deny.toml"

echo "offline checks:"
rc=0; out="$(bash "$SCRIPT" offline 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "the real tree passes" || fail "real tree" "rc=$rc $out"
# Every Cargo.lock in the repo: the root's, a SIDE tree's, or named with why not.
side=()
while IFS= read -r p; do side+=("$p"); done < <(sed -n '/^SIDE=(/,/^)/s/^ *"\([^"|]*\)[^"]*"$/\1/p' "$SCRIPT")
nlocks="$(git -C "$ROOT" ls-files -co --exclude-standard -- '*Cargo.lock' | grep -cE '(^|/)Cargo.lock$')"
nvendor="$(git -C "$ROOT" ls-files -co --exclude-standard -- 'vendor/*Cargo.lock' | grep -c 'Cargo.lock$')"
[[ "$out" == *"$nlocks Cargo.lock files: the root lock, ${#side[@]} SIDE trees checked here, $nvendor named with the reason they are not"* ]] \
    && pass "all $nlocks locks accounted for (${#side[@]} SIDE, $nvendor vendor)" || fail "lock count" "want $nlocks locks, ${#side[@]} SIDE, $nvendor vendor: $out"
[[ "$out" == *"not checked here: vendor/"*"another team's code"* ]] && pass "a vendor lock is printed with its reason" || fail "vendor reason" "$out"
for d in "${side[@]}"; do
    [ -f "$ROOT/$d/Cargo.lock" ] || fail "SIDE $d" "no $d/Cargo.lock in the repo"
done
[ "${#side[@]}" -ge 6 ] && pass "SIDE lists the app template and the third_party trees" || fail "SIDE list" "got ${#side[@]}: ${side[*]}"

# A fixture tree: a manifest, a lock and the five release build scripts.
SHA=85f5c87f93b301823629d920da5bc31015bd64b0
fixture() {
    local d="$tmp/$1"
    mkdir -p "$d/scripts/ci" "$d/scripts/lib" "$d/scripts/windows" "$d/crates/a"
    printf '[package]\nname = "a"\nversion = "0.1.0"\n\n[dependencies]\nfoo = { git = "https://example.test/foo", rev = "%s" }\n' "$SHA" > "$d/crates/a/Cargo.toml"
    printf '[[package]]\nname = "foo"\nversion = "0.1.0"\nsource = "git+https://example.test/foo?rev=%s#%s"\n' "$SHA" "$SHA" > "$d/Cargo.lock"
    printf 'ARGS=(\n    -p k2-daemon --bin k2-daemon\n    -p k2-ptyd --bin k2-ptyd\n)\n' > "$d/scripts/macos-daemon-helper-app.sh"
    printf 'cargo build --release --target "$T" -p k2-root-helper\n' > "$d/scripts/ci/build-linux-bins.sh"
    printf 'cargo build --release -p k5-cli --bin k5-cli "${args[@]}"\n' > "$d/scripts/lib/build-binaries.sh"
    printf 'cargo build --release -p k2-export --bin k2-export\n' > "$d/scripts/linux-ptyd-embed.sh"
    printf "Run 'cargo build k2-daemon' { cargo build --release -p k2-daemon }\n" > "$d/scripts/windows/build-nsis-release.ps1"
    local s
    for s in "${side[@]}"; do mkdir -p "$d/$s"; printf 'version = 4\n' > "$d/$s/Cargo.lock"; done
    mkdir -p "$d/vendor/other-team/fuzz"; printf 'version = 4\n' > "$d/vendor/other-team/fuzz/Cargo.lock"
    echo "$d"
}
refused() {
    local name="$1" want="$2" d="$3" rc=0 out
    out="$(bash "$SCRIPT" offline "$d" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && pass "$name refused" || fail "$name not refused" "rc=$rc $out"
}

d="$(fixture good)"
rc=0; out="$(bash "$SCRIPT" offline "$d" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "a pinned fixture passes" || fail "pinned fixture" "rc=$rc $out"

d="$(fixture branch)"
printf '[package]\nname = "a"\nversion = "0.1.0"\n\n[dependencies]\nfoo = { git = "https://example.test/foo", branch = "main" }\n' > "$d/crates/a/Cargo.toml"
refused "a branch dependency" "foo: git dependency not pinned by rev" "$d"

d="$(fixture shortrev)"
printf '[package]\nname = "a"\nversion = "0.1.0"\n\n[target.'"'"'cfg(unix)'"'"'.dependencies]\nfoo = { git = "https://example.test/foo", rev = "85f5c87" }\n' > "$d/crates/a/Cargo.toml"
refused "a short rev (target table)" "foo: git dependency not pinned by rev" "$d"

d="$(fixture tag)"
printf '[package]\nname = "a"\nversion = "0.1.0"\n\n[patch.crates-io]\nfoo = { git = "https://example.test/foo", rev = "%s", tag = "v1" }\n' "$SHA" > "$d/crates/a/Cargo.toml"
refused "a rev with a tag (patch table)" "foo: git dependency names a tag" "$d"

d="$(fixture lock)"
printf '[[package]]\nname = "foo"\nversion = "0.1.0"\nsource = "git+https://example.test/foo?branch=main#%s"\n' "$SHA" > "$d/Cargo.lock"
refused "a lock entry without its rev" "Cargo.lock foo 0.1.0: git source not locked" "$d"

d="$(fixture newcrate)"
printf 'cargo build --release --target "$T" -p k2-root-helper\ncargo build --release --target "$T" -p k2-new-worker\n' > "$d/scripts/ci/build-linux-bins.sh"
refused "a release crate missing from SHIPPED" "builds -p k2-new-worker for release, but it is not in SHIPPED" "$d"
d="$(fixture newmac)"
printf 'cargo build --release -p k5-cli --bin k5-cli "${args[@]}"\ncargo build --release -p k2-new-mac-tool\n' > "$d/scripts/lib/build-binaries.sh"
refused "a Mac build crate missing from SHIPPED" "scripts/lib/build-binaries.sh builds -p k2-new-mac-tool for release, but it is not in SHIPPED" "$d"

d="$(fixture newlock)"
mkdir -p "$d/tools/new-thing"; printf 'version = 4\n' > "$d/tools/new-thing/Cargo.lock"
refused "a Cargo.lock no check covers" "tools/new-thing/Cargo.lock: no check covers this lock" "$d"
d="$(fixture sidegone)"
rm "$d/${side[0]}/Cargo.lock"
refused "a SIDE tree whose lock is gone" "SIDE lists ${side[0]}, but ${side[0]}/Cargo.lock is gone" "$d"
d="$(fixture rootgone)"
rm "$d/Cargo.lock"
refused "a missing root lock" "the root lock is missing" "$d"
# In a git checkout the list comes from git: an untracked lock counts (it
# fails before it is committed), an ignored one does not.
d="$(fixture gitrepo)"
git -C "$d" init -q && git -C "$d" add -A
printf 'scratch/\n' > "$d/.gitignore"
mkdir -p "$d/scratch/x"; printf 'version = 4\n' > "$d/scratch/x/Cargo.lock"
rc=0; out="$(bash "$SCRIPT" offline "$d" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "a git checkout skips an ignored lock" || fail "ignored lock" "rc=$rc $out"
mkdir -p "$d/tools/untracked"; printf 'version = 4\n' > "$d/tools/untracked/Cargo.lock"
refused "an untracked new lock in a git checkout" "tools/untracked/Cargo.lock: no check covers this lock" "$d"

echo "stale exceptions and ignores (cargo-deny output per tree, stubbed):"
# The shipped package names, from the script's SHIPPED list.
pkgs=()
while IFS= read -r p; do pkgs+=("$p"); done < <(sed -n '/^SHIPPED=(/,/^)/s/^ *"[^:]*:\([^"]*\)"$/\1/p' "$SCRIPT")
[ "${#pkgs[@]}" = 15 ] && pass "15 shipped trees listed" || fail "shipped list" "got ${#pkgs[@]}: ${pkgs[*]}"
A1=RUSTSEC-2099-0001
A2=RUSTSEC-2099-0002
printf '[advisories]\nignore = [\n    { id = "%s", reason = "a test ignore with a long enough reason" },\n    { id = "%s", reason = "a test ignore with a long enough reason" },\n]\n\n[licenses]\nallow = ["MIT"]\n\n[[licenses.exceptions]]\ncrate = "alpha"\nallow = ["CC0-1.0"]\n\n[[licenses.exceptions]]\ncrate = "beta"\nallow = ["MPL-2.0"]\n' "$A1" "$A2" > "$tmp/deny-ex.toml"
# One tree output: the warning cargo-deny prints for each unused entry named
# (a crate for an exception, a RUSTSEC id for an ignore).
unused_log() {
    local c
    for c in "$@"; do
        case "$c" in
            RUSTSEC-*) printf 'warning[advisory-not-detected]: advisory was not encountered\n   ┌─ /job/src/deny.toml:3:13\n   │\n 3 │     { id = "%s", reason = "a test ignore with a long enough reason" },\n   │             ━━━━━━━━━━━━━━━━━ no crate matched advisory criteria\n\n' "$c" ;;
            *) printf 'warning[license-exception-not-encountered]: license exception was not encountered\n    ┌─ /job/src/deny.toml:5:10\n    │\n  5 │ crate = "%s"\n    │          ━━━━━ unmatched license exception\n\n' "$c" ;;
        esac
    done
    echo "advisories ok, bans ok, licenses ok, sources ok"
}
run_stale() { bash "$SCRIPT" stale "$tmp/$1" "$tmp/deny-ex.toml" 2>&1; }
stale_case() {
    local name="$1" want="$2" rc=0 out
    out="$(run_stale "$name")" || rc=$?
    if [ "$want" = ok ]; then
        [ "$rc" = 0 ] && pass "$name passes" || fail "$name" "rc=$rc $out"
    else
        [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] && pass "$name refused" || fail "$name not refused" "rc=$rc $out"
    fi
}
# Every entry used somewhere: alpha and A1 by the first tree only, beta and A2 by the last only.
mkdir -p "$tmp/used"
for i in "${!pkgs[@]}"; do
    if [ "$i" = 0 ]; then unused_log beta "$A2"; elif [ "$i" = 12 ]; then unused_log alpha "$A1"; else unused_log alpha beta "$A1" "$A2"; fi > "$tmp/used/${pkgs[$i]}.log"
done
stale_case used ok
# alpha unused in every tree (beta still used once): alpha is stale, beta is not.
mkdir -p "$tmp/stale"
for i in "${!pkgs[@]}"; do
    if [ "$i" = 3 ]; then unused_log alpha; else unused_log alpha beta; fi > "$tmp/stale/${pkgs[$i]}.log"
done
stale_case stale 'exception for "alpha" is unused in all 15 shipped trees'
out="$(run_stale stale)" || true
[[ "$out" != *'"beta"'* ]] && pass "an exception one tree uses is not called stale" || fail "beta called stale" "$out"
# A1 matches no tree (A2 matches one): A1 is stale, A2 is not.
mkdir -p "$tmp/staleignore"
for i in "${!pkgs[@]}"; do
    if [ "$i" = 7 ]; then unused_log "$A1"; else unused_log "$A1" "$A2"; fi > "$tmp/staleignore/${pkgs[$i]}.log"
done
stale_case staleignore "the advisory ignore $A1 matches none of the 15 shipped trees"
out="$(run_stale staleignore)" || true
[[ "$out" != *"$A2"* ]] && pass "an ignore one tree matches is not called stale" || fail "$A2 called stale" "$out"
# A tree with no output at all can't count as using anything.
mkdir -p "$tmp/missing"
cp "$tmp/used/"*.log "$tmp/missing/"
rm "$tmp/missing/${pkgs[5]}.log"
stale_case missing "no cargo-deny output for ${pkgs[5]}"
# The warnings in colour are still read.
mkdir -p "$tmp/colour"
for p in "${pkgs[@]}"; do unused_log alpha "$A2" | sed $'s/crate = /\e[1mcrate\e[0m = /; s/{ id = /{ \e[1mid\e[0m = /' > "$tmp/colour/$p.log"; done
stale_case colour 'exception for "alpha" is unused in all 15 shipped trees'
out="$(run_stale colour)" || true
[[ "$out" == *"advisory ignore $A2 matches none"* ]] && pass "a coloured ignore warning is read" || fail "coloured ignore" "$out"

echo "parallel check (stub cargo-deny):"
cat > "$tmp/stub-deny" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
echo "DENY $*" >> "$STUB_DENY_LOG"
[ "${1:-}" = "--version" ] && { echo "cargo-deny 0.20.2"; exit 0; }
manifest=""
sub=""
for a in "$@"; do
    if [ "$manifest" = "__next__" ]; then manifest="$a"; continue; fi
    case "$a" in
        --manifest-path) manifest="__next__" ;;
        fetch|check) sub="$a" ;;
    esac
done
if [ "$sub" = "fetch" ]; then
    [ "${STUB_DENY_FAIL_FETCH:-0}" = 1 ] && { echo "fetch boom" >&2; exit 1; }
    echo "advisories ok"
    exit 0
fi
if [ -n "${STUB_DENY_FAIL_MATCH:-}" ] && [[ "$manifest" == *"$STUB_DENY_FAIL_MATCH"* ]]; then
    echo "error[B001]: stub failure for $manifest" >&2
    exit 1
fi
echo "advisories ok, bans ok, licenses ok, sources ok"
STUB
chmod +x "$tmp/stub-deny"
cat > "$tmp/stub-cargo" <<'STUBC'
#!/usr/bin/env bash
set -euo pipefail
echo "CARGO $*" >> "$STUB_DENY_LOG"
[ "${STUB_CARGO_FAIL:-0}" = 1 ] && { echo "cargo fetch boom" >&2; exit 1; }
exit 0
STUBC
chmod +x "$tmp/stub-cargo"

for bad_j in 0 nope; do
    rc=0; CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS="$bad_j" STUB_DENY_LOG="$tmp/d-bad.log" bash "$SCRIPT" check "$tmp/stub-deny" >/dev/null 2>&1 || rc=$?
    [ "$rc" = 2 ] && pass "CARGO_DENY_JOBS=$bad_j refused" || fail "bad jobs $bad_j" "rc=$rc"
done

: > "$tmp/d-par.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=4 STUB_DENY_LOG="$tmp/d-par.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
n_total=$(( ${#pkgs[@]} + ${#side[@]} ))
n_locks=$(( 1 + ${#side[@]} ))
[ "$rc" = 0 ] \
    && [ "$(grep -c ' fetch db$' "$tmp/d-par.log")" = 1 ] \
    && [ "$(grep -c '^CARGO fetch --locked --manifest-path ' "$tmp/d-par.log")" = "$n_locks" ] \
    && [ "$(grep -c 'DENY --offline --locked .* check advisories bans licenses sources$' "$tmp/d-par.log")" = "$n_total" ] \
    && [[ "$out" == *"${#pkgs[@]} shipped crates and ${#side[@]} SIDE trees pass"* ]] \
    && pass "parallel check (jobs=4): 1 db prefetch + $n_locks locked cargo fetches + all $n_total trees checked with --offline" \
    || fail "parallel check ok" "rc=$rc $(cat "$tmp/d-par.log") $out"

: > "$tmp/d-ser.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=1 STUB_DENY_LOG="$tmp/d-ser.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
[ "$rc" = 0 ] \
    && [ "$(grep -c ' fetch db$' "$tmp/d-ser.log")" = 0 ] \
    && [ "$(grep -c '^CARGO fetch ' "$tmp/d-ser.log")" = 0 ] \
    && [ "$(grep -c 'DENY --locked .* check advisories bans licenses sources$' "$tmp/d-ser.log")" = "$n_total" ] \
    && pass "serial check (jobs=1): skips prefetch and runs all $n_total trees" \
    || fail "serial check" "rc=$rc $(cat "$tmp/d-ser.log") $out"

: > "$tmp/d-fship.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=4 STUB_DENY_FAIL_MATCH="crates/k2-node/Cargo.toml" STUB_DENY_LOG="$tmp/d-fship.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"FAILED for k2-node"* ]] && [[ "$out" == *"stub failure"* ]] \
    && pass "parallel check fails loudly when a shipped crate fails" \
    || fail "shipped fail" "rc=$rc $out"

: > "$tmp/d-fside.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=4 STUB_DENY_FAIL_MATCH="third_party/sew-proto/Cargo.toml" STUB_DENY_LOG="$tmp/d-fside.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"FAILED for third_party/sew-proto"* ]] \
    && pass "parallel check fails loudly when a SIDE tree fails" \
    || fail "side fail" "rc=$rc $out"

: > "$tmp/d-ffetch.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=4 STUB_DENY_FAIL_FETCH=1 STUB_DENY_LOG="$tmp/d-ffetch.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"FAILED fetching advisory database"* ]] \
    && [ "$(grep -c ' check ' "$tmp/d-ffetch.log")" = 0 ] \
    && pass "parallel check fails loudly when advisory prefetch fails" \
    || fail "fetch fail" "rc=$rc $out"

: > "$tmp/d-fcargo.log"
rc=0; out="$(CARGO_BIN="$tmp/stub-cargo" CARGO_DENY_JOBS=4 STUB_CARGO_FAIL=1 STUB_DENY_LOG="$tmp/d-fcargo.log" bash "$SCRIPT" check "$tmp/stub-deny" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"FAILED fetching locked crates"* ]] \
    && [ "$(grep -c ' check ' "$tmp/d-fcargo.log")" = 0 ] \
    && pass "parallel check fails loudly when locked cargo prefetch fails" \
    || fail "cargo fetch fail" "rc=$rc $out"

bash -n "$SCRIPT" && pass "bash -n cargo-deny.sh" || fail "bash -n" "syntax"

echo ""
echo "cargo-deny-policy: $pass passed, $fail failed"
[ "$fail" = 0 ]
