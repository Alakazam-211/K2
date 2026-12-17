#!/usr/bin/env bash
# release-intel-compute.sh — optionally offload the unsigned Intel
# (x86_64-apple-darwin) Mac app build to one macOS K2 Compute node, in
# parallel with the Apple Silicon build on the release Mac.
#
# Sourced by scripts/release.sh; sets no shell options.
#
# Default: K2_INTEL_MAC_BUILD=local. The release Mac cross-builds the Intel
# app itself at Step 7.2, and no build-time OAuth values leave it.
#
# Opt-in: K2_INTEL_MAC_BUILD=compute sends the build to a macOS node, and only
# under two conditions, else Step 1.6c stops the release with an error:
#   - the node is pinned by name: K2_INTEL_MAC_NODE=<node> (never "any macOS
#     node"), and
#   - the job runs --exclusive (alone on that node while it holds the OAuth
#     values; needs a grant with --ci). Collect also checks that the job's
#     plan says exclusive and that it ran on the pinned node, then the signed
#     receipt, build-info.json and every archive member (below).
# The release launcher for a release that offloads sets
# K2_INTEL_MAC_BUILD=compute, K2_INTEL_MAC_NODE and K2_INTEL_COMPUTE_ZONES=env.
#
# No silent fallback (0.47.5): once opted in, the leg runs or the release
# stops, with the reason and the way out (unset K2_INTEL_MAC_BUILD to build
# Intel on this Mac). k2_intel_compute_preflight checks everything it can
# before the approval (release.sh, beside the leftovers preflight); Step
# 1.6c (k2_intel_compute_start, also on a K2_RELEASE_RESUME run) stops on
# anything else: no OAuth values, K2_COMPUTE_OAUTH=placeholder, a zone list
# without K2_INTEL_COMPUTE_ZONES=env, no preview commit, the preset, a
# refused submit. What it needs:
#   - K2_INTEL_COMPUTE_ZONES=env whenever VITE_K2_SERVED_ZONES is set, and a
#     release always sets it (release.sh requires the zone list): so in
#     practice every compute opt-in needs it (it was a separate yes, below,
#     and without it the leg used to build here without a word);
#   - no gate job on the same node: the vitest gate goes to a Linux node K2
#     places unless K2_RELEASE_VITEST_NODE pins one (scripts/lib/release-
#     gates.sh), and a pin to the Intel node is refused, as is
#     K2_RELEASE_MAC_CHECK=compute on it. The gates run while the Intel job
#     does (Steps 1-3), and the job is --exclusive: it would wait behind a
#     gate, or hold a gate rerun up.
# Bounded (it must end well inside the signing approval's 12 h): the job
#   goes --tier ci (first in the node's queue; --gate on an older CLI),
#   --mem K2_INTEL_COMPUTE_MEM (default 12G; the node's cap must allow it),
#   --queue-timeout K2_INTEL_COMPUTE_QUEUE_TIMEOUT (default 45m) and
#   --timeout K2_INTEL_COMPUTE_RUN_TIMEOUT (default 90m); Step 7.2 waits at
#   most K2_INTEL_COMPUTE_WAIT_MIN (default 90) minutes, then cancels it.
# A job that fails, times out or doesn't verify at Step 7.2: by default the
#   Intel app is built here after all, said in a banner at once and again in
#   the run's summary (K2_INTEL_COMPUTE_FELL_BACK). By then the Apple
#   silicon app is signed, so building here beats stopping;
#   K2_INTEL_COMPUTE_FALLBACK=stop stops the release instead.
# Step 7.2 packs the Intel standalone daemon (k2-daemon-macos-x86_64) here
#   in the background during the notarization waits: default macho mode
#   injects the locally signed k2-ptyd and k2-export directly into a copy of
#   the fetched app's nested k2-daemon via host k2-embed-pack (no Intel
#   cargo compile needed; K2_STANDALONE_EMBED_MODE=cargo keeps the legacy
#   cold-target cross-compile fallback).
#
# Workspace & brand in compute mode, as scripts/lib/compute-release.sh:
#   - --workspace "$K2_COMPUTE_WORKSPACE" (so the job runs as that workspace)
#   - --env "BUILD_BRAND_DIR=<brand/id>" --env "BUILD_BRAND_TREE=<tree>"
#   - --needs node@22,bun,cmake@3 (aws-lc-sys may want cmake; mise has it)
#     and rust@<pin>+target:x86_64-apple-darwin, the pin as that commit's
#     rust-toolchain.toml has it: the node installs the compiler and the
#     Intel standard library before the job starts, which a job can't (the
#     node's toolchains are read-only to it). No pin there: not sent.
#   The job's disk is the workspace grant's (k2 compute grant --max-disk;
#   `k2 compute run` has no per-job disk flag), e.g. 60 GB.
#
# Mail OAuth on a macOS node (the owner, 2026-12-10): the Intel app's daemon
#   compiles the Gmail/Microsoft OAuth client values in, so the job needs
#   them. k2-node takes --secret (vault values sealed to the node) only on
#   Linux nodes, and placement then counts every Mac as "too old". These
#   are installed-app client credentials: they ship inside every released
#   binary and anyone can pull them out of it, so a macOS build node gets
#   them as plain job env (BUILD_GMAIL_CLIENT_ID, BUILD_GMAIL_CLIENT_SECRET,
#   BUILD_MICROSOFT_CLIENT_ID when this Mac has a real one), from this
#   Mac's .env, the way K2_COMPUTE_OAUTH=env does for Linux. Linux jobs
#   (compute-release.sh) keep --secret.
#   - Never in argv here (the k2 CLI puts --env values in its own argv and
#     a python3's): they go in a preset, [presets.k2-release-intel.env], in
#     the checkout's .k2/compute.toml (0600; gitignored, like .env beside
#     it), sent with --preset k2-release-intel; the daemon reads the file,
#     and the job's record keeps env names only. The file is put back as it
#     was (or removed) right after the submit, and on abort.
#   - K2 stores job env with the job's plan on this Mac's K2 and in the
#     node's ledger for 7 days (k2 study compute); that is the accepted cost.
#   - Never printed: the submit's error and `compute wait` go through
#     _k2ic_redact.
#   - Missing or REPLACE_ME values: nothing is submitted (Step 7.2 builds
#     here, where release.sh's require_mail_oauth_build_env has already
#     failed). K2_COMPUTE_OAUTH=placeholder: no offload; the Intel app
#     never ships a placeholder daemon.
#   - The job's build-info.json says "oauth": "baked" (as build-linux-bins.sh
#     does); collect checks it (its sha256 is in the signed receipt) and
#     checks the unpacked daemon carries this Mac's values
#     (assert_daemon_oauth_not_placeholder).
# The partner zone list (VITE_K2_SERVED_ZONES, compiled into the app's web
#   bundle) is a --secret on Linux too, so it can't reach a Mac that way.
#   It rides the same preset only with K2_INTEL_COMPUTE_ZONES=env (a
#   separate yes: partner names); without it, a release with a zone list
#   builds Intel here. The plan carries only its sha256
#   (BUILD_SERVED_ZONES_SHA256), which the job checks.
#
# The job's first command is this Mac's own (K2IC_JOB, with git-tree-hash.py
# from this checkout as its argument): it hashes every file of the node's
# checkout and builds only when they are BUILD_TREE's. The build script then
# uses a cargo home and bun cache of its own (build-macos-intel-unsigned.sh).
#
# NO signing keys go to the node. The release Mac fetches the unsigned
# archive via `k2 compute fetch`, verifies its sha256 against BOTH the signed
# `k2 compute receipt` (verified, commit, tree, clean, exit 0, exclusive plan,
# artifact sha256) AND SHA256SUMS.txt, checks the job ran on the pinned node,
# lists the archive and refuses any member with an absolute path, a `..`
# part, a link leaving the bundle or a name outside the app bundle, then
# unpacks it and performs Developer ID signing, Rosetta launch check,
# notarization, and DMG packaging locally in Step 7.2. A submit/fetch/verify
# error after a valid opt-in falls back to the local Intel cross-build.

