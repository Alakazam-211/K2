#!/usr/bin/env bash
# k2-successor.sh — the successor note ("K5 is ready") on K2's own update
# feed, with no K2 release. bash 3.2.
#
# 0.46.20 (the bridge, the last K2) shows "K5 is ready" only when its feed's
# latest.json and daemon-latest.json carry a `successor` block signed with
# an update key (U2), whose trusted comment names file:k2-successor.json and
# the MANIFEST's version (0.46.20). The block names K5's version, bundle id,
# a "what's changing" page and one download per OS, each with K5's own U2
# signature of that file (file:<the URL's file name>, version:<K5's>).
# Format and every check: crates/k2-release-keys/src/successor.rs. There
# are no K2 releases after 0.46.20, so this puts the block onto the k2-feed
# tag's two manifests in place (same version, same bytes otherwise).
#
#   bash scripts/k2-successor.sh make <out.json> --k5-version V --base k5|github|<https prefix>
#           (--platform TARGET=FILE=SIG)... [--min-receiver V] [--not-before UNIX|+<n>m|+<n>h|+<n>d]
#           [--why-url URL]
#   bash scripts/k2-successor.sh verify <successor.json>
#   bash scripts/k2-successor.sh approve <successor.json>
#   bash scripts/k2-successor.sh sign <successor.json> <out dir>
#   bash scripts/k2-successor.sh publish <successor.json> <k2-successor.json.sig2> [--only M] [--repo R] [--dry-run]
#   bash scripts/k2-successor.sh withdraw [--repo R] [--dry-run]
#   bash scripts/k2-successor.sh status [--repo R]
#   bash scripts/k2-successor.sh live [--k5-version V]
#
# make     Writes the block (no signature). FILE is K5's local release file
#          (its name goes in the URL: <base>/<name>), SIG its U2 minisig
#          (.sig2, raw or base64), checked here against FILE (file:<name>,
#          version:V) before anything else. --base k5 writes
#          https://k5.dev/download/v<V> (on 0.46.20's allow list, though no
#          k5.dev/download redirect is served today). Release notes use
#          --base github: https://github.com/Alakazam-211/K2/releases/download/v<V>
#          (GitHub redirects it to AlakazamLabs/K5; it stays this path when
#          the release repo's default flips). The 0.46.20 allow list is
#          frozen: https on exactly k5.dev, k2.dev or under
#          github.com/Alakazam-211/; dl.k5.dev itself is NOT on it.
#          minFrom is the bridge (brand/k2-bridge-version.txt). --why-url
#          defaults to https://k5.dev/k2-to-k5. --not-before starts the
#          offer later (see "Staged rollout").
# verify   The block as 0.46.20 reads it: shape and allow list
#          (scripts/successor-block.py), the "what's changing" page answers,
#          and every download is fetched over its public URL (https, up to 10
#          redirects, as the bridge fetches it) and its U2 signature checked
#          (file:<name>, version:<K5's>). Nothing is uploaded.
# approve  A note approval on the release Mac, for exactly this note's
#          bytes: `k2sign challenge <bridge> <the note's sha256, first 40 hex>
#          k2-successor.json` and one Touch ID / phone approval, which shows
#          that hash as its base (compare it with the one printed here). It
#          opens a session of its own for one signature of those bytes; the
#          signer also checks what the note says (notBefore at least 10 min out,
#          minReceiver absent or K5's version, K5's bundle id, downloads on
#          the allow-list signed by its own U2 key for that file and version).
#          The signer signs k2-successor.json for a version ONCE (its swap
#          guard): a second, different note for 0.46.20 is refused for good.
#          Make it final first.
# sign     Writes <out dir>/k2-successor.json (the canonical bytes) and
#          k2-successor.json.sig2 (U2, version:<bridge>), verified with the
#          source tree's update keys.
#          Every signature here (the note's, and each K5 download's in make,
#          verify, publish, status and live) must also be by U2
#          76CA14D3B7EE2B69 or U3 5101A5781A5102A4, the frozen set 0.46.20
#          trusts (sign-updater.sh k2u_bridge_ids); approve and sign refuse up
#          front on a Mac whose key isn't one (U2b): successor signing runs on
#          z3mbpZ.
# publish Reads the k2-feed manifests and v<bridge>'s, refuses unless the
#          feed is the bridge release's (nothing but a successor block apart),
#          checks the signature over the block (file:k2-successor.json,
#          version:<the manifests' version>), puts the block into both
#          manifests, uploads them (--clobber) and reads them back byte for
#          byte. --dry-run: everything but the upload.
#          --only daemon-latest.json: the note goes onto daemon-latest.json
#          alone (latest.json is left as it is, and must not carry another
#          note): K2 daemons read it and raise their handover floor, while no
#          app shows "K5 is ready" (the app reads latest.json). Then, after
#          the window, --only latest.json: refused unless daemon-latest.json
#          already carries this same note (the daemons' floor goes first).
#          Only the named manifest is uploaded and read back.
# withdraw Puts v<bridge>'s own manifest back onto k2-feed (no block) for
#          each manifest that carries a note (only those are uploaded) and
#          reads them back. Desktops that already switched stay on K5; the
#          others drop the note at their next feed read (the daemon's daily
#          refresh, or the app's check). The signed bytes stay valid, so the
#          same block can be published again (re-run publish with the same
#          two files).
# status   What each manifest carries now, one line each: no note, or a
#          note that verifies (printed). Exit 0 for no note, the same note on
#          both, or the staged step (daemon-latest.json only); exit 1 for a
#          note that doesn't verify, two different notes, latest.json alone
#          (apps would offer K5 before the daemons raised their floor), or a
#          feed that isn't the bridge release's.
# live     The release-order guard: exit 0 only when "K5 is ready" shows on
#          every 0.46.20 now. Both manifests are read from the public feed
#          URL 0.46.20 reads (brand/k2's update feed, not through gh), are
#          the bridge's version, and carry the same note, which verifies as
#          0.46.20 checks it (block shape, U2 signature) and whose notBefore
#          has passed (a dark note shows nothing yet). --k5-version V: the
#          note names K5 V or older. k5-feed.sh runs it before it moves
#          K5's pointers: K5's downloads never go live before the note.
#
# Staged rollout (our Macs first). 0.46.20 has no
# per-machine switch: the only lever is the block's signed notBefore, and
# the signer signs one block per K2 version. So: make the block with
# --not-before far enough out (e.g. +72h), publish it "dark": every 0.46.20
# verifies and keeps it but shows nothing (reason not_yet); check our own
# Macs see it (`/cli/successor`: name and version set, reason not_yet) and
# run `verify` from one of them; at notBefore it shows on every 0.46.20.
# Anything wrong in the window: withdraw. The download path itself is
# rehearsed before on a test build, since a dark block can't be downloaded.
#
# Env: K2_RELEASE_REPO (default Alakazam-211/K2), K2_UPDATER_SRC_ROOT (whose
# crates/k2-release-keys update keys verify; tests), K2SIGN_TEST_ROOT
# (tests). Exit: 0 done, 1 refused or failed, 2 usage.
# Tests: tests/packaging/k2-successor.sh (gh and curl stand-ins).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
# shellcheck source=scripts/lib/release-repo.sh
source "$HERE/lib/release-repo.sh"
# --base github's repo: the old name, frozen, NOT K2_RELEASE_REPO_DEFAULT.
# The bridge's allow list (SUCCESSOR_URL_ALLOW, compiled into every
# 0.46.x) takes github.com/Alakazam-211/ and nothing else on GitHub, and
# GitHub redirects that path to the repo's new name after the move; so the
# note keeps this path when the default flips (tests/packaging/
# k2-successor.sh runs make with the default flipped).
SUCCESSOR_GITHUB_REPO="Alakazam-211/K2"
# shellcheck source=scripts/lib/sign-updater.sh
source "$HERE/lib/sign-updater.sh"

