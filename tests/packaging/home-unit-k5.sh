#!/usr/bin/env bash
# The Linux home unit (k2-daemon-home.service, Arch/Omarchy and the .deb)
# never makes ~/.k2 while ~/.k5 exists (the Steward's v2.4 review): after a
# Move back stopped between its step (a) and (b) there is no ~/.k2, the data
# is in ~/.k5, and an empty ~/.k2 would start K2 on nothing.
#
# The unit is run here as systemd would: its ConditionPathExists= lines
# (with %h the home, "!" for "must not exist"), then its ExecStart (only
# "/bin/mkdir -p <path>" is allowed). Both copies are checked: the Arch file
# and the .deb script's heredoc.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
fail=0
pass=0
die() { echo "home-unit-k5: FAILED: $*"; fail=1; }

unit_arch() { cat "$ROOT/packaging/arch/k2-daemon-home.service"; }
unit_deb() { awk '/k2-daemon-home.service" <<.HOME./{on=1; next} on && /^HOME$/{exit} on{print}' "$ROOT/scripts/package-daemon-deb.sh"; }

# run_unit <unit text> <home>: 0 when it ran, 1 when a condition held it back.
run_unit() {
    local text="$1" home="$2" line path
    while IFS= read -r line; do
        case "$line" in
            ConditionPathExists=*)
                path="${line#ConditionPathExists=}"
                if [[ "$path" == '!'* ]]; then
                    path="${path#!}"; path="${path//%h/$home}"
                    [[ -e "$path" || -L "$path" ]] && return 1
                else
                    path="${path//%h/$home}"
                    [[ -e "$path" ]] || return 1
                fi ;;
        esac
    done <<< "$text"
    line="$(grep '^ExecStart=' <<< "$text")"
    [[ "$line" == "ExecStart=/bin/mkdir -p %h/.k2" ]] || { die "unexpected ExecStart: $line"; return 1; }
    mkdir -p "$home/.k2"
    return 0
}

check() {
    local name="$1" text="$2" t
    [[ -n "$text" ]] || { die "$name: no unit text"; return; }
    t="$(mktemp -d)"
    # A first start: no ~/.k2, no ~/.k5: the unit makes ~/.k2.
    mkdir -p "$t/fresh"
    run_unit "$text" "$t/fresh" && [[ -d "$t/fresh/.k2" ]] || die "$name: a fresh home gets no ~/.k2"
    pass=$((pass + 1))
    # The crash row: Move back stopped after (a): no ~/.k2, the data in ~/.k5,
    # ~/.k2.k5link-<ts> -> ~/.k5. The unit must not make ~/.k2.
    mkdir -p "$t/aftera/.k5"
    echo data > "$t/aftera/.k5/k2.db"
    ln -s "$t/aftera/.k5" "$t/aftera/.k2.k5link-1800000000"
    if run_unit "$text" "$t/aftera"; then die "$name: the unit ran beside ~/.k5"; fi
    [[ ! -e "$t/aftera/.k2" && ! -L "$t/aftera/.k2" ]] || die "$name: ~/.k2 was made beside ~/.k5 after Move back's step (a)"
    pass=$((pass + 1))
    # K5's switch finished: ~/.k2 -> ~/.k5. Nothing made, nothing changed.
    mkdir -p "$t/moved/.k5"
    ln -s "$t/moved/.k5" "$t/moved/.k2"
    if run_unit "$text" "$t/moved"; then die "$name: the unit ran on K5's home"; fi
    [[ -L "$t/moved/.k2" ]] || die "$name: ~/.k2 is no longer the link"
    pass=$((pass + 1))
    # K2's own home: the unit runs and changes nothing.
    mkdir -p "$t/k2/.k2"
    run_unit "$text" "$t/k2" && [[ -d "$t/k2/.k2" ]] || die "$name: K2's own home"
    pass=$((pass + 1))
    rm -rf "$t"
}

check arch "$(unit_arch)"
check deb "$(unit_deb)"
[[ "$(unit_arch)" == "$(unit_deb)" ]] || die "the Arch and .deb home units differ"
pass=$((pass + 1))

# K5's own package (packaging/linux-brand.py): the unit makes the log folder
# and never a home, whatever is there. In ~/.k2 the log files made that
# folder on a computer that never had K2, and K5's daemon took it for K2's
# home.
k5="$ROOT/dist/arch-home-unit-k5"
trap 'rm -rf "$k5"' EXIT
K2_BRAND_DIR=brand/k5 python3 -I "$ROOT/packaging/linux-brand.py" arch --out "$k5" >/dev/null
line="$(grep '^ExecStart=' "$k5/k2-daemon-home.service")"
logs="$(sed -n 's|^StandardOutput=append:%h/\(.*\)/daemon.stdout.log$|\1|p' "$k5/k2-daemon.service")"
[[ -n "$logs" && "$logs" != .k2* && "$logs" != .k5* ]] || die "k5: the log folder: $logs"
[[ "$line" == "ExecStart=/bin/mkdir -p -m 0700 %h/${logs%/*} %h/$logs" ]] || die "k5: unexpected ExecStart: $line"
! grep -v '^#' "$k5/k2-daemon.service" "$k5/k2-daemon-home.service" | grep -q '%h/\.k[25]' || die "k5: a unit names a home"
t="$(mktemp -d)"
eval "$(sed "s|^ExecStart=/bin/||; s|%h|$t|g" <<< "$line")"
[[ -d "$t/$logs" && "$(ls -A "$t")" == .local ]] || die "k5: the unit made $(find "$t")"
rm -rf "$t"
pass=$((pass + 1))
if [[ $fail -ne 0 ]]; then exit 1; fi
echo "home-unit-k5: $pass passed"