# shellcheck source=scripts/lib/rust-pin.sh
source "$(dirname "${BASH_SOURCE[0]}")/rust-pin.sh"

K2_INTEL_MAC_BUILD="${K2_INTEL_MAC_BUILD:-local}"
K2_INTEL_COMPUTE_FELL_BACK=""
K2_INTEL_COMPUTE_JOB=""
K2_INTEL_COMPUTE_COMMIT=""
K2_INTEL_COMPUTE_TREE=""
K2_INTEL_COMPUTE_ZONES_SHA=""

# The preset that carries the job's OAuth env (header), and what
# _k2ic_preset_undo puts back: the file it changed, the original's copy
# beside it ("" = there was no file), the new file before it moved in, and
# the .k2 folder it made.
K2IC_PRESET="k2-release-intel"
K2IC_PRESET_FILE=""
K2IC_PRESET_ORIG=""
K2IC_PRESET_NEW=""
K2IC_PRESET_MADE_DIR=""

# The job (header): $1 = git-tree-hash.py's text, $2 = the version. The
# system's python3 and bash, which no job can replace.
K2IC_JOB='set -eu
have="$(/usr/bin/python3 -I -c "$1" "$PWD")"
[ "$have" = "$BUILD_TREE" ] || { echo "FATAL: the files here are tree $have, the release builds $BUILD_TREE" >&2; exit 1; }
echo "Source: every file is tree $BUILD_TREE."
exec /bin/bash scripts/ci/build-macos-intel-unsigned.sh "$2"'

_k2ic_k2() { "${K2_BIN:-k2}" "$@"; }

# Empty or the public-source placeholder (as require-mail-oauth-build-env.sh).
_k2ic_placeholder() {
    case "${1:-}" in
        ""|REPLACE_ME*) return 0 ;;
    esac
    return 1
}