FEED_TAG="k2-feed"
SUCCESSOR_ASSET="k2-successor.json"
MANIFESTS="latest.json daemon-latest.json"
JSONTOOL="$HERE/lib/successor-feed.py"
BLOCKTOOL="$HERE/successor-block.py"

die() { echo "k2-successor: $*" >&2; exit 1; }
usage() { sed -n '15,24p' "$0" | sed 's/^# //' >&2; exit 2; }
py() { python3 -I "$@"; }

bridge_version() {
    local v
    v="$(grep -v '^[[:space:]]*#' "$ROOT/brand/k2-bridge-version.txt" | grep -v '^[[:space:]]*$' | head -n 1 | tr -d ' ')"
    printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "brand/k2-bridge-version.txt holds no x.y.z line"
    printf '%s' "$v"
}
BRIDGE="$(bridge_version)"

# feed_tag_ok: the K2 feed tag is brand/k2's (scripts/k2-feed.sh owns it).
feed_tag_ok() {
    local url
    url="$(K2_BRAND_DIR=brand/k2 node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^BRAND_UPDATE_FEED='\\(.*\\)'\$/\\1/p")"
    case "$url" in
        "https://github.com/"*"/releases/download/$FEED_TAG/latest.json") ;;
        *) die "brand/k2's update feed is not the $FEED_TAG tag ($url)" ;;
    esac
}

