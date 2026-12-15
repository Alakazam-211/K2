#!/usr/bin/env bash
# Step 9's uploads (scripts/lib/release-upload.sh, 0.47.6) with a stub gh:
#  - a draft first, every file uploaded to it, the draft checked, then
#    published with the release's flags (--latest=false here), never before;
#  - a few workers at once, largest file first;
#  - a failed upload is retried, a bounded number of times, with --clobber;
#    one that still fails fails the step: the draft is deleted, nothing is
#    published;
#  - a draft whose assets don't match the files is never published;
#  - release.sh calls it at Step 9 with GH_LATEST_FLAG (and keeps the
#    one-shot `gh release create` behind K2_RELEASE_UPLOAD_PARALLEL=0);
#  - k2_upload_kill (the EXIT trap) stops the workers.
# Never talks to GitHub. No skips.
#
# Run with: bash tests/packaging/release-upload.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Files of different sizes (the names say how big).
files="$tmp/files"
mkdir -p "$files"
for n in 9 3 7 1 5 8 2; do head -c "$((n * 1000))" /dev/zero > "$files/f$n.bin"; done
printf 'notes\n' > "$tmp/notes.md"
mkdir -p "$tmp/labelled"
head -c 4000 /dev/zero > "$tmp/labelled/installer.exe"

# The stub gh. STUB_FAIL_ONCE / STUB_FAIL_ALWAYS: files (basenames, comma
# list) whose upload fails the first time / every time. STUB_UPLOAD_SLEEP:
# each upload takes that long. STUB_VIEW_DROP=1: the draft lists one asset
# fewer. STUB_CREATE_FAIL=1 / STUB_EDIT_FAIL=1: those fail.
mkdir -p "$tmp/bin"
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
S="$STUB_STATE"
echo "gh $*" >> "$S/calls"
has() { case ",${2:-}," in *",$1,"*) return 0 ;; esac; return 1; }
case "$1 $2" in
    "release create")
        [ "${STUB_CREATE_FAIL:-0}" != 1 ] || { echo "HTTP 422: create refused (stub)" >&2; exit 1; }
        echo "CREATE $*" >> "$S/events"
        exit 0 ;;
    "release upload")
        f="$4"; p="${f%%#*}"; b="$(basename "$p")"
        n=$(( $(cat "$S/try-$b" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$S/try-$b"
        mkdir "$S/inflight-$b-$n"
        now="$(ls -d "$S"/inflight-* | wc -l | tr -d ' ')"
        [ "$now" -le "$(cat "$S/max" 2>/dev/null || echo 0)" ] || echo "$now" > "$S/max"
        case " $* " in *" --clobber "*) c=clobber ;; *) c=fresh ;; esac
        echo "START $b try=$n $c" >> "$S/events"
        [ -z "${STUB_UPLOAD_SLEEP:-}" ] || sleep "$STUB_UPLOAD_SLEEP"
        rmdir "$S/inflight-$b-$n"
        if has "$b" "${STUB_FAIL_ALWAYS:-}" || { has "$b" "${STUB_FAIL_ONCE:-}" && [ "$n" = 1 ]; }; then
            echo "HTTP 502: upload failed (stub)" >&2; exit 1
        fi
        cp "$p" "$S/uploaded/$b"
        echo "$f" >> "$S/labels"
        exit 0 ;;
    "release view")
        case " $* " in
            *" isDraft "*) if [ -e "$S/published" ] || [ "${STUB_PUBLISHED:-0}" = 1 ]; then echo false; else echo true; fi; exit 0 ;;
        esac
        # As gh release view --json assets: name, size, state, digest.
        python3 -I - "$S/uploaded" <<'VIEW'
import hashlib, json, os, sys
d = sys.argv[1]
env = os.environ.get
out = []
for n in sorted(os.listdir(d)):
    b = open(os.path.join(d, n), "rb").read()
    a = {"name": n, "size": len(b), "state": "uploaded", "digest": "sha256:" + hashlib.sha256(b).hexdigest()}
    if env("STUB_STARTER") == n: a["state"] = "starter"
    if env("STUB_DIGEST_BAD") == n: a["digest"] = "sha256:" + "0" * 64
    if env("STUB_RENAME") == n: a["name"] = n + ".x"
    if env("STUB_NO_DIGEST") == "1": a["digest"] = None
    out.append(a)