# stdin to stdout with this Mac's OAuth values and partner zones replaced by
# [redacted] (for any k2 output the offload prints). The values reach
# python3 in its env, never its argv.
_k2ic_redact() {
    K2IC_R1="${K2_GMAIL_CLIENT_ID:-}" K2IC_R2="${K2_GMAIL_CLIENT_SECRET:-}" K2IC_R3="${K2_MICROSOFT_CLIENT_ID:-}" \
        K2IC_RZ="${VITE_K2_SERVED_ZONES:-}" python3 -I -c '
import os, sys
vals = [os.environ[k] for k in ("K2IC_R1", "K2IC_R2", "K2IC_R3", "K2IC_RZ")]
vals += [z.strip() for z in os.environ["K2IC_RZ"].split(",")]
vals = sorted({v for v in vals if len(v) >= 4 and not v.startswith("REPLACE_ME")}, key=len, reverse=True)
while True:
    line = sys.stdin.readline()
    if not line:
        break
    for v in vals:
        line = line.replace(v, "[redacted]")
    sys.stdout.write(line)
    sys.stdout.flush()
'
}

# _k2ic_preset_put <checkout> <zones 0|1>: <checkout>/.k2/compute.toml with
# [presets.k2-release-intel.env] added (BUILD_GMAIL_CLIENT_ID,
# BUILD_GMAIL_CLIENT_SECRET, BUILD_MICROSOFT_CLIENT_ID when real,
# VITE_K2_SERVED_ZONES when <zones> is 1), mode 0600. An operator's own file
# stays in it, and its exact bytes wait beside it for _k2ic_preset_undo.
# Non-zero (and why): nothing is left changed.
_k2ic_preset_put() {
    local top="$1" zones="$2" dir f
    dir="$top/.k2"
    f="$dir/compute.toml"
    if [ -L "$dir" ] || [ -L "$f" ]; then
        echo "  ⚠ Intel compute offload: $f is a symlink; the OAuth preset isn't written through one. Step 7.2 will build Intel locally." >&2
        return 1
    fi
    if [ -e "$f" ] && grep -Eq "^[[:space:]]*\[[[:space:]]*presets\.${K2IC_PRESET}([[:space:]]*\]|\.)" "$f"; then
        echo "  ⚠ Intel compute offload: $f already has [presets.${K2IC_PRESET}] (release.sh's own; left from a killed run?). Remove it and re-run; Step 7.2 will build Intel locally." >&2
        return 1
    fi
    local made="" new="" orig=""
    if [ ! -d "$dir" ]; then
        mkdir -m 700 "$dir" || return 1
        made="$dir"
    fi
    # mktemp makes 0600 files; the values never sit in a wider one.
    if ! new="$(mktemp "$dir/.compute.toml.k2ic-new.XXXXXX")" \
        || { [ -e "$f" ] && ! { orig="$(mktemp "$dir/.compute.toml.k2ic-orig.XXXXXX")" && cp -p "$f" "$orig"; }; }; then
        echo "  ⚠ Intel compute offload: could not stage the OAuth preset beside $f; Step 7.2 will build Intel locally." >&2
        rm -f "$new" "$orig"
        [ -z "$made" ] || rmdir "$made" 2>/dev/null || true
        return 1
    fi
    K2IC_PRESET_FILE="$f" K2IC_PRESET_ORIG="$orig" K2IC_PRESET_NEW="$new" K2IC_PRESET_MADE_DIR="$made"
    local ms="" zv=""
    _k2ic_placeholder "${K2_MICROSOFT_CLIENT_ID:-}" || ms="$K2_MICROSOFT_CLIENT_ID"
    [ "$zones" = 1 ] && zv="${VITE_K2_SERVED_ZONES:-}"
    if ! K2IC_V1="$K2_GMAIL_CLIENT_ID" K2IC_V2="$K2_GMAIL_CLIENT_SECRET" K2IC_V3="$ms" K2IC_VZ="$zv" \
        python3 -I - "$K2IC_PRESET_NEW" "$K2IC_PRESET_ORIG" "$K2IC_PRESET" <<'PY'
import json, os, sys
new, orig, preset = sys.argv[1:4]
head = open(orig, "rb").read() if orig else b""
env = {"BUILD_GMAIL_CLIENT_ID": os.environ["K2IC_V1"], "BUILD_GMAIL_CLIENT_SECRET": os.environ["K2IC_V2"]}
if os.environ["K2IC_V3"]:
    env["BUILD_MICROSOFT_CLIENT_ID"] = os.environ["K2IC_V3"]
if os.environ["K2IC_VZ"]:
    env["VITE_K2_SERVED_ZONES"] = os.environ["K2IC_VZ"]
def toml_str(v):
    # JSON's escapes are TOML basic-string escapes; TOML wants DEL escaped too.
    return json.dumps(v).replace("\x7f", "\\u007f")
lines = ["", "# release.sh's Intel Mac build: removed right after its submit", "[presets.%s.env]" % preset]
lines += ["%s = %s" % (k, toml_str(v)) for k, v in env.items()]
body = ("\n" if head and not head.endswith(b"\n") else "") + "\n".join(lines) + "\n"
with open(new, "wb") as fh:
    fh.write(head + body.encode())
PY
    then
        echo "  ⚠ Intel compute offload: could not write the OAuth preset; Step 7.2 will build Intel locally." >&2
        _k2ic_preset_undo
        return 1
    fi
    mv -f "$K2IC_PRESET_NEW" "$f" || { _k2ic_preset_undo; return 1; }
    K2IC_PRESET_NEW=""
}