# u2_check <file> <minisig> <asset> <version>: a U2 signature by one of the
# source tree's update keys, naming exactly file:<asset> and version:<version>,
# and by a key of the frozen bridge set (U2 or U3: k2u_bridge_ids), the only
# keys 0.46.20 will ever trust. A key added later (U2b, the other release
# Mac's) verifies against this tree but would never show on 0.46.20.
u2_check() {
    local out
    if ! out="$(k2u_verify_u2 "$1" "$2" "$3" "$4" 2>&1)"; then
        printf '%s\n' "$out" | sed 's/^/  /' >&2
        return 1
    fi
    if ! out="$(k2u_bridge_sig_check "$2" "$3's signature" 2>&1)"; then
        printf '%s\n' "$out" | sed 's/^/  /' >&2
        return 1
    fi
}

# this_mac_bridge_ok: this Mac's update key is in the bridge set, checked
# before an approval or a signature (the signer signs one note per version).
this_mac_bridge_ok() {
    local id
    id="$(k2u_slot_key_id u2)" || die "can't tell which update key this Mac signs with (above)"
    k2u_bridge_key_ok "$id" "this Mac's update key" || die "this Mac can't sign the successor note: successor signing runs on z3mbpZ"
}

# fetch <url> <file>: the public URL, as the bridge fetches it.
fetch() {
    curl -fsSL --proto '=https' --proto-redir '=https' --max-redirs 10 --connect-timeout 20 -o "$2" "$1"
}

