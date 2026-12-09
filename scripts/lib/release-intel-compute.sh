#!/usr/bin/env bash
# release-intel-compute.sh — offload the unsigned Intel (x86_64-apple-darwin)
# Mac app build to a macOS K2 Compute node (e.g. k2n1-m4, 12 GB, 7 CPUs) in
# parallel with the Apple Silicon build on the release Mac.
#
# Sourced by scripts/release.sh; sets no shell options.
#
# Placement: leaves the node unpinned by default (`--os macos --cpus 7 --mem 12G`),
# which naturally lands on a >=12 GB macOS mini (k2n1-m4) and skips 8 GB M1s;
# set K2_INTEL_MAC_NODE to pin explicitly, or K2_INTEL_MAC_BUILD=local to build
# on the release Mac. Runs at Step 1.6c (strictly AFTER Step 0.5 vitest has
# passed) so it never blocks the vitest gate.
#
# Secrets & workspace: matches scripts/lib/compute-release.sh identically:
#   - --workspace "$K2_COMPUTE_WORKSPACE" (so vault grants resolve)
#   - --secret "<vault_name>=BUILD_GMAIL_CLIENT_ID"
#   - --secret "<vault_name>=BUILD_GMAIL_CLIENT_SECRET"
#   - --secret "<vault_name>=BUILD_MICROSOFT_CLIENT_ID" (when MS OAuth is active)
#   - --secret "${K2_COMPUTE_SERVED_ZONES_SECRET:-K2_SERVED_ZONES}=VITE_K2_SERVED_ZONES"
#     + --env "BUILD_SERVED_ZONES_SHA256=<sha256>" (NEVER a plain zone list)
#   - --env "BUILD_BRAND_DIR=<brand/id>" --env "BUILD_BRAND_TREE=<tree>"
#
# Security: NO signing keys go to the mini. The release Mac fetches the unsigned
# archive via `k2 compute fetch`, verifies its sha256 against BOTH the signed
# `k2 compute receipt` (verified, commit, tree, clean, exit 0, artifact sha256)
# AND SHA256SUMS.txt, and performs Developer ID signing, Rosetta launch check,
# notarization, and DMG packaging locally in Step 7.2. Any submit/fetch/verify
# error falls back cleanly to the local Intel cross-build on the release Mac.

K2_INTEL_MAC_BUILD="${K2_INTEL_MAC_BUILD:-compute}"
K2_INTEL_COMPUTE_JOB=""
K2_INTEL_COMPUTE_COMMIT=""
K2_INTEL_COMPUTE_TREE=""

_k2ic_k2() { "${K2_BIN:-k2}" "$@"; }

# Same OAuth vault-name resolution as scripts/lib/compute-release.sh:k2cr_oauth_secret_names.
_k2ic_oauth_secret_names() {
    if declare -F k2cr_oauth_secret_names >/dev/null 2>&1; then
        k2cr_oauth_secret_names
        return 0
    fi
    if [ -n "${K2_COMPUTE_OAUTH_SECRETS:-}" ]; then
        printf '%s' "$K2_COMPUTE_OAUTH_SECRETS"
        return 0
    fi
    local n="K2_GMAIL_CLIENT_ID,K2_GMAIL_CLIENT_SECRET"
    case "${K2_MICROSOFT_CLIENT_ID:-}" in
        ""|REPLACE_ME*) ;;
        *) n="$n,K2_MICROSOFT_CLIENT_ID" ;;
    esac
    printf '%s' "$n"
}