# Put .k2/compute.toml back as it was (or remove it) after the submit, or on
# abort. A no-op when nothing is pending; non-zero (loudly) when the file
# that holds the values could not be put back.
_k2ic_preset_undo() {
    [ -n "${K2IC_PRESET_FILE:-}" ] || return 0
    local f="$K2IC_PRESET_FILE" rc=0
    [ -n "${K2IC_PRESET_NEW:-}" ] && rm -f "$K2IC_PRESET_NEW"
    if [ -n "${K2IC_PRESET_ORIG:-}" ]; then
        mv -f "$K2IC_PRESET_ORIG" "$f" || rc=1
    else
        rm -f "$f" || rc=1
    fi
    if [ -n "${K2IC_PRESET_MADE_DIR:-}" ]; then
        rmdir "$K2IC_PRESET_MADE_DIR" 2>/dev/null || true
    fi
    K2IC_PRESET_FILE="" K2IC_PRESET_ORIG="" K2IC_PRESET_NEW="" K2IC_PRESET_MADE_DIR=""
    if [ "$rc" -ne 0 ]; then
        echo "  ⚠ Intel compute offload: could not put $f back; it still holds the OAuth values (0600). Remove its [presets.${K2IC_PRESET}.env] by hand." >&2
    fi
    return "$rc"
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

# _k2ic_stop <why>: the opted-in leg can't run; the release stops (no
# quiet local build in its place).
_k2ic_stop() {
    echo "ERROR: K2_INTEL_MAC_BUILD=compute (node ${K2_INTEL_MAC_NODE:-none}): $*" >&2
    echo "  Nothing is built on this Mac in its place. Fix it and re-run, or unset K2_INTEL_MAC_BUILD to build the Intel app here (Step 7.2)." >&2
    return 1
}

# k2_intel_compute_check: everything about the opt-in that can be known
# before anything is sent (the node, the OAuth values and mode, the zone
# list's switch, no gate job pinned to the same node). 0 when the default
# (local) is in force or the opt-in can run; else why, non-zero.
k2_intel_compute_check() {
    [ "${K2RN_MAC_X64:-0}" = 1 ] || return 0
    case "${K2_INTEL_MAC_BUILD:-local}" in
        local) return 0 ;;
        compute) ;;
        *)
            echo "ERROR: K2_INTEL_MAC_BUILD must be local or compute (got ${K2_INTEL_MAC_BUILD})." >&2
            return 1 ;;
    esac
    # Compute is an explicit opt-in, and only to one named node: the job
    # carries the build-time OAuth values.
    if [ -z "${K2_INTEL_MAC_NODE:-}" ]; then
        echo "ERROR: K2_INTEL_MAC_BUILD=compute needs K2_INTEL_MAC_NODE=<macOS node>: the Intel build carries the" >&2
        echo "  OAuth values and goes only to a node named on purpose. Unset K2_INTEL_MAC_BUILD to build Intel on this Mac." >&2
        return 1
    fi
    case "$K2_INTEL_MAC_NODE" in
        -*|*[!A-Za-z0-9._-]*)
            echo "ERROR: K2_INTEL_MAC_NODE=${K2_INTEL_MAC_NODE} is not a node name." >&2
            return 1 ;;
    esac
    # Mail OAuth goes to the macOS node as job env (header). secret (the
    # Linux default) and env both mean "bake the real values"; a macOS node
    # can't take --secret.
    case "${K2_COMPUTE_OAUTH:-secret}" in
        secret|env) ;;
        *) _k2ic_stop "K2_COMPUTE_OAUTH=${K2_COMPUTE_OAUTH}: the Intel app always bakes the real OAuth values, so it can't go to compute this way"; return 1 ;;
    esac
    if _k2ic_placeholder "${K2_GMAIL_CLIENT_ID:-}" || _k2ic_placeholder "${K2_GMAIL_CLIENT_SECRET:-}"; then
        _k2ic_stop "no Gmail OAuth values on this Mac (K2_GMAIL_CLIENT_ID / K2_GMAIL_CLIENT_SECRET unset or REPLACE_ME): the job would build a placeholder daemon"
        return 1
    fi
    if [ -n "${VITE_K2_SERVED_ZONES:-}" ] && [ "${K2_INTEL_COMPUTE_ZONES:-}" != env ]; then
        _k2ic_stop "this release's partner zone list (VITE_K2_SERVED_ZONES, which every release has) reaches a macOS node only as job env: set K2_INTEL_COMPUTE_ZONES=env too (the plan keeps only its sha256)"
        return 1
    fi
    # No gate job on the Intel node: the gates run while it builds, and the
    # Intel job is --exclusive (it would queue behind a gate, or hold a
    # gate's rerun up past Step 3.9).
    if [ -n "${K2_RELEASE_VITEST_NODE:-}" ] && [ "$K2_RELEASE_VITEST_NODE" = "$K2_INTEL_MAC_NODE" ]; then
        _k2ic_stop "K2_RELEASE_VITEST_NODE pins the vitest gate to the Intel node too: unset it (the gate then goes to a Linux node) or pin another"
        return 1
    fi
    if [ "${K2_RELEASE_MAC_CHECK:-local}" = compute ] \
        && [ "${K2_RELEASE_MAC_CHECK_NODE:-${K2RG_MAC_CHECK_NODE_DEFAULT:-}}" = "$K2_INTEL_MAC_NODE" ]; then
        _k2ic_stop "K2_RELEASE_MAC_CHECK=compute sends the macOS cargo check to the Intel node too: unset it (the check runs here) or set K2_RELEASE_MAC_CHECK_NODE to another node"
        return 1
    fi
}