# not_before <value>: unix seconds (as given, or now + <n>h / <n>d).
not_before() {
    case "$1" in
        +[0-9]*h) echo $(( $(date -u +%s) + ${1:1:${#1}-2} * 3600 )) ;;
        +[0-9]*m) echo $(( $(date -u +%s) + ${1:1:${#1}-2} * 60 )) ;;
        +[0-9]*d) echo $(( $(date -u +%s) + ${1:1:${#1}-2} * 86400 )) ;;
        [0-9]*) printf '%s\n' "$1" | grep -Eq '^[0-9]+$' || die "--not-before $1 is not unix seconds, +<n>m, +<n>h or +<n>d"; echo "$1" ;;
        *) die "--not-before $1 is not unix seconds, +<n>m, +<n>h or +<n>d" ;;
    esac
}

# block_ok <manifest> <dir>: the manifest's successor block verifies as 0.46.20
# checks it. Prints the key id. Exit 3 (no block) passes through.
block_ok() {
    local m="$1" d="$2" line kid mver rc=0
    line="$(py "$JSONTOOL" extract "$m" "$d")" || rc=$?
    [ "$rc" -eq 0 ] || return "$rc"
    kid="${line%% *}"; mver="${line#* }"
    py "$BLOCKTOOL" canonical "$d/successor.json" >"$d/canon.check" || die "$(basename "$m")'s successor block is not one 0.46.20 shows (above)"
    u2_check "$d/$SUCCESSOR_ASSET" "$d/$SUCCESSOR_ASSET.sig" "$SUCCESSOR_ASSET" "$mver" \
        || die "$(basename "$m")'s successor block: the signature does not verify (file:$SUCCESSOR_ASSET, version:$mver, the source tree's update keys)"
    echo "$kid"
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
DRY=0
WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-successor.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

case "$cmd" in
    make)
        [ $# -ge 1 ] || usage
        out="$1"; shift
        v=""; base=""; why="https://k5.dev/k2-to-k5"; extra=(); plats=()
        while [ $# -gt 0 ]; do
            case "$1" in
                --k5-version) [ $# -ge 2 ] || usage; v="$2"; shift 2 ;;
                --base) [ $# -ge 2 ] || usage; base="$2"; shift 2 ;;
                --why-url) [ $# -ge 2 ] || usage; why="$2"; shift 2 ;;
                --min-receiver) [ $# -ge 2 ] || usage; extra+=(--min-receiver "$2"); shift 2 ;;
                --not-before) [ $# -ge 2 ] || usage; extra+=(--not-before "$(not_before "$2")"); shift 2 ;;
                --platform) [ $# -ge 2 ] || usage; plats+=("$2"); shift 2 ;;
                *) usage ;;
            esac
        done
        [ -n "$v" ] || die "make needs --k5-version"
        printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "--k5-version $v is not x.y.z"
        case "$base" in
            k5) base="https://k5.dev/download/v$v" ;;
            github) base="https://github.com/$SUCCESSOR_GITHUB_REPO/releases/download/v$v" ;;
            https://*) ;;
            "") die "make needs --base k5|github|<https prefix>" ;;
            *) die "--base $base is not k5, github or an https prefix" ;;
        esac
        [ "${#plats[@]}" -gt 0 ] || die "make needs at least one --platform TARGET=FILE=SIG"
        pargs=()
        for p in "${plats[@]}"; do
            target="${p%%=*}"; rest="${p#*=}"; file="${rest%%=*}"; sig="${rest#*=}"
            [ -n "$target" ] && [ -n "$file" ] && [ -n "$sig" ] && [ "$rest" != "$p" ] && [ "$sig" != "$rest" ] \
                || die "--platform $p is not TARGET=FILE=SIG"
            [ -f "$file" ] || die "$file is not a file"
            [ -f "$sig" ] || die "$sig is not a file"
            u2_check "$file" "$sig" "$(basename "$file")" "$v" \
                || die "$sig is not K5 $v's U2 signature of $(basename "$file") (file:$(basename "$file"), version:$v)"
            pargs+=(--platform "$target=$file=$sig")
        done
        py "$JSONTOOL" make "$out" --k5-version "$v" --base "$base" --why-url "$why" --min-from "$BRIDGE" \
            ${extra[@]+"${extra[@]}"} "${pargs[@]}"
        py "$BLOCKTOOL" canonical "$out" >/dev/null || die "the block is not one 0.46.20 would show (above)"
        echo "k2-successor: $out is K5 $v for ${#plats[@]} platform(s), minFrom $BRIDGE; next: verify, approve, sign"
        exit 0 ;;
    verify)
        [ $# -eq 1 ] || usage
        blk="$1"
        py "$BLOCKTOOL" canonical "$blk" >/dev/null || die "$blk is not a block 0.46.20 would show (above)"
        v="$(py -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$blk")"
        why="$(py -c 'import json,sys; print(json.load(open(sys.argv[1]))["whyUrl"])' "$blk")"
        fetch "$why" "$WORK/why" || die "the \"what's changing\" page $why does not answer"
        echo "  ✓ $why answers"
        bad=0
        while IFS="$(printf '\t')" read -r target url sigb64; do
            name="${url%%[?#]*}"; name="${name##*/}"
            printf '%s' "$sigb64" >"$WORK/$target.sig"
            if ! fetch "$url" "$WORK/$target.file"; then
                echo "  ✗ $target: $url does not download" >&2; bad=1; continue
            fi
            if u2_check "$WORK/$target.file" "$WORK/$target.sig" "$name" "$v"; then
                echo "  ✓ $target: $url ($(wc -c <"$WORK/$target.file" | tr -d ' ') bytes) verifies (U2, file:$name, version:$v)"
            else
                echo "  ✗ $target: $url does not verify with its signature (file:$name, version:$v)" >&2; bad=1
            fi
        done < <(py -c '
import json, sys
b = json.load(open(sys.argv[1]))
for t, e in sorted(b["platforms"].items()):
    print("%s\t%s\t%s" % (t, e["url"], e["signature"]))' "$blk")
        [ "$bad" -eq 0 ] || die "a download is missing or doesn't verify (above): don't sign or publish this block"
        echo "k2-successor: every download in $blk is K5 $v's, signed"
        exit 0 ;;
    approve)
        [ $# -eq 1 ] || usage
        blk="$1"
        py "$BLOCKTOOL" canonical "$blk" >"$WORK/$SUCCESSOR_ASSET" || die "$blk is not a block 0.46.20 would show (above)"
        this_mac_bridge_ok
        note_sha="$(shasum -a 256 "$WORK/$SUCCESSOR_ASSET" | cut -d' ' -f1)"
        base="$(printf '%s' "$note_sha" | cut -c1-40)"
        # shellcheck source=scripts/lib/sign-approve.sh
        source "$HERE/lib/sign-approve.sh"
        st="$(k2u_k2sign status "$BRIDGE")" || die "k2sign status $BRIDGE failed (above)"
        signed="$(printf '%s' "$st" | k2sa_status_field signed)"
        case " $signed " in
            *" u2 $SUCCESSOR_ASSET "*|*"$SUCCESSOR_ASSET"*) die "the signer already signed a $SUCCESSOR_ASSET for $BRIDGE: it signs one per version. Publish that one (its .sig2) or nothing" ;;
        esac
        sa1_keys="$(printf '%s' "$st" | k2sa_status_field approvers.sa1)"
        legacy_ok="$(printf '%s' "$st" | k2sa_status_field approvers.legacy)"
        [ -n "$legacy_ok" ] || legacy_ok=true
        if [ -n "$sa1_keys" ]; then
            echo "k2-successor: approve the note for K2 $BRIDGE installs whose sha256 is $note_sha: the approval shows its first 40 hex, $base, as the base" >&2
            k2sa_open_signed "$BRIDGE" "$base" "$legacy_ok" 0 "" "" "" "$SUCCESSOR_ASSET" || die "no approval (above)"
        else
            cf="$WORK/challenge.json"; of="$WORK/approval.der"
            k2u_k2sign challenge "$BRIDGE" "$base" "$SUCCESSOR_ASSET" >"$cf" || die "the signer refused to issue a challenge (above)"
            nonce="$(py -c 'import json,sys; print(json.load(open(sys.argv[1]))["nonce"])' "$cf")" || die "the challenge is not JSON"
            printf '\n\033[1;33m══ Approval needed (Touch ID or your login password): the K5 note for K2 %s installs, sha256 %s (the base shows %s) ══\033[0m\n' "$BRIDGE" "$note_sha" "$base" >&2
            k2sa_run_helper "$cf" "$of" "$BRIDGE" "" || die "no approval (above)"
            k2u_k2sign approve "$nonce" <"$of" >/dev/null || die "the signer did not accept the approval (above)"
        fi
        echo "k2-successor: the signer approved one signature of this note (sha256 $note_sha) for $BRIDGE; next: sign"
        exit 0 ;;
    sign)
        [ $# -eq 2 ] || usage
        blk="$1"; out="$2"
        mkdir -p "$out"
        py "$BLOCKTOOL" canonical "$blk" >"$out/$SUCCESSOR_ASSET" || die "$blk is not a block 0.46.20 would show (above)"
        this_mac_bridge_ok
        k2u_sign u2 "$out/$SUCCESSOR_ASSET" "$SUCCESSOR_ASSET" "$BRIDGE" "$out/$SUCCESSOR_ASSET.sig2" raw \
            || die "the note was not signed (above)"
        u2_check "$out/$SUCCESSOR_ASSET" "$out/$SUCCESSOR_ASSET.sig2" "$SUCCESSOR_ASSET" "$BRIDGE" \
            || die "the signature does not verify with the source tree's update keys"
        echo "k2-successor: $out/$SUCCESSOR_ASSET.sig2 (U2, version:$BRIDGE); next: publish"
        exit 0 ;;
    live)
        K5V=""
        while [ $# -gt 0 ]; do
            case "$1" in
                --k5-version) [ $# -ge 2 ] || usage; K5V="${2#v}"; shift 2 ;;
                *) usage ;;
            esac
        done
        feed="$(K2_BRAND_DIR=brand/k2 node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^BRAND_UPDATE_FEED='\\(.*\\)'\$/\\1/p")"
        case "$feed" in
            "https://github.com/"*"/releases/download/$FEED_TAG/latest.json") ;;
            *) die "brand/k2's update feed is not the $FEED_TAG tag ($feed)" ;;
        esac
        base="${feed%/*}"
        mkdir -p "$WORK/live"
        for f in $MANIFESTS; do
            fetch "$base/$f" "$WORK/live/$f" || die "$base/$f can't be read (0.46.20 reads it there): no note is live"
            got="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/live/$f")" \
                || die "$base/$f is not JSON"
            [ "$got" = "$BRIDGE" ] || die "$base/$f names version '$got', not the bridge $BRIDGE"
            mkdir -p "$WORK/l-$f"
            set +e; kid="$(block_ok "$WORK/live/$f" "$WORK/l-$f")"; brc=$?; set -e
            [ "$brc" -ne 3 ] || die "$base/$f carries no successor note: 0.46.20 shows no \"K5 is ready\""
            [ "$brc" -eq 0 ] || die "$base/$f's note does not verify (above)"
        done
        cmp -s "$WORK/l-latest.json/$SUCCESSOR_ASSET" "$WORK/l-daemon-latest.json/$SUCCESSOR_ASSET" \
            || die "the two manifests at $base carry different notes"
        set -- $(py - "$WORK/l-latest.json/successor.json" "${K5V:-}" "$(date -u +%s)" <<'PY'
import json, sys
b = json.load(open(sys.argv[1]))
v, want, now = b.get("version", ""), sys.argv[2], int(sys.argv[3])
t = lambda s: tuple(int(x) for x in s.split("."))
nb = b.get("notBefore")
print(v, nb if nb is not None else 0, "newer" if want and t(v) > t(want) else "ok", "dark" if nb is not None and int(nb) > now else "shown")
PY
)
        [ $# -eq 4 ] || die "the live note's version and notBefore can't be read"
        [ "$3" = ok ] || die "the live note names K5 $1, newer than K5 $K5V"
        [ "$4" = shown ] || die "the note is live but dark until $(date -u -r "$2" '+%Y-%m-%d %H:%M UTC' 2>/dev/null || date -u -d "@$2" '+%Y-%m-%d %H:%M UTC') (its notBefore): 0.46.20 shows \"K5 is ready\" only then"
        echo "k2-successor: live: $base carries the note for K5 $1 (signed by $kid), it verifies as 0.46.20 checks it, and it shows now"
        exit 0 ;;
    publish|withdraw|status) ;;
    *) usage ;;
