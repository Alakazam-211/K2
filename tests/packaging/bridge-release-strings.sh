#!/usr/bin/env bash
# The bridge's release-artefact strings check (PRD bridge 6.4 and 18; T2c,
# T23): no test-rig or debug path in a release build, and none of the
# handover's words in a partner build.
#
#   tests/packaging/bridge-release-strings.sh [--brand ID] [--also WORD]... <file or folder>...
#   tests/packaging/bridge-release-strings.sh --self-test
#
# Every build: a file holding K2_TAKEOVER_RIG_SUCCESSOR, dev.k2.rig. (the
# handover's test-rig successor) or K2_DESKD_DEV_PEER_REQUIREMENT (the
# marker a debug k2-deskd carries, crates/k2-deskd-proto) is refused.
# A partner build (--brand other than k2 or k5; default: the id in
# $K2_BRAND_DIR/brand.toml, else k2): also k5-handover, takeover-pending,
# --retire-k2-vault-keys, --retire-k2-app-items, --k5-person-check and
# --k5-move-back (the handover's, and the daemon's person-check and Move
# back modes), k2-handoff.json (K5's handoff file), and
# takeover.json, k5-home-takeover, takeover-pending.json and "This
# computer runs K5 now" (the takeover marker's reader, its stop and the
# shell's guard), and "K5 Handover", dev.k5.app.handover and
# k2-retire (K5's receiver, checklist C11): the switch's words a partner build compiles out.
# --also WORD refuses WORD too, in any brand, for a check of one program
# (the k5 binary of brand k5 carries no shell guard: --also
# k5-home-takeover, though K5's daemon writes that marker).
#
# A folder is read as the files in it that start like a program (Mach-O,
# ELF or PE), so a whole K2.app can be named. The bytes are searched as
# they are (what `strings -a` prints, and the runs too short for it). It
# only reads: release.sh calls it on the built, signed K2.app (Step 3).
# Exit 0 clean, 1 a finding (each one named), 2 usage or nothing to read.
# --self-test runs it on made-up files (no cargo, no build).
set -euo pipefail
export LC_ALL=C

EVERY=(K2_TAKEOVER_RIG_SUCCESSOR dev.k2.rig. K2_DESKD_DEV_PEER_REQUIREMENT)
PARTNER=(k5-handover takeover-pending --retire-k2-vault-keys --retire-k2-app-items --k5-person-check --k5-move-back k2-handoff.json K2_TAKEOVER_RIG_SUCCESSOR
    takeover.json k5-home-takeover takeover-pending.json "This computer runs K5 now"
    "K5 Handover" dev.k5.app.handover k2-retire)

usage() { echo "usage: $0 [--brand ID] [--also WORD]... <file or folder>... | --self-test" >&2; exit 2; }

# is_program <file>: it starts like a Mach-O (thin or universal), ELF or PE file.
is_program() {
    local head
    head="$(head -c 4 "$1" 2>/dev/null | od -An -tx1 | tr -d ' \n')"
    case "$head" in
        cffaedfe|cefaedfe|feedfacf|feedface|cafebabe|bebafeca|7f454c46|4d5a*) return 0 ;;
    esac
    return 1
}

# scan <file> <word>...: each word the file holds, once, as 'word' (in
# its bytes) or 'word' (in a gzip member at byte N): the k5 program
# carries the shell CLI as one gzip member, which plain strings can't read.
scan() {
    python3 -I - "$@" <<'PY'
import sys, zlib
path, words = sys.argv[1], list(dict.fromkeys(sys.argv[2:]))
data = open(path, "rb").read()
parts = [("", data)]
at = data.find(b"\x1f\x8b\x08")
while at != -1 and len(parts) < 64:
    d = zlib.decompressobj(31)
    try:
        out = d.decompress(data[at:], 256 * 1024 * 1024)
    except zlib.error:
        out = b""
    if out:
        parts.append((" (in a gzip member at byte %d)" % at, out))
    at = data.find(b"\x1f\x8b\x08", at + 1)
for w in words:
    b = w.encode()
    for where, blob in parts:
        if b in blob:
            print("'%s'%s" % (w, where))
            break
PY
}