# k2_intel_compute_preflight: release.sh, before the approval and the gate
# jobs: an opt-in that can't run stops the release there.
k2_intel_compute_preflight() {
    k2_intel_compute_check || return 1
    if [ "${K2RN_MAC_X64:-0}" = 1 ] && [ "${K2_INTEL_MAC_BUILD:-local}" = compute ]; then
        echo "  Intel Mac app: on compute node ${K2_INTEL_MAC_NODE} (sent at Step 1.6c, --exclusive, --tier ci; queue ${K2_INTEL_COMPUTE_QUEUE_TIMEOUT:-45m}, run ${K2_INTEL_COMPUTE_RUN_TIMEOUT:-90m}, Step 7.2 waits ${K2_INTEL_COMPUTE_WAIT_MIN:-90} min)."
    fi
}

k2_intel_compute_start() {
    K2_INTEL_COMPUTE_JOB=""
    K2_INTEL_COMPUTE_COMMIT=""
    K2_INTEL_COMPUTE_TREE=""
    K2_INTEL_COMPUTE_ZONES_SHA=""
    [ "${K2RN_MAC_X64:-0}" = 1 ] || return 0
    [ "${K2_INTEL_MAC_BUILD:-local}" != local ] || return 0
    k2_intel_compute_check || return 1
    if declare -F k2dry_on >/dev/null 2>&1 && k2dry_on; then
        return 0
    fi
    local zones=0
    [ -z "${VITE_K2_SERVED_ZONES:-}" ] || zones=1
    local commit="${K2_SHADOW_COMMIT:-${K2_WIN_BUILD_COMMIT:-}}"
    if [ -z "$commit" ]; then
        if ! cargo update --workspace --offline >/dev/null 2>"/tmp/k2-intel-lock-${VERSION}.err"; then
            _k2ic_stop "cargo update --workspace --offline failed ($(head -c 200 "/tmp/k2-intel-lock-${VERSION}.err"))"
            return 1
        fi
        if ! commit="$(k2_release_preview_commit)"; then
            _k2ic_stop "could not make the release preview commit to build"
            return 1
        fi
    fi
    K2_INTEL_COMPUTE_COMMIT="$commit"
    K2_INTEL_COMPUTE_TREE="$(git rev-parse "${commit}^{tree}")"

    local pin
    if ! pin="$(K2_RUST_PIN_REPO="$(git rev-parse --show-toplevel)" k2_rust_pin "$commit")"; then
        _k2ic_stop "commit ${commit:0:12} has no Rust pin (rust-toolchain.toml): the node can't be told which compiler to install"
        return 1
    fi

    # The pinned node, and alone on it (--exclusive): no other job, its own
    # workspace's included, shares the node while the OAuth values are in
    # the build's env.
    local -a args=(compute run "$K2_INTEL_MAC_NODE")
    # --mem: the node's cap must allow it (the fat-LTO link of the Intel app
    # peaks near 14 GB, and macOS swaps beyond).
    args+=(--sha "$commit" --cpus 7 --mem "${K2_INTEL_COMPUTE_MEM:-12G}" --needs "node@22,bun,cmake@3,rust@${pin}+target:x86_64-apple-darwin" --detach --json --expect 25m)
    args+=(--exclusive --why "K2 release build: Intel Mac app, alone on the node while it holds the OAuth values")
    # Bounded, and first in the node's queue (header): it has to end well
    # inside the signing approval's 12 h, whatever the node is doing.
    args+=(--queue-timeout "${K2_INTEL_COMPUTE_QUEUE_TIMEOUT:-45m}" --timeout "${K2_INTEL_COMPUTE_RUN_TIMEOUT:-90m}")
    local t
    if declare -F k2_compute_tier_args >/dev/null 2>&1; then
        local tier_out
        tier_out="$(K2_BIN="${K2_BIN:-k2}" k2_compute_tier_args ci)" || { _k2ic_stop "can't ask the k2 CLI for the ci tier (above)"; return 1; }
        while IFS= read -r t; do [ -n "$t" ] && args+=("$t"); done <<< "$tier_out"
    else
        args+=(--tier ci)
    fi
    args+=(--artifact 'dist-intel-unsigned/*')
    args+=(--env "BUILD_COMMIT=$commit" --env "BUILD_TREE=$K2_INTEL_COMPUTE_TREE")
    [ -n "${K2_COMPUTE_WORKSPACE:-}" ] && args+=(--workspace "$K2_COMPUTE_WORKSPACE")

    local brand_out
    if ! brand_out="$(_k2ic_brand_args "$commit")"; then
        _k2ic_stop "K2_BRAND_DIR=${K2_BRAND_DIR:-} can't be sent to the node (above)"
        return 1
    fi
    if [ -n "$brand_out" ]; then
        while IFS= read -r t; do [ -n "$t" ] && args+=("$t"); done <<< "$brand_out"
    fi

    # The OAuth values (and, with K2_INTEL_COMPUTE_ZONES=env, the zone list)
    # ride the preset; the plan names it and carries the zone list's sha256
    # only, which the job checks (build-macos-intel-unsigned.sh).
    args+=(--preset "$K2IC_PRESET")
    if [ "$zones" = 1 ]; then
        local zsha
        if ! zsha="$(VITE_K2_SERVED_ZONES="$VITE_K2_SERVED_ZONES" python3 -I -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())')"; then
            _k2ic_stop "could not hash VITE_K2_SERVED_ZONES"
            return 1
        fi
        args+=(--env "BUILD_SERVED_ZONES_SHA256=$zsha")
        K2_INTEL_COMPUTE_ZONES_SHA="$zsha"
    fi

    # The k2 CLI reads .k2/compute.toml from its checkout (git toplevel).
    local top out err errf job rc=0
    if ! top="$(git rev-parse --show-toplevel 2>/dev/null)" || [ -z "$top" ]; then
        _k2ic_stop "not in a git checkout"
        return 1
    fi
    local hasher
    hasher="$(cat "$(dirname "${BASH_SOURCE[0]}")/git-tree-hash.py")" || { _k2ic_stop "scripts/lib/git-tree-hash.py can't be read"; return 1; }
    _k2ic_preset_put "$top" "$zones" || { _k2ic_stop "the OAuth preset could not be written (above)"; return 1; }
    # stdout is the JSON answer only; the CLI prints its progress lines
    # ("[k2 compute] source: …", "job … assigned") on stderr, which would
    # make the JSON unreadable if mixed in.
    errf="$(mktemp "${TMPDIR:-/tmp}/k2ic-submit.XXXXXX")" || { _k2ic_preset_undo || true; _k2ic_stop "mktemp failed"; return 1; }
    out="$(cd "$top" && _k2ic_k2 "${args[@]}" -- /bin/bash -c "$K2IC_JOB" k2-intel-build "$hasher" "$VERSION" </dev/null 2>"$errf")" || rc=$?
    err="$(cat "$errf" 2>/dev/null || true)"; rm -f "$errf"
    _k2ic_preset_undo || true
    if [ "$rc" -ne 0 ]; then
        _k2ic_stop "the submit failed ($(printf '%s\n%s\n' "$err" "$out" | _k2ic_redact | head -c 300))"
        return 1
    fi
    job="$(printf '%s' "$out" | python3 -I -c 'import json,sys; print(json.load(sys.stdin).get("job",""))' 2>/dev/null || true)"
    if [ -z "$job" ]; then
        _k2ic_stop "the submit gave no job id ($(printf '%s\n%s\n' "$err" "$out" | _k2ic_redact | head -c 300))"
        return 1
    fi
    K2_INTEL_COMPUTE_JOB="$job"
    echo "  Intel Mac (x86_64, unsigned) submitted to macOS compute (job ${job}, commit ${commit:0:12}; mail OAuth as job env, preset ${K2IC_PRESET}); collected $([ "${K2_RELEASE_INTEL_COLLECT_BG:-1}" != 0 ] && echo "in the background, joined at Step 7.2" || echo "at Step 7.2")."
}

