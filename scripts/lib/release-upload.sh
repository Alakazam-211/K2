# shellcheck shell=bash
# release-upload.sh — Step 9's GitHub release, its files sent by a few
# workers of our own with a bounded retry (0.47.6). Sourced by release.sh;
# bash 3.2-safe; sets no shell options.
#
#   k2_gh_release_upload <tag> <repo> <notes-file> [<gh flag>…] -- <file>…
#
# What `gh release create <tag> <files…>` did, in the same order: the
# release is made as a draft (nobody sees it, no "published" event), every
# file is uploaded to it, the uploads are checked, and only then is it
# published, with the same flags (GH_LATEST_FLAG). The differences:
#  - K2_RELEASE_UPLOAD_WORKERS (default 6, at most 8: GitHub's secondary
#    rate limits) upload at once, largest files first, each worker taking
#    the next-largest file whenever its queue is the lightest
#    (gh uploads 5 at a time, in the order given);
#  - a file whose upload fails is sent again, up to
#    K2_RELEASE_UPLOAD_ATTEMPTS times (default 3), K2_RELEASE_UPLOAD_RETRY_SECS
#    apart (default 5, then double), replacing a half-uploaded asset
#    (--clobber); a file that still fails fails the step;
#  - the files' asset names (their basenames, as GitHub would write them)
#    must be unique, checked before the draft is made;
#  - before publishing, the draft must list exactly these names, each
#    "uploaded" (not a half-uploaded "starter"), with the file's size and,
#    when GitHub gives one, its sha256 digest (a file named "path#label" is
#    read at its path); and fewer than 100 assets (gh lists 100 at most);
#  - one file that fails for good stops the other workers' next uploads.
# On a failure, and on Ctrl-C / TERM (k2_upload_kill, from release.sh's EXIT
# trap), the draft this call made is deleted (only while it is a draft;
# never the tag) with its temp dir, as gh release create does when an
# upload fails, so a re-run starts clean; nothing was ever published.
# K2_GH_BIN: the gh CLI (tests stub it).
#
# Before the call, release.sh decides between this and the one-shot `gh
# release create` with K2_RELEASE_UPLOAD_PARALLEL (1, the default | 0).

K2_UPLOAD_PIDS=""
K2_UPLOAD_DRAFT_TAG=""
K2_UPLOAD_DRAFT_REPO=""
K2_UPLOAD_SD=""

_k2up_gh() { "${K2_GH_BIN:-gh}" "$@"; }

# The size of a file given as "path" or "path#label".
_k2up_size() { local f="${1%%#*}"; wc -c < "$f" | tr -d ' '; }

# TERM to the tree, up to 3 s, then KILL to what is left (never an
# unbounded wait in an EXIT trap).
_k2up_tree_pids() {
    local kid
    printf '%s\n' "$1"
    for kid in $(pgrep -P "$1" 2>/dev/null); do _k2up_tree_pids "$kid"; done
}
_k2up_kill_tree() {
    local pid="$1" pids p i=0 alive
    pids="$(_k2up_tree_pids "$pid")"
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    while [ "$i" -lt 30 ]; do
        alive=""
        for p in $pids; do kill -0 "$p" 2>/dev/null && alive="$alive $p"; done
        [ -n "$alive" ] || return 0
        sleep 0.1
        i=$((i + 1))
    done
    pids="$pids $(_k2up_tree_pids "$pid")"
    for p in $pids; do kill -9 "$p" 2>/dev/null || true; done
    return 0
}

# _k2up_delete_draft <tag> <repo>: deletes the release <tag> only while it
# is a draft (never a published release; never the tag). 0 = deleted.
_k2up_delete_draft() {
    local d
    d="$(_k2up_gh release view "$1" --repo "$2" --json isDraft --jq .isDraft 2>/dev/null)" || return 1
    [ "$d" = true ] || return 1
    _k2up_gh release delete "$1" --repo "$2" --yes >/dev/null 2>&1
}