# Same brand --env args as scripts/lib/compute-release.sh:k2cr_brand_args
# (BUILD_BRAND_DIR + BUILD_BRAND_TREE at $commit; empty for brand/k2).
_k2ic_brand_args() {
    local commit="$1" dir="${K2_BRAND_DIR:-}" top tree
    dir="${dir%/}"
    case "$dir" in
        /*)
            top="$(cd "$(git rev-parse --show-toplevel 2>/dev/null || echo /nonexistent)" 2>/dev/null && pwd -P)" || top=""
            local phys
            phys="$(cd "$dir" 2>/dev/null && pwd -P)" || phys="$dir"
            [ -n "$top" ] && case "$phys" in "$top"/*) dir="${phys#"$top"/}" ;; esac ;;
    esac
    case "$dir" in
        ""|brand/k2) return 0 ;;
        brand/[a-z0-9]*) ;;
        *) echo "  ⚠ Intel compute offload: K2_BRAND_DIR=$K2_BRAND_DIR is not a repo brand/<id> folder." >&2; return 1 ;;
    esac
    [[ "${dir#brand/}" =~ ^[a-z0-9][a-z0-9-]*$ ]] || return 1
    tree="$(git rev-parse --verify --quiet "${commit}:$dir")" || return 1
    [ "$(git cat-file -t "$tree" 2>/dev/null)" = tree ] || return 1
    printf '%s\n' --env "BUILD_BRAND_DIR=$dir" --env "BUILD_BRAND_TREE=$tree"
}

k2_intel_compute_start() {
    K2_INTEL_COMPUTE_JOB=""
    K2_INTEL_COMPUTE_COMMIT=""
    K2_INTEL_COMPUTE_TREE=""
    [ "${K2RN_MAC_X64:-0}" = 1 ] || return 0
    [ "${K2_INTEL_MAC_BUILD:-compute}" = compute ] || return 0
    if declare -F k2dry_on >/dev/null 2>&1 && k2dry_on; then
        return 0
    fi
    local commit="${K2_SHADOW_COMMIT:-${K2_WIN_BUILD_COMMIT:-}}"
    if [ -z "$commit" ]; then
        if ! cargo update --workspace --offline >/dev/null 2>"/tmp/k2-intel-lock-${VERSION}.err"; then
            echo "  ⚠ Intel compute offload: cargo update failed; Step 7.2 will build Intel locally." >&2
            return 0
        fi
        if ! commit="$(k2_release_preview_commit)"; then
            echo "  ⚠ Intel compute offload: could not create preview commit; Step 7.2 will build Intel locally." >&2
            return 0
        fi
    fi
    K2_INTEL_COMPUTE_COMMIT="$commit"
    K2_INTEL_COMPUTE_TREE="$(git rev-parse "${commit}^{tree}")"

    local -a args=(compute run)
    if [ -n "${K2_INTEL_MAC_NODE:-}" ]; then
        args+=("$K2_INTEL_MAC_NODE")
    else
        args+=(--os macos)
    fi
    args+=(--sha "$commit" --cpus 7 --mem 12G --needs node@22,bun --detach --json --expect 25m)
    args+=(--artifact 'dist-intel-unsigned/*')
    args+=(--env "BUILD_COMMIT=$commit" --env "BUILD_TREE=$K2_INTEL_COMPUTE_TREE")
    [ -n "${K2_COMPUTE_WORKSPACE:-}" ] && args+=(--workspace "$K2_COMPUTE_WORKSPACE")

    local brand_out t
    if ! brand_out="$(_k2ic_brand_args "$commit")"; then
        echo "  ⚠ Intel compute offload: brand args failed; Step 7.2 will build Intel locally." >&2
        return 0
    fi
    if [ -n "$brand_out" ]; then
        while IFS= read -r t; do [ -n "$t" ] && args+=("$t"); done <<< "$brand_out"
    fi

    # OAuth vault secrets: exact Linux compute-release.sh form
    # (`--secret <vault_name>=<BUILD_ env name>` for each secret separately).
    if [ "${K2_COMPUTE_OAUTH:-secret}" = "secret" ]; then
        local -a names
        IFS=, read -r -a names <<< "$(_k2ic_oauth_secret_names)"
        if [ "${#names[@]}" -lt 2 ] || [ -z "${names[0]}" ] || [ -z "${names[1]}" ]; then
            echo "  ⚠ Intel compute offload: K2_COMPUTE_OAUTH_SECRETS needs Gmail id and secret names; Step 7.2 will build Intel locally." >&2
            return 0
        fi
        args+=(--secret "${names[0]}=BUILD_GMAIL_CLIENT_ID" --secret "${names[1]}=BUILD_GMAIL_CLIENT_SECRET")
        [ -n "${names[2]:-}" ] && args+=(--secret "${names[2]}=BUILD_MICROSOFT_CLIENT_ID")
    else
        echo "  Intel compute offload: K2_COMPUTE_OAUTH=${K2_COMPUTE_OAUTH} (needs secret mode) — Step 7.2 will cross-build Intel locally."
        return 0
    fi

    # Partner zone list (cross-brand sign-in): vault secret + sha256 check in
    # the plan, NEVER as a plain --env value (exact build-linux-app.sh form).
    if [ -n "${VITE_K2_SERVED_ZONES:-}" ]; then
        local zsha
        if ! zsha="$(VITE_K2_SERVED_ZONES="$VITE_K2_SERVED_ZONES" python3 -I -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())')"; then
            echo "  ⚠ Intel compute offload: could not hash VITE_K2_SERVED_ZONES; Step 7.2 will build Intel locally." >&2
            return 0
        fi
        args+=(--secret "${K2_COMPUTE_SERVED_ZONES_SECRET:-K2_SERVED_ZONES}=VITE_K2_SERVED_ZONES" --env "BUILD_SERVED_ZONES_SHA256=$zsha")
    fi

    local out job
    if ! out="$(_k2ic_k2 "${args[@]}" -- bash scripts/ci/build-macos-intel-unsigned.sh "$VERSION" </dev/null 2>&1)"; then
        echo "  ⚠ Intel compute offload submit failed ($(printf '%s' "$out" | head -c 200)); Step 7.2 will build Intel locally." >&2
        return 0
    fi
    job="$(printf '%s' "$out" | python3 -I -c 'import json,sys; print(json.load(sys.stdin).get("job",""))' 2>/dev/null || true)"
    if [ -z "$job" ]; then
        echo "  ⚠ Intel compute offload returned no job id; Step 7.2 will build Intel locally." >&2
        return 0
    fi
    K2_INTEL_COMPUTE_JOB="$job"
    echo "  Intel Mac (x86_64, unsigned) submitted to macOS compute (job ${job}, commit ${commit:0:12}); collected at Step 7.2."
}

k2_intel_compute_cancel() {
    [ -n "${K2_INTEL_COMPUTE_JOB:-}" ] || return 0
    _k2ic_k2 compute cancel "$K2_INTEL_COMPUTE_JOB" --force >/dev/null 2>&1 || true
    K2_INTEL_COMPUTE_JOB=""
}

# Wait for the unsigned Intel compute job, fetch via `k2 compute fetch`, verify
# archive sha256 against BOTH the signed `k2 compute receipt` (verified, commit,
# tree, clean, exit 0, artifact sha256) AND SHA256SUMS.txt, and unpack into
# <app_rel>. Returns 0 on verified unpack; non-zero tells Step 7.2 to fall back
# to local build.
k2_intel_compute_collect() {
    local app_rel="$1"
    [ -n "${K2_INTEL_COMPUTE_JOB:-}" ] || return 1
    local job="$K2_INTEL_COMPUTE_JOB"
    K2_INTEL_COMPUTE_JOB=""

    echo "  Waiting for unsigned Intel Mac compute job ${job}..."
    if ! _k2ic_k2 compute wait "$job"; then
        echo "  ⚠ Intel compute job ${job} failed; falling back to local Intel cross-build." >&2
        return 1
    fi

    local stage="$PROJECT_DIR/target/x86_64-apple-darwin/release/intel-compute-fetch"
    rm -rf "$stage"
    mkdir -p "$stage"
    if ! _k2ic_k2 compute fetch "$job" --out "$stage" --over-relay --json >"$stage/fetch.json"; then
        echo "  ⚠ Could not fetch artifacts from Intel compute job ${job}; falling back to local build." >&2
        return 1
    fi

    local rcpt archive="${K2RN_APP}.tar.gz"
    if ! rcpt="$(_k2ic_k2 compute receipt "$job" --json 2>/dev/null)"; then
        echo "  ⚠ Could not read signed receipt for Intel compute job ${job}; falling back to local build." >&2
        return 1
    fi

    # `k2 compute fetch` preserves the artifact subpath or places files under $stage.
    local ar_path="$stage/dist-intel-unsigned/$archive"
    local sums_path="$stage/dist-intel-unsigned/SHA256SUMS.txt"
    if [ ! -f "$ar_path" ] && [ -f "$stage/$archive" ]; then
        ar_path="$stage/$archive"
        sums_path="$stage/SHA256SUMS.txt"
    fi
    [ -f "$ar_path" ] && [ -f "$sums_path" ] \
        || { echo "  ⚠ Intel compute job ${job} missing $archive or SHA256SUMS.txt; falling back to local build." >&2; return 1; }

    local got_sha sums_sha
    got_sha="$(shasum -a 256 "$ar_path" | awk '{print $1}')"
    sums_sha="$(awk -v a="$archive" '$2 == a {print $1; exit}' "$sums_path")"
    if [ -z "$sums_sha" ] || [ "$got_sha" != "$sums_sha" ]; then
        echo "  ⚠ Intel compute archive sha256 mismatch vs SHA256SUMS.txt ($got_sha vs $sums_sha); refusing and falling back." >&2
        return 1
    fi

    # Verify the signed compute receipt (same invariants as compute_release.py:
    # controller-verified signature, exact commit/tree, clean checkout, done/exit 0,
    # and matching artifact sha256).
    if ! python3 -I - "$rcpt" "$archive" "$got_sha" "$K2_INTEL_COMPUTE_COMMIT" "$K2_INTEL_COMPUTE_TREE" <<'PY'
import json, sys
raw, archive, want_sha, want_commit, want_tree = sys.argv[1:6]
doc = json.loads(raw)
if doc.get("verified") is not True:
    sys.exit("receipt signature not verified by controller")
body = doc.get("receipt") or {}
if body.get("state") != "done" or (body.get("exit") or {}).get("code") != 0:
    sys.exit("receipt does not say done/exit 0")
src = body.get("src") or {}
if want_commit and src.get("commit") != want_commit:
    sys.exit(f"receipt commit {src.get('commit')} != {want_commit}")
if want_tree and src.get("tree") != want_tree:
    sys.exit(f"receipt tree {src.get('tree')} != {want_tree}")
if src.get("dirty_sha256"):
    sys.exit("receipt says uncommitted changes ran")
found = []
for art in body.get("artifacts") or []:
    name = art.get("name") or art.get("path") or ""
    sha = art.get("sha256")
    if sha and (name == archive or name.endswith("/" + archive)):
        found.append(sha)
if not found:
    sys.exit("signed receipt lists no sha256 for " + archive)
if any(s != want_sha for s in found):
    sys.exit(f"signed receipt sha256 mismatch: {found} != {want_sha}")
PY
    then
        echo "  ⚠ Intel compute job ${job} receipt verification failed (above); refusing and falling back to local build." >&2
        return 1
    fi

    local parent
    parent="$(dirname "$PROJECT_DIR/$app_rel")"
    rm -rf "$PROJECT_DIR/$app_rel"
    mkdir -p "$parent"
    tar -xzf "$ar_path" -C "$parent" || { echo "  ⚠ Could not unpack $ar_path; falling back to local build." >&2; return 1; }
    [ -d "$PROJECT_DIR/$app_rel" ] || { echo "  ⚠ Unpacked archive did not produce $app_rel; falling back." >&2; return 1; }
    echo "  ✓ Unpacked verified unsigned Intel app from compute job ${job} (sha256 ${got_sha:0:12}…)."
    return 0
}
