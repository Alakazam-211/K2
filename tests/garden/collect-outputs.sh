#!/usr/bin/env bash
# Tests for scripts/brand/collect-outputs.sh with a stand-in binary: a
# shell script that prints a page only when the owner token and the port
# are in the home folder it was "built" for, and else exits 69 as k5 does
# when it hands a form to the shell CLI. So:
# - for brand/xy (its own [machine] home) every form prints, and the count
#   line reads "<n> forms, <n> printed by the binary, 0 fell through";
# - for a brand that sets no home, the default brand's home is used;
# - the bite: collect-outputs planting in ~/.k2 under brand/xy (the way it
#   did before brands had homes of their own) fails on the count;
# - a form that falls through fails unless it is named, with a reason, in
#   collect-outputs-unprinted.txt; a named form that prints, a row with no
#   reason and a row that is no form fail too.
# Starts the script's stub daemon on a loopback port: run on K2 Compute (or
# CI), with GNU timeout. No CLI, no cargo.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

# The brand's home, read the way the build reads it (brand/k2's when unset).
home_of() {
    python3 -B - "$1" "$HERE/brand/k2" <<'PY'
import sys, tomllib
def home(folder):
    with open(folder + "/brand.toml", "rb") as f:
        return tomllib.load(f).get("machine", {}).get("home")
print(home(sys.argv[1]) or home(sys.argv[2]))
PY
}

# fake <file> <home> [<form that never prints>]: the stand-in binary.
fake() {
    cat > "$1" <<EOF
#!/bin/sh
[ -s "\$HOME/$2/heartbeat.token" ] && [ -s "\$HOME/$2/heartbeat.port" ] || exit 69
[ "\$*" = "${3:-}" ] && [ -n "${3:-}" ] && exit 69
echo "a page for: \$*"
EOF
    chmod +x "$1"
}

# root <dir>: a small tree for collect-outputs: a copy of scripts/brand (to
# patch), the repo's brands, and the first rows of each form list (the
# real lists are thousands of forms; the xy build runs them all).
root() {
    mkdir -p "$1/scripts" "$1/crates/k5-cli/src" "$1/cli/text/study"
    cp -R "$HERE/scripts/brand" "$1/scripts/brand"
    ln -s "$HERE/brand" "$1/brand"
    grep -v '^#' "$HERE/crates/k5-cli/src/help_native.txt" | sed -n 1,25p > "$1/crates/k5-cli/src/help_native.txt"
    grep -E '^[FCMZ]	' "$HERE/crates/k5-cli/src/help_captured.txt" | sed -n 1,25p > "$1/crates/k5-cli/src/help_captured.txt"
    for f in $(ls "$HERE/cli/text/study" | sed -n 1,12p); do cp "$HERE/cli/text/study/$f" "$1/cli/text/study/"; done
}
S0="$T/root"
root "$S0"

# run <root> <bin> <brand> <name>: collect-outputs; sets rc, out, err.
run() {
    rm -rf "$T/$4"
    mkdir -p "$T/$4"
    rc=0
    bash "$1/scripts/brand/collect-outputs.sh" "$2" "$3" "$T/$4/corpus" > "$T/$4/out" 2> "$T/$4/err" || rc=$?
    out="$(cat "$T/$4/out")"
    err="$(cat "$T/$4/err")"
}
total() { printf '%s\n' "$out" | sed -n 's/^collect-outputs: \([0-9]*\) forms, .*/\1/p'; }

XY="$HERE/brand/xy"
xy_home="$(home_of "$XY")"
case "$xy_home" in .k2|'') die "brand/xy should have a home of its own, not '$xy_home'" ;; esac
fake "$T/fake-xy" "$xy_home"

# brand/xy: every form prints, with the token in its own home.
run "$S0" "$T/fake-xy" "$XY" xy
[ "$rc" = 0 ] || die "brand/xy with the token in its home: rc $rc: $(printf '%s\n' "$err" | tail -5)"; ok
n="$(total)"
[ "${n:-0}" -gt 0 ] || die "no count line: $out"; ok
case "$out" in *"collect-outputs: $n forms, $n printed by the binary, 0 fell through"*) ok ;; *) die "xy count: $out" ;; esac
case "$out" in *"the token and the port are in ~/$xy_home (the brand's home: ~/$xy_home)"*) ok ;; *) die "xy home line: $out" ;; esac
case "$out" in *"expected $n ($n forms less 0 named in collect-outputs-unprinted.txt)"*) ok ;; *) die "xy expected: $out" ;; esac