# The EXIT trap: stop the upload workers (and the uploads they run), then
# delete the draft this run made and its temp dir.
k2_upload_kill() {
    local p
    for p in $K2_UPLOAD_PIDS; do _k2up_kill_tree "$p"; done
    for p in $K2_UPLOAD_PIDS; do wait "$p" 2>/dev/null || true; done
    K2_UPLOAD_PIDS=""
    if [ -n "$K2_UPLOAD_DRAFT_TAG" ]; then
        if _k2up_delete_draft "$K2_UPLOAD_DRAFT_TAG" "$K2_UPLOAD_DRAFT_REPO"; then
            echo "  Step 9 stopped: the unpublished draft $K2_UPLOAD_DRAFT_TAG was deleted (the tag stays)." >&2
        else
            echo "  Step 9 stopped: check for an unpublished draft $K2_UPLOAD_DRAFT_TAG on $K2_UPLOAD_DRAFT_REPO (gh release delete $K2_UPLOAD_DRAFT_TAG --repo $K2_UPLOAD_DRAFT_REPO --yes)." >&2
        fi
        K2_UPLOAD_DRAFT_TAG=""
    fi
    if [ -n "$K2_UPLOAD_SD" ]; then rm -rf "$K2_UPLOAD_SD"; K2_UPLOAD_SD=""; fi
    return 0
}

# _k2up_check <mode> <list> [<assets.json>]: the asset names, sizes and
# sha256s of the files in <list> (one "path" or "path#label" per line).
#   names   0 = every asset name is unique
#   draft   0 = <assets.json> (gh release view --json assets) is exactly
#           these assets, each uploaded, the size and (when given) digest
#           matching
# Prints what is wrong.
_k2up_check() {
    python3 -I - "$@" <<'CHECK'
import hashlib, json, os, re, sys
mode, lst = sys.argv[1], sys.argv[2]
def gh_name(path):
    # GitHub writes characters outside these as "." in an asset's name.
    return re.sub(r"[^A-Za-z0-9._+@-]", ".", os.path.basename(path))
want = {}
dups = []
for line in open(lst, encoding="utf-8"):
    line = line.rstrip("\n")
    if not line:
        continue
    path = line.split("#", 1)[0]
    n = gh_name(path)
    if n in want:
        dups.append(n)
    want[n] = path
if dups:
    print("  ✗ two files would have the same asset name: %s" % ", ".join(sorted(set(dups))))
    sys.exit(1)
if mode == "names":
    sys.exit(0)
assets = json.load(open(sys.argv[3])).get("assets") or []
bad = []
if len(assets) >= 100:
    bad.append("the draft lists %d assets: gh shows 100 at most, so it can't be checked" % len(assets))
got = {}
for a in assets:
    if a.get("name") in got:
        bad.append("asset %s is listed twice" % a.get("name"))
    got[a.get("name")] = a
for n, path in sorted(want.items()):
    a = got.get(n)
    if a is None:
        bad.append("%s is missing" % n)
        continue
    if a.get("state", "uploaded") != "uploaded":
        bad.append("%s is %s, not uploaded" % (n, a.get("state")))
    size = os.path.getsize(path)
    if a.get("size") != size:
        bad.append("%s is %s bytes, the file %d" % (n, a.get("size"), size))
    dg = a.get("digest") or ""
    if dg.startswith("sha256:"):
        h = hashlib.sha256()
        with open(path, "rb") as f:
            for b in iter(lambda: f.read(1 << 20), b""):
                h.update(b)
        if dg[7:] != h.hexdigest():
            bad.append("%s's sha256 on GitHub is not the file's" % n)
for n in sorted(set(got) - set(want)):
    bad.append("%s is on the draft but was not sent" % n)
for b in bad:
    print("  ✗ " + b)
sys.exit(1 if bad else 0)
CHECK
}