if env("STUB_VIEW_DROP") == "1": out = out[1:]
print(json.dumps({"assets": out}))
VIEW
        exit 0 ;;
    "release delete") echo "DELETE $*" >> "$S/events"; exit 0 ;;
    "release edit")
        [ "${STUB_EDIT_FAIL:-0}" != 1 ] || { echo "HTTP 500: edit failed (stub)" >&2; exit 1; }
        : > "$S/published"
        echo "PUBLISH $*" >> "$S/events"; exit 0 ;;
esac
echo "stub gh: unexpected $*" >&2
exit 2
STUB
chmod +x "$tmp/bin/gh"

# up <name> [env…] -- <files…>: k2_gh_release_upload v9.9.9; echoes its rc.
up() {
    local name="$1"; shift
    local -a envs=()
    while [ "$1" != -- ]; do envs+=("$1"); shift; done
    shift
    export STUB_STATE="$tmp/st-$name"
    rm -rf "$STUB_STATE"; mkdir -p "$STUB_STATE/uploaded"
    : > "$STUB_STATE/events"; : > "$STUB_STATE/calls"
    local rc=0
    env PATH="$tmp/bin:$PATH" K2_RELEASE_UPLOAD_RETRY_SECS=0 ${envs[@]+"${envs[@]}"} bash -c 'set -euo pipefail
        source "$1/scripts/lib/release-upload.sh"; shift
        k2_gh_release_upload v9.9.9 owner/repo "$@"' _ "$ROOT" "$tmp/notes.md" --latest=false -- "$@" > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
ev() { cat "$tmp/st-$1/events"; }
ALL=("$files"/f*.bin)

echo "every file reaches the draft, then it is published:"
rc="$(up ok K2_RELEASE_UPLOAD_WORKERS=3 STUB_UPLOAD_SLEEP=0.3 -- "${ALL[@]}" "$tmp/labelled/installer.exe#A label")"
[ "$rc" = 0 ] && pass "exit 0" || fail "ok rc=$rc" "$(cat "$tmp/out-ok")"
[ "$(head -1 "$tmp/st-ok/events" | cut -c1-6)" = CREATE ] && grep -q -- "--draft" "$tmp/st-ok/events" && grep -q -- "--title v9.9.9 --notes-file $tmp/notes.md" "$tmp/st-ok/events" \
    && pass "a draft first (title, notes)" || fail "draft" "$(ev ok)"
[ "$(tail -1 "$tmp/st-ok/events")" = "PUBLISH release edit v9.9.9 --repo owner/repo --draft=false --latest=false" ] \
    && grep -q -- "CREATE .*--draft --latest=false" "$tmp/st-ok/events" \
    && pass "published last, with the release's own flags (--latest=false on both)" || fail "publish" "$(ev ok)"
[ "$(grep -c '^START ' "$tmp/st-ok/events")" = 8 ] && ! grep -q "try=2" "$tmp/st-ok/events" \
    && pass "each file uploaded once" || fail "upload count" "$(ev ok)"
grep -qx "$tmp/labelled/installer.exe#A label" "$tmp/st-ok/labels" && pass "a file#label goes up with its label" || fail "label" "$(cat "$tmp/st-ok/labels")"
max="$(cat "$tmp/st-ok/max")"
[ "$max" -ge 2 ] && [ "$max" -le 3 ] && pass "3 workers: up to 3 uploads at once (saw $max)" || fail "concurrency" "max=$max"
[ "$(grep '^START ' "$tmp/st-ok/events" | head -3 | awk '{print $2}' | sort | tr '\n' ' ')" = "f7.bin f8.bin f9.bin " ] \
    && pass "the three largest start first" || fail "largest first" "$(ev ok)"
rc="$(up serial K2_RELEASE_UPLOAD_WORKERS=1 -- "${ALL[@]}")"
[ "$rc" = 0 ] && [ "$(grep '^START ' "$tmp/st-serial/events" | awk '{print $2}' | tr '\n' ' ')" = "f9.bin f8.bin f7.bin f5.bin f3.bin f2.bin f1.bin " ] \
    && pass "one worker: largest to smallest" || fail "serial order rc=$rc" "$(ev serial)"

echo "a failed upload is retried, a bounded number of times:"
rc="$(up once STUB_FAIL_ONCE=f5.bin -- "${ALL[@]}")"
[ "$rc" = 0 ] && grep -q "^START f5.bin try=1 fresh" "$tmp/st-once/events" && grep -q "^START f5.bin try=2 clobber" "$tmp/st-once/events" \
    && grep -q "upload of $files/f5.bin failed (attempt 1 of 3)" "$tmp/out-once" && tail -1 "$tmp/st-once/events" | grep -q '^PUBLISH ' \
    && pass "a file that fails once goes again (--clobber: a half-uploaded asset is replaced), then the release is published" \
    || fail "once rc=$rc" "$(ev once; cat "$tmp/out-once")"
rc="$(up always STUB_FAIL_ALWAYS=f3.bin -- "${ALL[@]}")"
[ "$rc" = 1 ] && [ "$(grep -c '^START f3.bin ' "$tmp/st-always/events")" = 3 ] && ! grep -q '^PUBLISH ' "$tmp/st-always/events" \
    && grep -q '^DELETE release delete v9.9.9 --repo owner/repo --yes$' "$tmp/st-always/events" \
    && grep -q "FATAL: Step 9: not every file reached the draft release v9.9.9" "$tmp/out-always" \
    && pass "a file that always fails: 3 tries (K2_RELEASE_UPLOAD_ATTEMPTS), the step fails, the draft is deleted, never published" \
    || fail "always rc=$rc" "$(ev always; cat "$tmp/out-always")"
! grep -q -- "--cleanup-tag" "$tmp/st-always/calls" && pass "the tag is never deleted with the draft" || fail "cleanup-tag" "$(cat "$tmp/st-always/calls")"
rc="$(up abort K2_RELEASE_UPLOAD_WORKERS=1 STUB_FAIL_ALWAYS=f9.bin -- "${ALL[@]}")"
[ "$rc" = 1 ] && [ "$(grep -c '^START ' "$tmp/st-abort/events")" = 3 ] && grep -q '^DELETE ' "$tmp/st-abort/events" \
    && pass "a file that fails for good stops the next uploads (the draft is deleted anyway)" || fail "abort rc=$rc" "$(ev abort)"
rc="$(up always5 STUB_FAIL_ALWAYS=f3.bin K2_RELEASE_UPLOAD_ATTEMPTS=5 -- "${ALL[@]}")"
[ "$rc" = 1 ] && [ "$(grep -c '^START f3.bin ' "$tmp/st-always5/events")" = 5 ] && pass "K2_RELEASE_UPLOAD_ATTEMPTS=5: five tries, no more" || fail "always5 rc=$rc" "$(ev always5)"
rc="$(up badtries K2_RELEASE_UPLOAD_ATTEMPTS=50 -- "${ALL[@]}")"
[ "$rc" = 2 ] && ! grep -q CREATE "$tmp/st-badtries/events" && pass "the tries are bounded (at most 5)" || fail "badtries rc=$rc" "$(cat "$tmp/out-badtries")"
rc="$(up badworkers K2_RELEASE_UPLOAD_WORKERS=20 -- "${ALL[@]}")"
[ "$rc" = 2 ] && grep -q "K2_RELEASE_UPLOAD_WORKERS must be 1 to 8" "$tmp/out-badworkers" && ! grep -q CREATE "$tmp/st-badworkers/events" \
    && pass "at most 8 workers (GitHub's rate limits)" || fail "badworkers rc=$rc" "$(cat "$tmp/out-badworkers")"

echo "the draft is checked before it is published (names, state, size, digest):"
for c in "STUB_STARTER=f5.bin:f5.bin is starter, not uploaded" "STUB_DIGEST_BAD=f7.bin:f7.bin's sha256 on GitHub is not the file's" \
         "STUB_RENAME=f3.bin:f3.bin is missing"; do
    rc="$(up chk "${c%%:*}" -- "${ALL[@]}")"
    [ "$rc" = 1 ] && grep -qF "${c#*:}" "$tmp/out-chk" && ! grep -q '^PUBLISH ' "$tmp/st-chk/events" && grep -q '^DELETE ' "$tmp/st-chk/events" \
        && pass "${c%%=*}: refused (${c#*:}), the draft deleted, never published" || fail "chk ${c%%=*} rc=$rc" "$(cat "$tmp/out-chk")"
done
rc="$(up nodigest STUB_NO_DIGEST=1 -- "${ALL[@]}")"
[ "$rc" = 0 ] && pass "no digest from GitHub: names, state and sizes still checked, published" || fail "nodigest rc=$rc" "$(cat "$tmp/out-nodigest")"
mkdir -p "$tmp/dup"; head -c 9000 /dev/zero > "$tmp/dup/f9.bin"
rc="$(up dup -- "${ALL[@]}" "$tmp/dup/f9.bin")"
[ "$rc" = 1 ] && grep -q "two files would have the same asset name: f9.bin" "$tmp/out-dup" && ! grep -q CREATE "$tmp/st-dup/events" \
    && pass "two files with one asset name: refused before the draft" || fail "dup rc=$rc" "$(cat "$tmp/out-dup")"
rc="$(up pre STUB_PUBLISHED=1 STUB_CREATE_FAIL=1 -- "${ALL[@]}")"
[ "$rc" = 1 ] && ! grep -q "^DELETE" "$tmp/st-pre/events" && pass "the draft isn't made (a release is already there): nothing is deleted" || fail "pre rc=$rc" "$(ev pre)"
rc="$(up drop STUB_VIEW_DROP=1 -- "${ALL[@]}")"
[ "$rc" = 1 ] && grep -q "the draft's assets don't match the files sent" "$tmp/out-drop" && ! grep -q '^PUBLISH ' "$tmp/st-drop/events" \
    && grep -q '^DELETE ' "$tmp/st-drop/events" && pass "a draft missing an asset is never published (deleted)" || fail "drop rc=$rc" "$(ev drop; cat "$tmp/out-drop")"
rc="$(up nocreate STUB_CREATE_FAIL=1 -- "${ALL[@]}")"
[ "$rc" = 1 ] && ! grep -q '^START ' "$tmp/st-nocreate/events" && grep -q "nothing was uploaded" "$tmp/out-nocreate" \
    && pass "no draft: nothing uploaded" || fail "nocreate rc=$rc" "$(cat "$tmp/out-nocreate")"
rc="$(up noedit STUB_EDIT_FAIL=1 -- "${ALL[@]}")"
[ "$rc" = 1 ] && grep -q "publishing it failed" "$tmp/out-noedit" && grep -q "gh release edit v9.9.9 --repo owner/repo --draft=false --latest=false" "$tmp/out-noedit" \
    && pass "publishing fails: says so, and how to publish it by hand" || fail "noedit rc=$rc" "$(cat "$tmp/out-noedit")"
rc="$(up missing -- "${ALL[@]}" "$files/nope.bin")"
[ "$rc" = 1 ] && ! grep -q CREATE "$tmp/st-missing/events" && pass "a file that isn't there: refused before the draft" || fail "missing rc=$rc" "$(cat "$tmp/out-missing")"

echo "Ctrl-C / TERM mid-upload (release.sh's EXIT trap runs k2_upload_kill):"
export STUB_STATE="$tmp/st-kill"
rm -rf "$STUB_STATE"; mkdir -p "$STUB_STATE/uploaded"; : > "$STUB_STATE/events"; : > "$STUB_STATE/calls"
env PATH="$tmp/bin:$PATH" STUB_UPLOAD_SLEEP=37 K2_RELEASE_UPLOAD_RETRY_SECS=0 TMPDIR="$tmp/kill-tmp" bash -c 'set -euo pipefail
    mkdir -p "$TMPDIR"
    source "$1/scripts/lib/release-upload.sh"
    trap "k2_upload_kill; exit 143" TERM
    k2_gh_release_upload v9.9.9 owner/repo "$2" -- "$3" "$4"' _ "$ROOT" "$tmp/notes.md" "$files/f9.bin" "$files/f8.bin" > "$tmp/out-kill" 2>&1 &
up=$!
i=0; until [ "$(grep -c "^START " "$STUB_STATE/events" 2>/dev/null)" = 2 ]; do i=$((i + 1)); [ "$i" -lt 200 ] || break; sleep 0.1; done
kill -TERM "$up"
rc=0; wait "$up" || rc=$?
sleep 0.3
[ "$rc" = 143 ] && grep -q "^DELETE release delete v9.9.9 --repo owner/repo --yes$" "$STUB_STATE/events" && ! grep -q "^PUBLISH" "$STUB_STATE/events" \
    && grep -q "the unpublished draft v9.9.9 was deleted (the tag stays)" "$tmp/out-kill" \
    && pass "TERM mid-upload: the draft is deleted, never published" || fail "kill draft rc=$rc" "$(cat "$STUB_STATE/events" "$tmp/out-kill")"
[ -z "$(ls -A "$tmp/kill-tmp")" ] && pass "…and its temp dir is gone" || fail "kill tmp" "$(ls -A "$tmp/kill-tmp")"
! pgrep -fx "sleep 37" >/dev/null && pass "…and no upload is left running" || fail "kill uploads" "$(pgrep -flx "sleep 37")"
# A published release is never deleted by the kill path.
export STUB_STATE="$tmp/st-kill2"
rm -rf "$STUB_STATE"; mkdir -p "$STUB_STATE/uploaded"; : > "$STUB_STATE/events"; : > "$STUB_STATE/calls"
env PATH="$tmp/bin:$PATH" STUB_PUBLISHED=1 bash -c 'set -euo pipefail
    source "$1/scripts/lib/release-upload.sh"
    K2_UPLOAD_DRAFT_TAG=v9.9.9 K2_UPLOAD_DRAFT_REPO=owner/repo
    k2_upload_kill' _ "$ROOT" > "$tmp/out-kill2" 2>&1 || true
! grep -q "^DELETE" "$STUB_STATE/events" && pass "the kill path never deletes a release that isn't a draft" || fail "kill2" "$(cat "$STUB_STATE/events")"

echo "release.sh wiring:"
REL="$ROOT/scripts/release.sh"
python3 -I - "$REL" <<'PY' && pass "Step 9: the uploader with GH_LATEST_FLAG, the old one-shot create behind K2_RELEASE_UPLOAD_PARALLEL=0, both after the tag push" || fail "Step 9 wiring" ""
import sys
s = open(sys.argv[1]).read()
i9 = s.index('_rt_step 9 "GitHub release (gh release create)"')
call = s.index('k2_gh_release_upload "$TAG" "$RELEASE_REPO" "$NOTES_SRC" ${GH_LATEST_FLAG[@]+"${GH_LATEST_FLAG[@]}"} -- "${ASSETS[@]}" || exit 1')
old = s.index('gh release create "$TAG" "${ASSETS[@]}" \\')
tag = s.index('git push origin "refs/tags/${TAG}" --force')
sw = s.index('elif [ "${K2_RELEASE_UPLOAD_PARALLEL:-1}" != 0 ]; then')
assert tag < i9 < sw < call < old, (tag, i9, sw, call, old)
PY
sed -n '/^k2_arch_gate_on_exit() {/,/^}/p' "$REL" | grep -q '^    k2_upload_kill || true$' && pass "the EXIT trap runs k2_upload_kill" || fail "exit trap" ""
grep -q '^source "$PROJECT_DIR/scripts/lib/release-upload.sh"$' "$REL" && pass "release.sh sources the uploader" || fail "source" ""
bash -n "$ROOT/scripts/lib/release-upload.sh" && pass "bash -n" || fail "bash -n" ""

echo ""
echo "release-upload: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