# The bite: the token and the port planted in ~/.k2 under brand/xy.
B="$T/root-bite"
root "$B"
sed 's|^token_dir="\$S/home/\$khome"$|token_dir="$S/home/.k2"|' "$HERE/scripts/brand/collect-outputs.sh" > "$B/scripts/brand/collect-outputs.sh"
grep -qx 'token_dir="$S/home/.k2"' "$B/scripts/brand/collect-outputs.sh" || die "the bite: no token_dir line to patch"; ok
run "$B" "$T/fake-xy" "$XY" bite
[ "$rc" = 1 ] || die "the token in ~/.k2 under brand/xy passed (rc $rc): $out"; ok
case "$err" in *"FAILED: the binary answered 0 forms, not the $n expected"*) ok ;; *) die "bite: $err" ;; esac
case "$out" in *"$n forms, 0 printed by the binary, $n fell through"*) ok ;; *) die "bite count: $out" ;; esac

# A brand that sets no home: the default brand's home.
NH="$T/brand-nohome"
mkdir -p "$NH"
awk '/^\[machine\]$/ { skip = 1; next } /^\[/ { skip = 0 } !skip' "$XY/brand.toml" > "$NH/brand.toml"
! grep -q '^\[machine\]' "$NH/brand.toml" || die "the no-home brand still has [machine]"
def_home="$(home_of "$NH")"
[ "$def_home" = "$(home_of "$HERE/brand/k2")" ] || die "no-home brand home $def_home"; ok
fake "$T/fake-def" "$def_home"
run "$S0" "$T/fake-def" "$NH" nohome
[ "$rc" = 0 ] || die "a brand with no home: rc $rc: $(printf '%s\n' "$err" | tail -5)"; ok
case "$out" in *"in ~/$def_home (the brand's home: ~/$def_home)"*) ok ;; *) die "no-home line: $out" ;; esac
# brand/xy's binary under that brand finds no token: the run fails.
run "$S0" "$T/fake-xy" "$NH" nohome-wrong
[ "$rc" = 1 ] || die "a binary built for another home passed: $out"; ok

# A form that never prints: refused unless named with a reason.
fake "$T/fake-one" "$xy_home" "study"
run "$S0" "$T/fake-one" "$XY" one
[ "$rc" = 1 ] || die "a form that fell through passed: $out"; ok
case "$err" in *"'xy study' fell through to the shell and is not named in"*) ok ;; *) die "one: $err" ;; esac
case "$err" in *"FAILED: the binary answered $((n - 1)) forms, not the $n expected"*) ok ;; *) die "one count: $err" ;; esac

R="$T/root-named"
root "$R"
printf 'study\tthe stand-in never prints it\n' >> "$R/scripts/brand/collect-outputs-unprinted.txt"
run "$R" "$T/fake-one" "$XY" named
[ "$rc" = 0 ] || die "a named form: rc $rc: $err"; ok
case "$out" in *"$n forms, $((n - 1)) printed by the binary, 1 fell through"*) ok ;; *) die "named count: $out" ;; esac
case "$out" in *"expected $((n - 1)) ($n forms less 1 named"*) ok ;; *) die "named expected: $out" ;; esac

# A named form that prints: a stale row.
run "$R" "$T/fake-xy" "$XY" stale
[ "$rc" = 1 ] || die "a stale row passed: $out"; ok
case "$err" in *"'xy study' printed, but"*"still names it"*) ok ;; *) die "stale: $err" ;; esac

# A row with no reason, and a row that is no form.
printf 'study\n' > "$R/scripts/brand/collect-outputs-unprinted.txt"
run "$R" "$T/fake-one" "$XY" noreason
[ "$rc" = 1 ] && [[ "$err" == *"'study' has no reason"* ]] || die "a row with no reason: rc $rc: $err"; ok
printf 'no such form here\tgone\n' > "$R/scripts/brand/collect-outputs-unprinted.txt"
run "$R" "$T/fake-xy" "$XY" noform
[ "$rc" = 1 ] && [[ "$err" == *"'no such form here' is not a form any more"* ]] || die "a row that is no form: rc $rc: $err"; ok

echo "collect-outputs: $pass checks passed"