# _k2up_one <tag> <repo> <file> <status-dir> <n>: one file, with retries.
_k2up_one() {
    local tag="$1" repo="$2" f="$3" sd="$4" n="$5" try=1 tries wait_s rc
    tries="${K2_RELEASE_UPLOAD_ATTEMPTS:-3}"
    wait_s="${K2_RELEASE_UPLOAD_RETRY_SECS:-5}"
    while :; do
        rc=0
        if [ "$try" = 1 ]; then
            _k2up_gh release upload "$tag" "$f" --repo "$repo" > "$sd/$n.out" 2>&1 || rc=$?
        else
            # A failed upload can leave a broken asset under the name.
            _k2up_gh release upload "$tag" "$f" --repo "$repo" --clobber > "$sd/$n.out" 2>&1 || rc=$?
        fi
        if [ "$rc" = 0 ]; then
            echo "$try" > "$sd/$n.ok"
            [ "$try" = 1 ] || echo "  uploaded ${f%%#*} (attempt $try)"
            return 0
        fi
        if [ "$try" -ge "$tries" ]; then
            echo "  ✗ upload of ${f%%#*} failed $try time(s): $(tail -c 300 "$sd/$n.out" | tr '\n' ' ')" >&2
            echo "$try" > "$sd/$n.failed"
            # The draft is going to be deleted: the other workers stop.
            : > "$sd/abort"
            return 1
        fi
        echo "  upload of ${f%%#*} failed (attempt $try of $tries): $(tail -c 200 "$sd/$n.out" | tr '\n' ' '); again in ${wait_s}s" >&2
        sleep "$wait_s"
        wait_s=$((wait_s * 2))
        try=$((try + 1))
    done
}