esac

# ── publish, withdraw, status: the k2-feed tag ──
BLK=""; SIG=""; ONLY=""
if [ "$cmd" = publish ]; then
    [ $# -ge 2 ] || usage
    BLK="$1"; SIG="$2"; shift 2
fi
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
        --dry-run) [ "$cmd" != status ] || usage; DRY=1; shift ;;
        --only) [ "$cmd" = publish ] && [ $# -ge 2 ] || usage; ONLY="$2"; shift 2 ;;
        *) usage ;;
    esac
done
case "$ONLY" in
    ""|latest.json|daemon-latest.json) ;;
    *) die "--only $ONLY: name latest.json or daemon-latest.json" ;;
esac
feed_tag_ok
k2_is_release_repo "$REPO" || die "$REPO is not the release repo ($K2_RELEASE_REPO_NAMES)"
REL="$WORK/release"; FEED="$WORK/feed"; NEW="$WORK/new"; BACK="$WORK/back"
mkdir -p "$REL" "$FEED" "$NEW" "$BACK"
gh release download "v$BRIDGE" -R "$REPO" -p latest.json -p daemon-latest.json -D "$REL" --clobber \
    || die "can't read v$BRIDGE's manifests from $REPO"
gh release download "$FEED_TAG" -R "$REPO" -p latest.json -p daemon-latest.json -D "$FEED" --clobber \
    || die "can't read the $FEED_TAG feed from $REPO"