check() {
    local brand="" files=() also=() f
    while [ $# -gt 0 ]; do
        case "$1" in
            --brand) [ $# -ge 2 ] || usage; brand="$2"; shift 2 ;;
            --also) [ $# -ge 2 ] && [ -n "$2" ] || usage; also+=("$2"); shift 2 ;;
            --*) usage ;;
            *) files+=("$1"); shift ;;
        esac
    done
    [ ${#files[@]} -gt 0 ] || usage
    if [ -z "$brand" ]; then
        brand=k2
        if [ -n "${K2_BRAND_DIR:-}" ]; then
            brand="$(python3 -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["id"])' "$K2_BRAND_DIR/brand.toml")" \
                || { echo "bridge-release-strings: can't read the id in $K2_BRAND_DIR/brand.toml" >&2; exit 2; }
        fi
    fi
    case "$brand" in ''|*[!a-z0-9-]*) echo "bridge-release-strings: not a brand id: '$brand'" >&2; exit 2 ;; esac
    local needles=("${EVERY[@]}") partner=0
    if [ "$brand" != k2 ] && [ "$brand" != k5 ]; then
        partner=1
        needles+=("${PARTNER[@]}")
    fi
    needles+=(${also[@]+"${also[@]}"})
    local list=()
    for f in "${files[@]}"; do
        if [ -d "$f" ]; then
            while IFS= read -r -d '' x; do
                is_program "$x" && list+=("$x")
            done < <(find "$f" -type f -print0 | sort -z)
        elif [ -f "$f" ] && [ -r "$f" ]; then
            list+=("$f")
        else
            echo "bridge-release-strings: can't read $f" >&2
            exit 2
        fi
    done
    [ ${#list[@]} -gt 0 ] || { echo "bridge-release-strings: no program in ${files[*]}" >&2; exit 2; }
    local found=0 line
    for f in "${list[@]}"; do
        while IFS= read -r line; do
            echo "bridge-release-strings: $f holds $line" >&2
            found=$((found + 1))
        done < <(scan "$f" "${needles[@]}")
    done
    local what="the rig and debug markers"
    [ "$partner" = 1 ] && what="$what and the switch's words (partner build)"
    [ ${#also[@]} -gt 0 ] && what="$what and ${#also[@]} more word(s)"
    if [ "$found" -gt 0 ]; then
        echo "bridge-release-strings: REFUSED: $found finding(s) in ${#list[@]} file(s), brand $brand" >&2
        exit 1
    fi
    echo "bridge-release-strings: ok, brand $brand: ${#list[@]} file(s) hold none of $what"
}

self_test() {
    local here t pass=0 rc out
    here="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
    t="$(mktemp -d)"
    trap 'rm -rf "$t"' RETURN
    ok() { pass=$((pass + 1)); }
    die() { echo "FAIL: $*" >&2; exit 1; }
    run() { rc=0; out="$(bash "$here" "$@" 2>&1)" || rc=$?; }
    # mk <name> <magic hex> [<string>...]: a made-up program with the strings in it.
    mk() {
        local name="$1" magic="$2"; shift 2
        python3 - "$t/$name" "$magic" "$@" <<'PY'
import os, sys
path, magic = sys.argv[1], bytes.fromhex(sys.argv[2])
out = bytearray(magic) + os.urandom(64).replace(b"k", b"x").replace(b"K", b"x").replace(b"-", b"x")
for s in sys.argv[3:]:
    out += b"\0junk" + s.encode() + b"\0"
with open(path, "wb") as f:
    f.write(bytes(out))
PY
    }
    mk clean-elf 7f454c46 "K2 Daemon" "k2-daemon" "dev.k2.app.daemon"
    mk clean-macho cffaedfe "dev.k2.vault" "takeover"
    mk rig 7f454c46 "K2_TAKEOVER_RIG_SUCCESSOR"
    mk rigid cffaedfe "dev.k2.rig.successor"
    mk deskd-debug cffaedfe "anchor apple generic" "K2_DESKD_DEV_PEER_REQUIREMENT"
    mk serve 7f454c46 "k5-handover.sock" "takeover-pending.json" "--retire-k2-vault-keys" "--retire-k2-app-items"
    mk person 7f454c46 "usage: k2-daemon --k5-person-check"
    mk moveback 7f454c46 "k2-daemon --k5-move-back takes no other argument" "dev.k5.app/k2-handoff.json"
    mk glued 7f454c46 "xxk5-handover-servedxx"
    mk marker 7f454c46 "takeover.json" "k5-home-takeover" "This computer runs K5 now: its home is K5's"
    # A program carrying a shell script as a gzip member (as k5 does).
    python3 - "$t/gz" <<'PY'
import gzip, os, sys
body = gzip.compress(b"#!/usr/bin/env bash\n# marker k5-home-takeover\necho 'This computer runs K5 now'\n")
with open(sys.argv[1], "wb") as f:
    f.write(bytes.fromhex("7f454c46") + os.urandom(32).replace(b"k", b"x") + b"\0" + body + b"\0tail")
PY
    printf 'not a program\n' > "$t/notes.txt"

    run --brand k2 "$t/clean-elf" "$t/clean-macho"
    [ "$rc" = 0 ] && [[ "$out" == *"ok, brand k2: 2 file(s)"* ]] || die "clean files, brand k2: $rc $out"; ok
    run --brand xy "$t/clean-elf" "$t/clean-macho"
    [ "$rc" = 0 ] && [[ "$out" == *"(partner build)"* ]] || die "clean files, brand xy: $rc $out"; ok
    # The rig and the debug marker: refused in every brand.
    for b in k2 k5 xy; do
        for f in rig rigid deskd-debug; do
            run --brand "$b" "$t/clean-elf" "$t/$f"
            [ "$rc" = 1 ] && [[ "$out" == *"$t/$f holds"* ]] && [[ "$out" != *"clean-elf holds"* ]] \
                && [[ "$out" == *"REFUSED: 1 finding(s) in 2 file(s), brand $b"* ]] || die "$f, brand $b: $rc $out"; ok
        done
    done
    # The serve side's words: ours (k2 serves them, k5 reads them), never a partner's.
    run --brand k2 "$t/serve"
    [ "$rc" = 0 ] || die "the serve words in brand k2: $rc $out"; ok
    run --brand k5 "$t/serve"
    [ "$rc" = 0 ] || die "the serve words in brand k5: $rc $out"; ok
    run --brand xy "$t/serve"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 5 finding(s) in 1 file(s), brand xy"* ]] || die "the serve words in brand xy: $rc $out"; ok
    for n in k5-handover takeover-pending --retire-k2-vault-keys --retire-k2-app-items takeover-pending.json; do
        [[ "$out" == *"holds '$n'"* ]] || die "brand xy names $n: $out"; ok
    done
    # The daemon's person-check mode: brand k2's, never a partner's.
    run --brand k2 "$t/person"
    [ "$rc" = 0 ] || die "the person-check mode in brand k2: $rc $out"; ok
    run --brand xy "$t/person"
    [ "$rc" = 1 ] && [[ "$out" == *"holds '--k5-person-check'"* ]] && [[ "$out" == *"REFUSED: 1 finding(s)"* ]] \
        || die "the person-check mode in brand xy: $rc $out"; ok
    # Move back and K5's handoff file: brand k2's, never a partner's.
    run --brand k2 "$t/moveback"
    [ "$rc" = 0 ] || die "Move back in brand k2: $rc $out"; ok
    run --brand xy "$t/moveback"
    [ "$rc" = 1 ] && [[ "$out" == *"holds '--k5-move-back'"* ]] && [[ "$out" == *"holds 'k2-handoff.json'"* ]] \
        || die "Move back in brand xy: $rc $out"; ok
    # The takeover marker's reader and the shell's guard: ours, never a partner's.
    run --brand k2 "$t/marker"
    [ "$rc" = 0 ] || die "the marker words in brand k2: $rc $out"; ok
    run --brand xy "$t/marker"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 3 finding(s) in 1 file(s), brand xy"* ]] || die "the marker words in brand xy: $rc $out"; ok
    for n in takeover.json k5-home-takeover "This computer runs K5 now"; do
        [[ "$out" == *"holds '$n'"* ]] || die "brand xy names $n: $out"; ok
    done
    # K5's receiver (C11): brand k5's, never a partner's.
    mk receiver cffaedfe "Contents/Helpers/K5 Handover.app/Contents/MacOS" "dev.k5.app.handover" "k2-retire"
    run --brand k5 "$t/receiver"
    [ "$rc" = 0 ] || die "the receiver in brand k5: $rc $out"; ok
    run --brand xy "$t/receiver"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 3 finding(s) in 1 file(s), brand xy"* ]] || die "the receiver in brand xy: $rc $out"; ok
    run --brand xy "$t/glued"
    [ "$rc" = 1 ] || die "a word inside a longer run is still found: $rc $out"; ok
    # --also: one more word, in any brand (the k5 binary of brand k5 and
    # the shell guard's marker).
    run --brand k5 "$t/marker"
    [ "$rc" = 0 ] || die "the marker words in brand k5, no --also: $rc $out"; ok
    run --brand k5 --also k5-home-takeover --also "This computer runs K5 now" "$t/marker"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 2 finding(s) in 1 file(s), brand k5"* ]] || die "--also in brand k5: $rc $out"; ok
    run --brand k5 --also k5-home-takeover "$t/clean-elf"
    [ "$rc" = 0 ] && [[ "$out" == *"and 1 more word(s)"* ]] || die "--also on a clean file: $rc $out"; ok
    run --brand k5 --also k5-home-takeover --also "This computer runs K5 now" "$t/gz"
    [ "$rc" = 1 ] && [[ "$out" == *"holds 'k5-home-takeover' (in a gzip member at byte 37)"* ]] \
        && [[ "$out" == *"REFUSED: 2 finding(s)"* ]] || die "a word inside a gzip member: $rc $out"; ok
    run --brand xy "$t/gz"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 2 finding(s)"* ]] || die "partner words inside a gzip member: $rc $out"; ok
    run --brand k5 --also "" "$t/clean-elf"
    [ "$rc" = 2 ] || die "--also with no word: $rc $out"; ok
    # The rig's name counts once in a partner build, though both lists hold it.
    run --brand xy "$t/rig"
    [ "$rc" = 1 ] && [[ "$out" == *"REFUSED: 1 finding(s)"* ]] || die "the rig once: $out"; ok
    # A folder: only its programs are read (a whole bundle can be named).
    mkdir -p "$t/K2.app/Contents/MacOS" "$t/K2.app/Contents/Helpers/K2 Screen.app/Contents/MacOS"
    cp "$t/clean-macho" "$t/K2.app/Contents/MacOS/k2"
    cp "$t/notes.txt" "$t/K2.app/Contents/Info.plist"
    printf 'K2_DESKD_DEV_PEER_REQUIREMENT in a text file\n' > "$t/K2.app/Contents/notes.txt"
    run --brand k2 "$t/K2.app"
    [ "$rc" = 0 ] && [[ "$out" == *"1 file(s)"* ]] || die "a clean bundle: $rc $out"; ok
    cp "$t/deskd-debug" "$t/K2.app/Contents/Helpers/K2 Screen.app/Contents/MacOS/k2-deskd"
    run --brand k2 "$t/K2.app"
    [ "$rc" = 1 ] && [[ "$out" == *"K2 Screen.app/Contents/MacOS/k2-deskd holds 'K2_DESKD_DEV_PEER_REQUIREMENT'"* ]] || die "a debug deskd in the bundle: $rc $out"; ok
    # The brand from K2_BRAND_DIR.
    mkdir -p "$t/brand/xy"; printf 'id = "xy"\nschema = 1\n' > "$t/brand/xy/brand.toml"
    rc=0; out="$(K2_BRAND_DIR="$t/brand/xy" bash "$here" "$t/serve" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"brand xy"* ]] || die "the brand from K2_BRAND_DIR: $rc $out"; ok
    # Usage and nothing to read.
    for args in "" "--brand" "--brand X-Y $t/clean-elf" "--nope $t/clean-elf"; do
        # shellcheck disable=SC2086
        run $args
        [ "$rc" = 2 ] || die "args '$args': $rc $out"; ok
    done
    run --brand k2 "$t/missing"
    [ "$rc" = 2 ] && [[ "$out" == *"can't read"* ]] || die "a missing file: $rc $out"; ok
    mkdir -p "$t/empty"
    run --brand k2 "$t/empty"
    [ "$rc" = 2 ] && [[ "$out" == *"no program in"* ]] || die "a folder with no program: $rc $out"; ok
    # The words here are the code's own.
    local root
    root="$(cd "$(dirname "$here")/../.." && pwd)"
    grep -q 'pub const DEV_REQUIREMENT_MARKER: &str = "K2_DESKD_DEV_PEER_REQUIREMENT";' "$root/crates/k2-deskd-proto/src/lib.rs" || die "deskd's marker moved"; ok
    grep -q 'pub const SOCKET_NAME: &str = "k5-handover.sock";' "$root/crates/k2-client/src/k5_bridge/mod.rs" || die "the socket's name moved"; ok
    grep -q 'pub const PENDING_FILE: &str = "takeover-pending.json";' "$root/crates/k2-client/src/k5_bridge/pending.rs" || die "the pending flag's name moved"; ok
    grep -q 'pub const VAULT_MODE_ARG: &str = "--retire-k2-vault-keys";' "$root/crates/k2-client/src/k5_bridge/retire.rs" || die "the vault retire mode moved"; ok
    grep -q 'pub const APP_MODE_ARG: &str = "--retire-k2-app-items";' "$root/crates/k2-client/src/k5_bridge/retire.rs" || die "the app retire mode moved"; ok
    echo "bridge-release-strings self-test: $pass passed"
}

case "${1:-}" in
    --self-test) [ $# = 1 ] || usage; self_test ;;
    *) check "$@" ;;
esac
