#!/usr/bin/env bash
# The systemd home unit (k2-daemon-home.service, Arch and deb) makes ~/.k2
# before the daemon unit opens its log files there. The bridge rule (K5
# plan, link defeaters): when ~/.k2 has no entry and ~/.k5 is a folder,
# it makes the link ~/.k2 -> .k5, never a fresh, empty ~/.k2 beside the
# moved home. Every other layout gets exactly today's mkdir -p.
#
# Runs each copy's ExecStart= with systemd's own expansions done by hand
# (%h is the home, $$ is $), on throwaway homes. No systemd needed.
# Run: bash tests/packaging/home-unit-k5.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }

arch_line="$(grep '^ExecStart=' "$ROOT/packaging/arch/k2-daemon-home.service")"
deb_line="$(sed -n "/k2-daemon-home.service\" <<'HOME'/,/^HOME$/p" "$ROOT/scripts/package-daemon-deb.sh" | grep '^ExecStart=')"
[ -n "$arch_line" ] || die "no ExecStart= in the Arch home unit"
[ -n "$deb_line" ] || die "no ExecStart= in the deb home unit"
[ "$arch_line" = "$deb_line" ] || die "the Arch and deb home units differ: $arch_line / $deb_line"
pass=$((pass + 1))

# run_unit <home>: the ExecStart= command, as systemd would run it.
run_unit() {
    local cmd="${arch_line#ExecStart=}"
    cmd="${cmd//%h/$1}"
    cmd="${cmd//\$\$/\$}"
    eval "$cmd"
}

# No ~/.k2 and no ~/.k5: a fresh, real ~/.k2 (as always).
h="$T/fresh"; mkdir -p "$h"
run_unit "$h"
[ -d "$h/.k2" ] && [ ! -L "$h/.k2" ] || die "fresh: want a real ~/.k2"
pass=$((pass + 1))

# ~/.k2 a real folder: left as it is.
h="$T/real"; mkdir -p "$h/.k2"; : > "$h/.k2/k2.db"
run_unit "$h"
[ -d "$h/.k2" ] && [ ! -L "$h/.k2" ] && [ -f "$h/.k2/k2.db" ] || die "real: ~/.k2 changed"
pass=$((pass + 1))

# ~/.k2 a link to ~/.k5 (K5's finished move): left as it is.
h="$T/linked"; mkdir -p "$h/.k5"; ln -s .k5 "$h/.k2"
run_unit "$h"
[ "$(readlink "$h/.k2")" = ".k5" ] || die "linked: the link changed"
pass=$((pass + 1))

# No ~/.k2, ~/.k5 a folder (a move without its link): the link, not a folder.
h="$T/k5only"; mkdir -p "$h/.k5"; : > "$h/.k5/k2.db"
run_unit "$h"
[ -L "$h/.k2" ] && [ "$(readlink "$h/.k2")" = ".k5" ] || die "k5only: want ~/.k2 -> .k5, got $(ls -la "$h")"
[ -f "$h/.k2/k2.db" ] || die "k5only: the link does not reach the data"
pass=$((pass + 1))
# A second start finds the link and leaves it.
run_unit "$h"
[ "$(readlink "$h/.k2")" = ".k5" ] || die "k5only, second start: the link changed"
pass=$((pass + 1))

# A ~/.k5 FILE is not a home: a real ~/.k2 as always.
h="$T/k5file"; mkdir -p "$h"; : > "$h/.k5"
run_unit "$h"
[ -d "$h/.k2" ] && [ ! -L "$h/.k2" ] || die "k5file: want a real ~/.k2"
pass=$((pass + 1))

echo "home-unit-k5: $pass passed"