for f in $MANIFESTS; do
    [ -f "$REL/$f" ] && [ -f "$FEED/$f" ] || die "$f is missing from v$BRIDGE or $FEED_TAG"
    got="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$FEED/$f")" || die "$FEED_TAG/$f is not JSON"
    [ "$got" = "$BRIDGE" ] || die "$FEED_TAG/$f names version '$got', not the bridge $BRIDGE: the note rides the bridge's feed only"
    py "$JSONTOOL" same "$REL/$f" "$FEED/$f" \
        || die "$FEED_TAG/$f is not v$BRIDGE's (beyond a note): put the release's back first (bash scripts/k2-feed.sh publish $BRIDGE)"
done

if [ "$cmd" = status ]; then
    rc=0; first=""
    for f in $MANIFESTS; do
        mkdir -p "$WORK/s-$f"
        set +e; kid="$(block_ok "$FEED/$f" "$WORK/s-$f")"; brc=$?; set -e
        case "$brc" in
            3) echo "  $FEED_TAG/$f: no note" ;;
            0) echo "  ✓ $FEED_TAG/$f: a note signed by $kid that 0.46.20 shows"
               [ -z "$first" ] && first="$f" ;;
            *) rc=1 ;;
        esac
    done
    if [ -n "$first" ]; then
        py "$JSONTOOL" summary "$FEED/$first" | sed 's/^/    /'
        a="$WORK/s-latest.json/$SUCCESSOR_ASSET"; b="$WORK/s-daemon-latest.json/$SUCCESSOR_ASSET"
        if [ -f "$a" ] && [ -f "$b" ]; then
            if cmp -s "$a" "$b"; then
                echo "  both manifests carry the same note"
            else
                echo "  ✗ the two manifests carry different notes" >&2; rc=1
            fi
        elif [ -f "$b" ]; then
            echo "  staged: only daemon-latest.json carries the note: daemons raise their handover floor, no app shows \"K5 is ready\" yet (next: publish --only latest.json)"
        else
            echo "  ✗ only latest.json carries the note: apps would offer K5 before the daemons raised their handover floor (publish it to daemon-latest.json too)" >&2; rc=1
        fi
    fi
    exit "$rc"