k2_gh_release_upload() {
    local tag="$1" repo="$2" notes="$3"
    shift 3
    local -a flags=() files=()
    while [ "$#" -gt 0 ] && [ "$1" != -- ]; do flags+=("$1"); shift; done
    [ "${1:-}" = -- ] || { echo "FATAL: k2_gh_release_upload: no -- before the files" >&2; return 2; }
    shift
    files=("$@")
    [ "${#files[@]}" -gt 0 ] || { echo "FATAL: k2_gh_release_upload: no files" >&2; return 2; }
    local workers="${K2_RELEASE_UPLOAD_WORKERS:-6}" tries="${K2_RELEASE_UPLOAD_ATTEMPTS:-3}"
    case "$workers" in [1-8]) ;; *) echo "FATAL: K2_RELEASE_UPLOAD_WORKERS must be 1 to 8 (got $workers)" >&2; return 2 ;; esac
    case "$tries" in [1-5]) ;; *) echo "FATAL: K2_RELEASE_UPLOAD_ATTEMPTS must be 1 to 5 (got $tries)" >&2; return 2 ;; esac
    local f i sd
    for f in "${files[@]}"; do
        [ -f "${f%%#*}" ] || { echo "FATAL: Step 9: ${f%%#*} is not a file" >&2; return 1; }
    done
    sd="$(mktemp -d "${TMPDIR:-/tmp}/k2-upload.XXXXXX")" || return 1
    K2_UPLOAD_SD="$sd"
    printf '%s\n' "${files[@]}" > "$sd/files.txt"
    if ! _k2up_check names "$sd/files.txt" >&2; then
        echo "FATAL: Step 9: the release's files would collide on GitHub (above); nothing was made." >&2
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi

    # 1. The draft (as gh release create makes it before its uploads). From
    # here until it is published, Ctrl-C / TERM deletes it (k2_upload_kill).
    K2_UPLOAD_DRAFT_TAG="$tag" K2_UPLOAD_DRAFT_REPO="$repo"
    if ! _k2up_gh release create "$tag" --repo "$repo" --title "$tag" --notes-file "$notes" --draft \
        ${flags[@]+"${flags[@]}"} > "$sd/create.out" 2>&1; then
        # Not ours to delete: whatever release is there already.
        K2_UPLOAD_DRAFT_TAG=""
        cat "$sd/create.out" >&2
        echo "FATAL: Step 9: gh release create $tag --draft failed (above); nothing was uploaded." >&2
        echo "  A draft $tag left by an earlier run? gh release delete $tag --repo $repo --yes (it keeps the tag)." >&2
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi

    # 2. Largest first, each to the worker with the fewest bytes so far.
    local -a load=() queue=()
    i=0
    while [ "$i" -lt "$workers" ]; do load[$i]=0; queue[$i]=""; i=$((i + 1)); done
    local n=0 w best size
    while IFS=$'\t' read -r size n; do
        [ -n "$n" ] || continue
        best=0 w=1
        while [ "$w" -lt "$workers" ]; do
            [ "${load[$w]}" -lt "${load[$best]}" ] && best=$w
            w=$((w + 1))
        done
        load[$best]=$(( ${load[$best]} + size ))
        queue[$best]="${queue[$best]} $n"
    done < <(i=0; for f in "${files[@]}"; do printf '%s\t%s\n' "$(_k2up_size "$f")" "$i"; i=$((i + 1)); done | sort -t "$(printf '\t')" -k1,1nr -k2,2n)
    echo "  uploading ${#files[@]} files to the draft, $workers at a time (largest first, up to $tries tries each)..."
    K2_UPLOAD_PIDS=""
    i=0
    while [ "$i" -lt "$workers" ]; do
        if [ -n "${queue[$i]}" ]; then
            (
                rc=0
                for n in ${queue[$i]}; do
                    [ ! -e "$sd/abort" ] || { rc=1; break; }
                    _k2up_one "$tag" "$repo" "${files[$n]}" "$sd" "$n" || rc=1
                done
                exit "$rc"
            ) &
            K2_UPLOAD_PIDS="$K2_UPLOAD_PIDS $!"
        fi
        i=$((i + 1))
    done
    local p bad=0
    for p in $K2_UPLOAD_PIDS; do wait "$p" || bad=1; done
    K2_UPLOAD_PIDS=""
    i=0
    while [ "$i" -lt "${#files[@]}" ]; do
        [ -f "$sd/$i.ok" ] || bad=1
        i=$((i + 1))
    done

    # 3. What the draft holds: these names, uploaded, the sizes and digests.
    if [ "$bad" = 0 ]; then
        if ! _k2up_gh release view "$tag" --repo "$repo" --json assets > "$sd/assets.json" 2>"$sd/view.err"; then
            echo "  ✗ can't list the draft's assets: $(head -c 300 "$sd/view.err")" >&2
            bad=1
        elif ! _k2up_check draft "$sd/files.txt" "$sd/assets.json" >&2; then
            echo "  ✗ the draft's assets don't match the files sent (above)" >&2
            bad=1
        fi
    fi
    if [ "$bad" != 0 ]; then
        echo "FATAL: Step 9: not every file reached the draft release $tag (above). It was never published; deleting the draft (the tag stays)." >&2
        _k2up_delete_draft "$tag" "$repo" \
            || echo "  (could not delete the draft $tag: delete it by hand before re-running: gh release delete $tag --repo $repo --yes)" >&2
        K2_UPLOAD_DRAFT_TAG=""
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi

    # 4. Published, with the same flags (as gh release create does last).
    # From here it is not a draft to delete on Ctrl-C.
    K2_UPLOAD_DRAFT_TAG=""
    if ! _k2up_gh release edit "$tag" --repo "$repo" --draft=false ${flags[@]+"${flags[@]}"} > "$sd/publish.out" 2>&1; then
        cat "$sd/publish.out" >&2
        echo "FATAL: Step 9: every file is on the draft $tag, but publishing it failed (above): publish it by hand: gh release edit $tag --repo $repo --draft=false ${flags[*]-}" >&2
        rm -rf "$sd"; K2_UPLOAD_SD=""
        return 1
    fi
    echo "  Released $tag with ${#files[@]} files."
    rm -rf "$sd"; K2_UPLOAD_SD=""
}
