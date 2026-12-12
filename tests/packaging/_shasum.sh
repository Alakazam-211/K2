# A `shasum` for a machine that has none (Arch keeps it off PATH, in perl's
# own folder). The release and signing scripts these tests run call `shasum
# -a 256`: they run on a Mac, which has it. Sourced, never run.
#
#   . "$ROOT/tests/packaging/_shasum.sh"; need_shasum "$tmp"
#
# need_shasum <scratch dir>: nothing when there is a shasum. Else a stand-in
# over coreutils' sha256sum (the same lines, the same --check) goes first on
# PATH, in <scratch dir>/shasum-bin, and the test says so. With neither tool
# the test ends here and names them.
need_shasum() {
    command -v shasum >/dev/null 2>&1 && return 0
    command -v sha256sum >/dev/null 2>&1 || { echo "FAIL: this test needs shasum or sha256sum, and this machine has neither" >&2; exit 1; }
    mkdir -p "$1/shasum-bin"
    cat > "$1/shasum-bin/shasum" <<'SH'
#!/usr/bin/env bash
# tests/packaging/_shasum.sh: `shasum -a 256 …` by sha256sum.
[ "${1:-} ${2:-}" = "-a 256" ] || { echo "stand-in shasum: only -a 256, got: $*" >&2; exit 2; }
shift 2
exec sha256sum "$@"
SH
    chmod 755 "$1/shasum-bin/shasum"
    export PATH="$1/shasum-bin:$PATH"
    echo "(no shasum on this machine: sha256sum stands in for it)"
}