fi

if [ "$cmd" = publish ]; then
    [ -f "$BLK" ] && [ -f "$SIG" ] || die "publish needs the block and its .sig2"
    py "$BLOCKTOOL" canonical "$BLK" >"$NEW/$SUCCESSOR_ASSET" || die "$BLK is not a block 0.46.20 would show (above)"
    u2_check "$NEW/$SUCCESSOR_ASSET" "$SIG" "$SUCCESSOR_ASSET" "$BRIDGE" \
        || die "$SIG is not the U2 signature of this block for $BRIDGE (file:$SUCCESSOR_ASSET, version:$BRIDGE)"
    py -c '
import base64, sys
b = open(sys.argv[1], "rb").read().strip()
if not b.startswith(b"untrusted comment:"):
    b = base64.b64decode(b"".join(b.split()))
open(sys.argv[2], "wb").write(b + b"\n")' "$SIG" "$WORK/sig.raw" || die "$SIG is not a minisign signature"
    KID="$(k2u_key_id "$(sed -n 2p "$WORK/sig.raw")")"
    TARGETS="${ONLY:-$MANIFESTS}"
    for f in $TARGETS; do
        cp "$REL/$f" "$NEW/$f"
        py "$BLOCKTOOL" embed "$NEW/$f" "$BLK" "$KID" "$WORK/sig.raw" || die "could not put the note into $f"
        mkdir -p "$WORK/p-$f"
        block_ok "$NEW/$f" "$WORK/p-$f" >/dev/null || die "$f with the note does not verify"
    done
    if [ -n "$ONLY" ]; then
        # The manifest left as it is: what note it carries now, if any.
        other=latest.json; [ "$ONLY" = latest.json ] && other=daemon-latest.json
        mkdir -p "$WORK/o-$other"
        set +e; block_ok "$FEED/$other" "$WORK/o-$other" >/dev/null; orc=$?; set -e
        [ "$orc" -eq 0 ] || [ "$orc" -eq 3 ] || die "$FEED_TAG/$other carries a note that does not verify (above): withdraw first"
        same=0
        [ "$orc" -eq 0 ] && cmp -s "$WORK/o-$other/$SUCCESSOR_ASSET" "$WORK/p-$ONLY/$SUCCESSOR_ASSET" && same=1
        if [ "$ONLY" = latest.json ]; then
            [ "$same" -eq 1 ] || die "--only latest.json: $FEED_TAG/daemon-latest.json doesn't carry this note yet: publish it with --only daemon-latest.json first, so the daemons raise their handover floor before any app shows \"K5 is ready\""
        else
            [ "$orc" -eq 3 ] || [ "$same" -eq 1 ] || die "--only daemon-latest.json: $FEED_TAG/latest.json carries a different note: withdraw it first"
        fi
    fi
    what="the note (K5 $(py -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$BLK"), U2 $KID)"
