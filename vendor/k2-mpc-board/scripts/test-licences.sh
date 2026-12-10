#!/bin/sh
# check-licences.sh's self-test (the kit's `mpc-tools licences`): an off-list licence fails, in
# any lock; NCSA passes only as libfuzzer-sys's licence, in a fuzz lock; our own path crates
# (k2-mpc-*) aren't judged, and any other path crate (a vendored copy) is, by its declared
# licence, which a licence file in its folder must back.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
CHECK=$HERE/check-licences.sh
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fails=0; n=0
try() { # $1: wanted exit; $2: main, fuzz or bridge; $3: a package name; $4: its licence; $5: its
  # source; $6: the text of a LICENSE file in its folder (a path crate's)
  n=$((n + 1))
  src=${5:-'"registry"'}
  rm -rf "$TMP/crate"; mkdir -p "$TMP/crate"
  [ -z "${6:-}" ] || printf '%s\n' "$6" > "$TMP/crate/LICENSE"
  printf '{"packages":[{"name":"%s","version":"1.0.0","source":%s,"license":"%s","manifest_path":"%s"}]}' \
    "$3" "$src" "$4" "$TMP/crate/Cargo.toml" > "$TMP/m.json"
  set +e; sh "$CHECK" "$2" "$TMP/m.json" >/dev/null 2>&1; rc=$?; set -e
  if [ "$rc" = "$1" ]; then echo "ok   $2 $3 $4: exit $rc"
  else echo "FAILED $2 $3 $4: wanted exit $1, got $rc"; fails=$((fails + 1)); fi
}
MIT="Permission is hereby granted, free of charge, to any person obtaining a copy"
MPL="Mozilla Public License Version 2.0"
try 0 main serde "MIT OR Apache-2.0"
try 0 main a "BSD-3-Clause"
try 1 main a "MPL-2.0"
try 1 fuzz a "MPL-2.0"
try 1 main a "GPL-3.0 OR MPL-2.0"
try 1 main libfuzzer-sys "(MIT OR Apache-2.0) AND NCSA"
try 1 fuzz other-crate "(MIT OR Apache-2.0) AND NCSA"
try 0 fuzz libfuzzer-sys "(MIT OR Apache-2.0) AND NCSA"
try 1 fuzz libfuzzer-sys "(MIT OR Apache-2.0) AND MPL-2.0"
try 0 main k2-mpc-board "MPL-2.0" null
try 1 main vendored-by-path "MPL-2.0" null
try 0 bridge redb "MIT OR Apache-2.0"
try 1 bridge a "MPL-2.0"
try 1 bridge libfuzzer-sys "(MIT OR Apache-2.0) AND NCSA"
try 0 bridge k2-mpc-base "MIT OR Apache-2.0" null
try 0 bridge vendored-by-path "MIT OR Apache-2.0" null "$MIT"
try 1 bridge vendored-by-path "MIT" null "$MPL"
try 1 bridge vendored-by-path "MIT" null
try 1 bridge vendored-by-path "MPL-2.0" null
try 1 bridge vendored-by-path "NONE" null
if [ "$fails" -gt 0 ]; then echo "check-licences self-test: $fails of $n failed"; exit 1; fi
echo "check-licences self-test: ok ($n cases)"