k2_intel_compute_cancel() {
    # An abort between writing the OAuth preset and putting it back.
    _k2ic_preset_undo || true
    [ -n "${K2_INTEL_COMPUTE_JOB:-}" ] || return 0
    _k2ic_k2 compute cancel "$K2_INTEL_COMPUTE_JOB" --force >/dev/null 2>&1 || true
    K2_INTEL_COMPUTE_JOB=""
}

# Wait for the unsigned Intel compute job, fetch via `k2 compute fetch`, verify
# archive sha256 against BOTH the signed `k2 compute receipt` (verified, commit,
# tree, clean, exit 0, exclusive plan, artifact sha256) AND SHA256SUMS.txt,
# check it ran on the pinned node, check build-info.json and every archive
# member, and unpack into
# <app_rel>. Returns 0 on verified unpack; non-zero tells Step 7.2 to fall back
# to local build.
k2_intel_compute_collect() {
    local app_rel="$1"
    [ -n "${K2_INTEL_COMPUTE_JOB:-}" ] || return 1
    local job="$K2_INTEL_COMPUTE_JOB"
    K2_INTEL_COMPUTE_JOB=""

    local wait_min="${K2_INTEL_COMPUTE_WAIT_MIN:-90}" wrc rcf
    echo "  Waiting for unsigned Intel Mac compute job ${job} (at most ${wait_min} min)..."
    # Its output passes through the redaction (the job's env holds the values).
    # Exit 124: --timeout passed first (the job is still running).
    rcf="$(mktemp "${TMPDIR:-/tmp}/k2ic-wait.XXXXXX")" || return 1
    { _k2ic_k2 compute wait "$job" --timeout "${wait_min}m" 2>&1 && echo 0 > "$rcf" || echo "$?" > "$rcf"; } | _k2ic_redact || true
    wrc="$(cat "$rcf")"
    rm -f "$rcf"
    if [ "$wrc" = 124 ]; then
        _k2ic_k2 compute cancel "$job" --force >/dev/null 2>&1 || true
        K2_INTEL_COMPUTE_FELL_BACK="job ${job} not done in ${wait_min} min (cancelled)"
        echo "  ⚠ Intel compute job ${job} is not done after ${wait_min} min (K2_INTEL_COMPUTE_WAIT_MIN): cancelled." >&2
        return 1
    fi
    if [ "$wrc" != 0 ]; then
        K2_INTEL_COMPUTE_FELL_BACK="job ${job} failed (k2 compute wait exit ${wrc})"
        echo "  ⚠ Intel compute job ${job} failed (exit ${wrc})." >&2
        return 1
    fi

    local stage="$PROJECT_DIR/target/x86_64-apple-darwin/release/intel-compute-fetch"
    rm -rf "$stage"
    mkdir -p "$stage"
    if ! _k2ic_k2 compute fetch "$job" --out "$stage" --over-relay --json >"$stage/fetch.json"; then
        echo "  ⚠ Could not fetch artifacts from Intel compute job ${job}; falling back to local build." >&2
        return 1
    fi

    local rcpt get archive="${K2RN_APP}.tar.gz"
    if ! rcpt="$(_k2ic_k2 compute receipt "$job" --json 2>/dev/null)"; then
        echo "  ⚠ Could not read signed receipt for Intel compute job ${job}; falling back to local build." >&2
        return 1
    fi
    if ! get="$(_k2ic_k2 compute get "$job" --json 2>/dev/null)"; then
        echo "  ⚠ Could not read Intel compute job ${job}; falling back to local build." >&2
        return 1
    fi

    # `k2 compute fetch` preserves the artifact subpath or places files under $stage.
    local ar_path="$stage/dist-intel-unsigned/$archive"
    local sums_path="$stage/dist-intel-unsigned/SHA256SUMS.txt"
    if [ ! -f "$ar_path" ] && [ -f "$stage/$archive" ]; then
        ar_path="$stage/$archive"
        sums_path="$stage/SHA256SUMS.txt"
    fi
    local bi_path
    bi_path="$(dirname "$ar_path")/build-info.json"
    [ -f "$ar_path" ] && [ -f "$sums_path" ] && [ -f "$bi_path" ] \
        || { echo "  ⚠ Intel compute job ${job} missing $archive, build-info.json or SHA256SUMS.txt; falling back to local build." >&2; return 1; }

    local got_sha sums_sha
    got_sha="$(shasum -a 256 "$ar_path" | awk '{print $1}')"
    sums_sha="$(awk -v a="$archive" '$2 == a {print $1; exit}' "$sums_path")"
    if [ -z "$sums_sha" ] || [ "$got_sha" != "$sums_sha" ]; then
        echo "  ⚠ Intel compute archive sha256 mismatch vs SHA256SUMS.txt ($got_sha vs $sums_sha); refusing and falling back." >&2
        return 1
    fi

    # Verify the signed compute receipt (same invariants as compute_release.py:
    # controller-verified signature, exact commit/tree, clean checkout, done/exit 0,
    # and matching artifact sha256), that the job's plan was exclusive and it
    # ran on the pinned node, then the build-info.json the receipt signs: the
    # mail OAuth values were baked (as build-linux-bins.sh records it), for
    # this version, commit, tree and archive, with this Mac's zone list. The
    # receipt and the job record reach python3 in its env, not its argv.
    if ! K2IC_RCPT="$rcpt" K2IC_GET="$get" python3 -I - "$archive" "$got_sha" "$K2_INTEL_COMPUTE_COMMIT" "$K2_INTEL_COMPUTE_TREE" \
        "$bi_path" "${VERSION:-}" "${K2_INTEL_COMPUTE_ZONES_SHA:-}" "${K2_INTEL_MAC_NODE:-}" <<'PY'
import hashlib, json, os, sys
archive, want_sha, want_commit, want_tree, bi_path, want_version, want_zones, want_node = sys.argv[1:9]
raw, raw_get = os.environ["K2IC_RCPT"], os.environ["K2IC_GET"]
doc = json.loads(raw)
if doc.get("verified") is not True:
    sys.exit("receipt signature not verified by controller")
if not want_node:
    sys.exit("no pinned node (K2_INTEL_MAC_NODE) to check the job against")
ran_on = (json.loads(raw_get) or {}).get("node")
if ran_on != want_node:
    sys.exit(f"job ran on {ran_on}, not the pinned node {want_node}")
if (doc.get("plan") or {}).get("exclusive") is not True:
    sys.exit("the job's plan was not exclusive")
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
bi_raw = open(bi_path, "rb").read()
bi_sha = hashlib.sha256(bi_raw).hexdigest()
signed = [a.get("sha256") for a in body.get("artifacts") or []
          if a.get("sha256") and ((a.get("name") or a.get("path") or "") == "build-info.json"
                                  or (a.get("name") or a.get("path") or "").endswith("/build-info.json"))]
if not signed:
    sys.exit("signed receipt lists no sha256 for build-info.json")
if any(s != bi_sha for s in signed):
    sys.exit(f"build-info.json sha256 mismatch: {signed} != {bi_sha}")
info = json.loads(bi_raw)
if info.get("oauth") != "baked":
    sys.exit(f"build-info says oauth {info.get('oauth')!r}, the Intel app needs 'baked'")
want = {"arch": "x86_64", "commit": want_commit, "tree": want_tree, "archive_sha256": want_sha,
        "served_zones_sha256": want_zones or None}
if want_version:
    want["version"] = want_version
for k, v in want.items():
    if info.get(k) != v:
        sys.exit(f"build-info {k} {info.get(k)!r} != {v!r}")
print("  ✓ Intel compute build-info: oauth baked (Microsoft id %s), %s at %s." % (
    "too" if info.get("oauth_microsoft") else "not set", info["arch"], want_commit[:12]))
PY
    then
        echo "  ⚠ Intel compute job ${job} receipt verification failed (above); refusing and falling back to local build." >&2
        return 1
    fi

    # Only the app bundle, nothing outside it: no absolute path, no `..`
    # part, no link that leaves the bundle, no device or fifo.
    if ! python3 -I - "$ar_path" "$(basename "$app_rel")" <<'PY'
import posixpath, sys, tarfile
path, top = sys.argv[1:3]
def bad(why):
    sys.exit(f"archive member refused: {why}")
def inside(name):
    if name.startswith("/") or "\\" in name:
        return False
    parts = [p for p in name.split("/") if p not in ("", ".")]
    return ".." not in parts and bool(parts) and parts[0] == top
with tarfile.open(path, "r:gz") as tf:
    members = tf.getmembers()
    if not members:
        bad("the archive is empty")
    for m in members:
        if not inside(m.name):
            bad(repr(m.name))
        if not (m.isfile() or m.isdir() or m.issym() or m.islnk()):
            bad(f"{m.name!r} is not a file, folder or link")
        if m.issym():
            if m.linkname.startswith("/"):
                bad(f"{m.name!r} links to an absolute path")
            target = posixpath.normpath(posixpath.join(posixpath.dirname(m.name), m.linkname))
            if not inside(target):
                bad(f"{m.name!r} links outside {top}")
        if m.islnk() and not inside(m.linkname):
            bad(f"{m.name!r} hard-links outside {top}")
PY
    then
        echo "  ⚠ Intel compute archive ${ar_path##*/} holds a path outside ${app_rel##*/} (above); refusing and falling back to local build." >&2
        return 1
    fi

    local parent
    parent="$(dirname "$PROJECT_DIR/$app_rel")"
    rm -rf "$PROJECT_DIR/$app_rel"
    mkdir -p "$parent"
    tar -xzf "$ar_path" -C "$parent" || { echo "  ⚠ Could not unpack $ar_path; falling back to local build." >&2; return 1; }
    [ -d "$PROJECT_DIR/$app_rel" ] || { echo "  ⚠ Unpacked archive did not produce $app_rel; falling back." >&2; return 1; }
    # The daemon in it carries this Mac's OAuth values (the node said
    # "baked"; this checks the bytes, the values on grep's stdin only).
    local daemon
    if ! declare -F assert_daemon_oauth_not_placeholder >/dev/null 2>&1 || ! declare -F k2_daemon_helper_dir >/dev/null 2>&1; then
        echo "  ⚠ Can't check the Intel daemon's OAuth bake here (require-mail-oauth-build-env.sh / macos-daemon-helper-app.sh not sourced); falling back to local build." >&2
        rm -rf "${PROJECT_DIR:?}/$app_rel"
        return 1
    fi
    daemon="$(k2_daemon_helper_dir "$PROJECT_DIR/$app_rel")/Contents/MacOS/${K2_DAEMON_HELPER_EXE:-k2-daemon}"
    if [ ! -f "$daemon" ]; then
        # The fetched app has no daemon where this Mac signs it: say what it
        # does hold (another brand's helper names: the job built with names
        # other than this release's).
        local held
        held="$(cd "$PROJECT_DIR/$app_rel/Contents/Helpers" 2>/dev/null && ls -1 | paste -sd ',' - | sed 's/,/, /g')" || held=""
        echo "  ⚠ The Intel app from compute job ${job} has no ${daemon#"$PROJECT_DIR/$app_rel/"} (its Contents/Helpers: ${held:-none}); this release's helper is ${K2_DAEMON_HELPER_APP:-?}. Falling back to local build." >&2
        rm -rf "${PROJECT_DIR:?}/$app_rel"
        return 1
    fi
    if ! ( assert_daemon_oauth_not_placeholder "$daemon" ) >/dev/null; then
        echo "  ⚠ The Intel app from compute job ${job}: its daemon doesn't carry this Mac's OAuth values (above); falling back to local build." >&2
        rm -rf "${PROJECT_DIR:?}/$app_rel"
        return 1
    fi
    echo "  ✓ Unpacked verified unsigned Intel app from compute job ${job} (sha256 ${got_sha:0:12}…)."
    return 0
}