else
    TARGETS=""
    for f in $MANIFESTS; do
        cp "$REL/$f" "$NEW/$f"
        cmp -s "$REL/$f" "$FEED/$f" || TARGETS="${TARGETS:+$TARGETS }$f"
    done
    if [ -z "$TARGETS" ]; then
        echo "k2-successor: $FEED_TAG carries no note (it is v$BRIDGE's, byte for byte); nothing changed"
        exit 0
    fi
    what="v$BRIDGE's own manifests (no note)"
fi

if [ "$DRY" -eq 1 ]; then
    echo "k2-successor: [dry] would upload $what to $FEED_TAG on $REPO: $TARGETS"
    exit 0
fi
up=(); pats=()
for f in $TARGETS; do up+=("$NEW/$f"); pats+=(-p "$f"); done
gh release upload "$FEED_TAG" -R "$REPO" --clobber "${up[@]}" || die "couldn't upload to $FEED_TAG"
gh release download "$FEED_TAG" -R "$REPO" "${pats[@]}" -D "$BACK" --clobber \
    || die "couldn't read $FEED_TAG back"
for f in $TARGETS; do
    cmp -s "$NEW/$f" "$BACK/$f" || die "$FEED_TAG/$f is not what was uploaded"
done
echo "k2-successor: $FEED_TAG on $REPO now carries $what in $TARGETS, read back byte for byte"
